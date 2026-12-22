use crate::ffi::{cef_add_ref, cef_release, read_cef_str, sys, take_userfree_str, CefObject, CefStr};
use crate::scheme::make_static_resource_handler;
use crate::stealth_headers::{macos_edge_request_headers, map_cef_resource_type};
use gtk4::cairo::{Format, ImageSurface};
use gtk4::gdk;
use gtk4::prelude::*;
use gtk4::{
    DrawingArea, EventControllerFocus, EventControllerKey, EventControllerMotion,
    EventControllerScroll, EventControllerScrollFlags, GestureClick, IMMulticontext, Widget,
};
use std::cell::RefCell;
use std::os::raw::c_int;
use std::ptr;
use std::rc::Rc;
use std::sync::{Arc, Mutex};
use ulb_core::adblock::{cosmetic_script, evaluate, extract_host, ResourceKind};
use ulb_core::internal_pages::{is_internal_url, VIDEO_DIAGNOSTICS_JS};
use ulb_core::user_agent::{build_mac_stealth_script, MAC_DEVICE_PROFILES};

/// Host-side shared policy configuration queried from network/load callbacks.
#[derive(Clone)]
pub struct BrowserPolicy {
    pub ua_profile: String,
    pub user_agent_string: String,
    pub mac_platform_version: String,
    pub mac_profile_idx: usize,
    pub early_scripts_js: Vec<String>,
    pub idle_scripts_js: Vec<String>,
    pub audio_dsp_js: String,
    pub adblock_enabled: bool,
    pub adblock_disabled_hosts: Vec<String>,
}

/// Asynchronous browser events forwarded to `ulb-linux`'s tab strip on the GTK loop.
#[derive(Debug, Clone)]
pub enum BrowserEvent {
    TitleChanged(String),
    UrlChanged(String),
    LoadingChanged {
        loading: bool,
        can_go_back: bool,
        can_go_forward: bool,
    },
    AudioChanged(bool),
    FindResult {
        count: i32,
        active_ordinal: i32,
    },
    OpenPopup(String),
    BlockedResource,
    /// A page called `alert()`, `confirm()` or `prompt()`; show it and answer through `reply`.
    JsDialog {
        kind: JsDialogKind,
        origin: String,
        message: String,
        default_text: String,
        reply: JsDialogReply,
    },
    /// The value of a script started with `CefTabView::eval_with_reply`, as JSON text.
    ScriptReply { tag: String, value: String },
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum JsDialogKind {
    Alert,
    Confirm,
    Prompt,
}

struct JsDialogCallback(Mutex<Option<usize>>);

impl JsDialogCallback {
    fn finish(&self, ok: bool, input: &str) {
        let Some(raw) = self.0.lock().unwrap().take() else {
            return;
        };
        let cb = raw as *mut sys::cef_jsdialog_callback_t;
        let text = CefStr::from_str(input);
        unsafe {
            if let Some(cont) = (*cb).cont {
                cont(cb, c_int::from(ok), text.as_ptr());
            }
            cef_release(cb);
        }
    }
}

impl Drop for JsDialogCallback {
    fn drop(&mut self) {
        // Never answered (tab closed, dialog not shown): the page sees "cancel".
        self.finish(false, "");
    }
}

/// Answers one page dialog. Clones share it; only the first answer counts, and dropping every
/// clone unanswered cancels the dialog so the page never stays blocked.
#[derive(Clone)]
pub struct JsDialogReply(Arc<JsDialogCallback>);

impl JsDialogReply {
    pub fn answer(&self, ok: bool, input: &str) {
        self.0.finish(ok, input);
    }
}

impl std::fmt::Debug for JsDialogReply {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("JsDialogReply")
    }
}

struct FrameBuffer {
    width: i32,
    height: i32,
    bgra: Vec<u8>,
    dirty: bool,
    popup: PopupLayer,
}

/// The widget Chromium opens over the page, such as a `<select>` list or a date picker.
/// Windowless CEF paints it apart from the page (`PET_POPUP`), so it is drawn on top here.
#[derive(Default)]
struct PopupLayer {
    visible: bool,
    /// Where it sits in the page, in view (logical) coordinates.
    rect: (i32, i32, i32, i32),
    width: i32,
    height: i32,
    bgra: Vec<u8>,
}

struct TabInner {
    marker: String,
    drawing: DrawingArea,
    frame: Arc<Mutex<FrameBuffer>>,
    browser: Arc<Mutex<usize>>,
    events: Arc<Mutex<Vec<BrowserEvent>>>,
}

/// Wayland-native GTK4 offscreen CEF Chromium tab instance.
pub struct CefTabView {
    inner: Rc<RefCell<TabInner>>,
}

impl CefTabView {
    pub fn new(initial_url: &str, policy: Arc<Mutex<BrowserPolicy>>) -> Self {
        let frame = Arc::new(Mutex::new(FrameBuffer {
            width: 0,
            height: 0,
            bgra: Vec::new(),
            dirty: false,
            popup: PopupLayer::default(),
        }));
        let browser = Arc::new(Mutex::new(0usize));
        let events = Arc::new(Mutex::new(Vec::new()));

        let drawing = DrawingArea::builder()
            .hexpand(true)
            .vexpand(true)
            .focusable(true)
            .can_focus(true)
            .build();

        let marker = reply_marker();
        let view_state = Arc::new(ClientState {
            marker: marker.clone(),
            frame: Arc::clone(&frame),
            browser: Arc::clone(&browser),
            policy: Arc::clone(&policy),
            events: Arc::clone(&events),
            logical_size: Mutex::new((1024, 720)),
            scale_factor: Mutex::new(1.0),
        });

        // Paint rendered Chromium framebuffer cleanly to GTK4 Cairo surface.
        let frame_draw = Arc::clone(&frame);
        let vs_resize = Arc::clone(&view_state);
        drawing.set_draw_func(move |area, cr, w, h| {
            let scale = area.scale_factor().max(1) as f32;
            let scale_changed = {
                let mut sc = vs_resize.scale_factor.lock().unwrap();
                if (*sc - scale).abs() > 0.01 {
                    *sc = scale;
                    true
                } else {
                    false
                }
            };
            let resized = {
                let mut sz = vs_resize.logical_size.lock().unwrap();
                if *sz != (w.max(1), h.max(1)) {
                    *sz = (w.max(1), h.max(1));
                    true
                } else {
                    false
                }
            };
            if resized || scale_changed {
                let ptr_raw = *vs_resize.browser.lock().unwrap();
                if ptr_raw != 0 {
                    unsafe {
                        let b = ptr_raw as *mut sys::cef_browser_t;
                        if let Some(get_host) = (*b).get_host {
                            let host = get_host(b);
                            if !host.is_null() {
                                if scale_changed {
                                    if let Some(notify) = (*host).notify_screen_info_changed {
                                        notify(host);
                                    }
                                }
                                if let Some(was_resized) = (*host).was_resized {
                                    was_resized(host);
                                }
                                cef_release(host);
                            }
                        }
                    }
                }
            }

            let fb = frame_draw.lock().unwrap();
            if fb.width <= 0 || fb.height <= 0 || fb.bgra.is_empty() {
                cr.set_source_rgb(0.09, 0.09, 0.11);
                let _ = cr.paint();
                return;
            }
            let fw = fb.width;
            let fh = fb.height;
            let copy = fb.bgra.clone();
            let popup = (fb.popup.visible && fb.popup.width > 0 && fb.popup.height > 0 && !fb.popup.bgra.is_empty())
                .then(|| (fb.popup.rect, fb.popup.width, fb.popup.height, fb.popup.bgra.clone()));
            drop(fb);

            if let Ok(surf) = ImageSurface::create_for_data(copy, Format::ARgb32, fw, fh, fw * 4) {
                let _ = cr.save();
                // GTK's Cairo context already accounts for the output scale.
                // CEF's OSR buffer dimensions can be logical or physical
                // depending on the platform, so fit it to the drawing area's
                // actual logical dimensions instead of scaling twice by DPI.
                cr.scale(
                    f64::from(w.max(1)) / f64::from(fw),
                    f64::from(h.max(1)) / f64::from(fh),
                );
                let _ = cr.set_source_surface(&surf, 0.0, 0.0);
                let _ = cr.paint();
                let _ = cr.restore();
            }
            if let Some(((px, py, pw, ph), bw, bh, bgra)) = popup {
                if let Ok(surf) = ImageSurface::create_for_data(bgra, Format::ARgb32, bw, bh, bw * 4) {
                    let _ = cr.save();
                    // The popup buffer is in device pixels; its rect is in view coordinates.
                    cr.translate(f64::from(px), f64::from(py));
                    cr.scale(f64::from(pw.max(1)) / f64::from(bw), f64::from(ph.max(1)) / f64::from(bh));
                    let _ = cr.set_source_surface(&surf, 0.0, 0.0);
                    let _ = cr.paint();
                    let _ = cr.restore();
                }
            }
        });

        let inner = Rc::new(RefCell::new(TabInner {
            marker,
            drawing: drawing.clone(),
            frame,
            browser,
            events,
        }));

        Self::connect_input(&drawing, &view_state);

        // Spawn CEF browser host inside windowless OSR container
        let win_info = sys::cef_window_info_t {
            size: std::mem::size_of::<sys::cef_window_info_t>(),
            windowless_rendering_enabled: 1,
            runtime_style: sys::cef_runtime_style_t_CEF_RUNTIME_STYLE_ALLOY,
            ..Default::default()
        };
        let b_settings = sys::cef_browser_settings_t {
            size: std::mem::size_of::<sys::cef_browser_settings_t>(),
            windowless_frame_rate: 60,
            ..Default::default()
        };
        let client = create_client(view_state);
        let url_cs = CefStr::from_str(initial_url);
        unsafe {
            sys::cef_browser_host_create_browser(
                &win_info,
                client,
                url_cs.as_ptr(),
                &b_settings,
                ptr::null_mut(),
                ptr::null_mut(),
            );
        }

        Self { inner }
    }

    pub fn widget(&self) -> Widget {
        self.inner.borrow().drawing.clone().upcast()
    }

    pub fn poll_repaint_and_events(&self) -> Vec<BrowserEvent> {
        let inner = self.inner.borrow();
        let should_draw = {
            let mut fb = inner.frame.lock().unwrap();
            let d = fb.dirty && !fb.bgra.is_empty();
            fb.dirty = false;
            d
        };
        if should_draw {
            inner.drawing.queue_draw();
        }
        let mut evs = inner.events.lock().unwrap();
        std::mem::take(&mut *evs)
    }

    pub fn has_painted_frame(&self) -> bool {
        let inner = self.inner.borrow();
        let fb = inner.frame.lock().unwrap();
        fb.width > 0 && fb.height > 0 && !fb.bgra.is_empty()
    }

    fn with_browser<F: FnOnce(*mut sys::cef_browser_t, *mut sys::cef_browser_host_t)>(&self, f: F) {
        let raw = *self.inner.borrow().browser.lock().unwrap();
        if raw == 0 {
            return;
        }
        unsafe {
            let b = raw as *mut sys::cef_browser_t;
            let host = (*b)
                .get_host
                .map(|g| g(b))
                .unwrap_or(ptr::null_mut());
            f(b, host);
            if !host.is_null() {
                cef_release(host);
            }
        }
    }

    pub fn navigate(&self, url: &str) {
        self.with_browser(|b, _| unsafe {
            if let Some(get_main) = (*b).get_main_frame {
                let frame = get_main(b);
                if !frame.is_null() {
                    if let Some(load) = (*frame).load_url {
                        let cs = CefStr::from_str(url);
                        load(frame, cs.as_ptr());
                    }
                    cef_release(frame);
                }
            }
        });
    }

    pub fn go_back(&self) {
        self.with_browser(|b, _| unsafe {
            if let Some(f) = (*b).go_back { f(b); }
        });
    }

    pub fn go_forward(&self) {
        self.with_browser(|b, _| unsafe {
            if let Some(f) = (*b).go_forward { f(b); }
        });
    }

    pub fn reload(&self) {
        self.with_browser(|b, _| unsafe {
            if let Some(f) = (*b).reload { f(b); }
        });
    }

    pub fn stop(&self) {
        self.with_browser(|b, _| unsafe {
            if let Some(f) = (*b).stop_load { f(b); }
        });
    }

    pub fn set_zoom(&self, zoom: f64) {
        self.with_browser(|_, host| unsafe {
            if !host.is_null() {
                if let Some(f) = (*host).set_zoom_level {
                    // CEF zoom_level: 0.0 = 100%, log_{1.2}(factor)
                    let level = zoom.max(0.25).ln() / 1.2_f64.ln();
                    f(host, level);
                }
            }
        });
    }

    pub fn set_muted(&self, muted: bool) {
        self.with_browser(|_, host| unsafe {
            if !host.is_null() {
                if let Some(f) = (*host).set_audio_muted {
                    f(host, i32::from(muted));
                }
            }
        });
    }

    pub fn find(&self, query: &str, forward: bool) {
        self.with_browser(|_, host| unsafe {
            if !host.is_null() {
                if let Some(f) = (*host).find {
                    let cs = CefStr::from_str(query);
                    f(host, cs.as_ptr(), i32::from(forward), 0, 1);
                }
            }
        });
    }

    pub fn stop_find(&self) {
        self.with_browser(|_, host| unsafe {
            if !host.is_null() {
                if let Some(f) = (*host).stop_finding {
                    f(host, 1);
                }
            }
        });
    }

    pub fn execute_js(&self, js: &str) {
        self.with_browser(|b, _| unsafe {
            if let Some(get_main) = (*b).get_main_frame {
                let frame = get_main(b);
                if !frame.is_null() {
                    if let Some(exec) = (*frame).execute_java_script {
                        let code = CefStr::from_str(js);
                        let src = CefStr::from_str("");
                        exec(frame, code.as_ptr(), src.as_ptr(), 1);
                    }
                    cef_release(frame);
                }
            }
        });
    }

    /// Runs the JS expression `expr` in the page and reports its value back as a
    /// `BrowserEvent::ScriptReply { tag, value }` (`value` is JSON; `null` on an exception).
    /// CEF has no script result callback, so the value comes back as a console message
    /// that starts with this tab's random marker; the display handler takes it out.
    pub fn eval_with_reply(&self, tag: &str, expr: &str) {
        let marker = serde_json::to_string(&format!("{}{tag}:", self.inner.borrow().marker)).unwrap_or_default();
        let js = format!(
            "(function(){{var v=null;try{{v=({expr});}}catch(e){{}}var c=console;\
             if(!/\\[native code\\]/.test(String(c.log))){{try{{var f=document.createElement('iframe');\
             f.style.display='none';(document.body||document.documentElement).appendChild(f);c=f.contentWindow.console;\
             setTimeout(function(){{f.remove();}},0);}}catch(e){{}}}}\
             c.log({marker}+JSON.stringify(v===undefined?null:v));}})();"
        );
        self.execute_js(&js);
    }

    fn connect_input(drawing: &DrawingArea, vs: &Arc<ClientState>) {
        let motion = EventControllerMotion::new();
        let vs_mv = Arc::clone(vs);
        motion.connect_motion(move |_, x, y| {
            let ptr_raw = *vs_mv.browser.lock().unwrap();
            if ptr_raw == 0 {
                return;
            }
            unsafe {
                let b = ptr_raw as *mut sys::cef_browser_t;
                if let Some(get_host) = (*b).get_host {
                    let host = get_host(b);
                    if !host.is_null() {
                        if let Some(mv) = (*host).send_mouse_move_event {
                            let ev = sys::cef_mouse_event_t {
                                x: x as c_int,
                                y: y as c_int,
                                modifiers: 0,
                            };
                            mv(host, &ev, 0);
                        }
                        cef_release(host);
                    }
                }
            }
        });
        drawing.add_controller(motion);

        let click = GestureClick::builder().button(0).build();
        let vs_down = Arc::clone(vs);
        let area_focus = drawing.clone();
        click.connect_pressed(move |g, n, x, y| {
            area_focus.grab_focus();
            send_click(&vs_down, g.current_button(), n, x, y, false);
        });
        let vs_up = Arc::clone(vs);
        click.connect_released(move |g, n, x, y| {
            send_click(&vs_up, g.current_button(), n, x, y, true);
        });
        drawing.add_controller(click);

        let scroll = EventControllerScroll::new(EventControllerScrollFlags::BOTH_AXES);
        let vs_sc = Arc::clone(vs);
        scroll.connect_scroll(move |_, dx, dy| {
            let ptr_raw = *vs_sc.browser.lock().unwrap();
            if ptr_raw == 0 {
                return gtk4::glib::Propagation::Proceed;
            }
            unsafe {
                let b = ptr_raw as *mut sys::cef_browser_t;
                if let Some(get_host) = (*b).get_host {
                    let host = get_host(b);
                    if !host.is_null() {
                        if let Some(wheel) = (*host).send_mouse_wheel_event {
                            let ev = sys::cef_mouse_event_t { x: 0, y: 0, modifiers: 0 };
                            wheel(host, &ev, (-dx * 40.0) as c_int, (-dy * 40.0) as c_int);
                        }
                        cef_release(host);
                    }
                }
            }
            gtk4::glib::Propagation::Stop
        });
        drawing.add_controller(scroll);

        let im_ctx = IMMulticontext::new();
        im_ctx.set_client_widget(Some(drawing));

        let vs_commit = Arc::clone(vs);
        im_ctx.connect_commit(move |_, text| {
            ime_commit_text(&vs_commit, text);
        });

        let vs_preedit = Arc::clone(vs);
        im_ctx.connect_preedit_changed(move |ctx| {
            let (text, _attrs, cursor) = ctx.preedit_string();
            if text.is_empty() {
                ime_cancel_composition(&vs_preedit);
            } else {
                ime_set_composition(&vs_preedit, &text, cursor);
            }
        });

        let vs_preedit_end = Arc::clone(vs);
        im_ctx.connect_preedit_end(move |_| {
            ime_cancel_composition(&vs_preedit_end);
        });

        let focus_ctrl = EventControllerFocus::new();
        let im_focus_in = im_ctx.clone();
        let vs_focus_in = Arc::clone(vs);
        focus_ctrl.connect_enter(move |_| {
            im_focus_in.focus_in();
            set_browser_focus(&vs_focus_in, true);
        });
        let im_focus_out = im_ctx.clone();
        let vs_focus_out = Arc::clone(vs);
        focus_ctrl.connect_leave(move |_| {
            im_focus_out.focus_out();
            ime_cancel_composition(&vs_focus_out);
            set_browser_focus(&vs_focus_out, false);
        });
        drawing.add_controller(focus_ctrl);

        let key = EventControllerKey::new();
        key.set_im_context(Some(&im_ctx));
        let vs_kd = Arc::clone(vs);
        key.connect_key_pressed(move |_, kv, code, mods| {
            send_key(&vs_kd, kv, code, mods, true);
            gtk4::glib::Propagation::Stop
        });
        let vs_ku = Arc::clone(vs);
        key.connect_key_released(move |_, kv, code, mods| {
            send_key(&vs_ku, kv, code, mods, false);
        });
        drawing.add_controller(key);
    }
}

impl Drop for CefTabView {
    fn drop(&mut self) {
        self.with_browser(|_, host| unsafe {
            if !host.is_null() {
                if let Some(close) = (*host).close_browser {
                    close(host, 1);
                }
            }
        });
    }
}

fn send_click(vs: &ClientState, button: u32, count: i32, x: f64, y: f64, up: bool) {
    let ptr_raw = *vs.browser.lock().unwrap();
    if ptr_raw == 0 {
        return;
    }
    let mbt = match button {
        2 => sys::cef_mouse_button_type_t_MBT_MIDDLE,
        3 => sys::cef_mouse_button_type_t_MBT_RIGHT,
        _ => sys::cef_mouse_button_type_t_MBT_LEFT,
    };
    unsafe {
        let b = ptr_raw as *mut sys::cef_browser_t;
        if let Some(get_host) = (*b).get_host {
            let host = get_host(b);
            if !host.is_null() {
                if let Some(click) = (*host).send_mouse_click_event {
                    let ev = sys::cef_mouse_event_t {
                        x: x as c_int,
                        y: y as c_int,
                        modifiers: 0,
                    };
                    click(host, &ev, mbt, i32::from(up), count.max(1));
                }
                cef_release(host);
            }
        }
    }
}

fn set_browser_focus(vs: &ClientState, focused: bool) {
    let ptr_raw = *vs.browser.lock().unwrap();
    if ptr_raw == 0 {
        return;
    }
    unsafe {
        let b = ptr_raw as *mut sys::cef_browser_t;
        if let Some(get_host) = (*b).get_host {
            let host = get_host(b);
            if !host.is_null() {
                if let Some(f) = (*host).set_focus {
                    f(host, i32::from(focused));
                }
                cef_release(host);
            }
        }
    }
}

fn ime_commit_text(vs: &ClientState, text: &str) {
    if text.is_empty() {
        return;
    }
    let ptr_raw = *vs.browser.lock().unwrap();
    if ptr_raw == 0 {
        return;
    }
    unsafe {
        let b = ptr_raw as *mut sys::cef_browser_t;
        if let Some(get_host) = (*b).get_host {
            let host = get_host(b);
            if !host.is_null() {
                if let Some(f) = (*host).ime_commit_text {
                    let cs = CefStr::from_str(text);
                    let replace = sys::cef_range_t {
                        from: u32::MAX,
                        to: u32::MAX,
                    };
                    f(host, cs.as_ptr(), &replace, 0);
                }
                cef_release(host);
            }
        }
    }
}

fn ime_set_composition(vs: &ClientState, text: &str, cursor_chars: i32) {
    let ptr_raw = *vs.browser.lock().unwrap();
    if ptr_raw == 0 {
        return;
    }
    let utf16_len = text.encode_utf16().count() as u32;
    let cursor_utf16 = if cursor_chars <= 0 {
        0
    } else {
        text.chars()
            .take(cursor_chars as usize)
            .map(|c| c.len_utf16() as u32)
            .sum::<u32>()
            .min(utf16_len)
    };
    unsafe {
        let b = ptr_raw as *mut sys::cef_browser_t;
        if let Some(get_host) = (*b).get_host {
            let host = get_host(b);
            if !host.is_null() {
                if let Some(f) = (*host).ime_set_composition {
                    let cs = CefStr::from_str(text);
                    let underline = sys::cef_composition_underline_t {
                        size: std::mem::size_of::<sys::cef_composition_underline_t>(),
                        range: sys::cef_range_t {
                            from: 0,
                            to: utf16_len,
                        },
                        color: 0xFF_FF_FF_FF,
                        background_color: 0,
                        thick: 0,
                        style: sys::cef_composition_underline_style_t_CEF_CUS_SOLID,
                    };
                    let replace = sys::cef_range_t {
                        from: u32::MAX,
                        to: u32::MAX,
                    };
                    let selection = sys::cef_range_t {
                        from: cursor_utf16,
                        to: cursor_utf16,
                    };
                    f(host, cs.as_ptr(), 1, &underline, &replace, &selection);
                }
                cef_release(host);
            }
        }
    }
}

fn ime_cancel_composition(vs: &ClientState) {
    let ptr_raw = *vs.browser.lock().unwrap();
    if ptr_raw == 0 {
        return;
    }
    unsafe {
        let b = ptr_raw as *mut sys::cef_browser_t;
        if let Some(get_host) = (*b).get_host {
            let host = get_host(b);
            if !host.is_null() {
                if let Some(f) = (*host).ime_cancel_composition {
                    f(host);
                }
                cef_release(host);
            }
        }
    }
}

fn map_gdk_vk(kv: gdk::Key) -> c_int {
    if let Some(ch) = kv.to_unicode() {
        if ch.is_ascii_alphanumeric() {
            return ch.to_ascii_uppercase() as c_int;
        }
    }
    match kv {
        gdk::Key::BackSpace => 0x08,
        gdk::Key::Tab | gdk::Key::ISO_Left_Tab => 0x09,
        gdk::Key::Return | gdk::Key::KP_Enter => 0x0D,
        gdk::Key::Escape => 0x1B,
        gdk::Key::space | gdk::Key::KP_Space => 0x20,
        gdk::Key::Page_Up | gdk::Key::KP_Page_Up => 0x21,
        gdk::Key::Page_Down | gdk::Key::KP_Page_Down => 0x22,
        gdk::Key::End | gdk::Key::KP_End => 0x23,
        gdk::Key::Home | gdk::Key::KP_Home => 0x24,
        gdk::Key::Left | gdk::Key::KP_Left => 0x25,
        gdk::Key::Up | gdk::Key::KP_Up => 0x26,
        gdk::Key::Right | gdk::Key::KP_Right => 0x27,
        gdk::Key::Down | gdk::Key::KP_Down => 0x28,
        gdk::Key::Insert | gdk::Key::KP_Insert => 0x2D,
        gdk::Key::Delete | gdk::Key::KP_Delete => 0x2E,
        gdk::Key::KP_0 => 0x60,
        gdk::Key::KP_1 => 0x61,
        gdk::Key::KP_2 => 0x62,
        gdk::Key::KP_3 => 0x63,
        gdk::Key::KP_4 => 0x64,
        gdk::Key::KP_5 => 0x65,
        gdk::Key::KP_6 => 0x66,
        gdk::Key::KP_7 => 0x67,
        gdk::Key::KP_8 => 0x68,
        gdk::Key::KP_9 => 0x69,
        gdk::Key::F1 => 0x70,
        gdk::Key::F2 => 0x71,
        gdk::Key::F3 => 0x72,
        gdk::Key::F4 => 0x73,
        gdk::Key::F5 => 0x74,
        gdk::Key::F6 => 0x75,
        gdk::Key::F7 => 0x76,
        gdk::Key::F8 => 0x77,
        gdk::Key::F9 => 0x78,
        gdk::Key::F10 => 0x79,
        gdk::Key::F11 => 0x7A,
        gdk::Key::F12 => 0x7B,
        gdk::Key::semicolon | gdk::Key::colon => 0xBA,
        gdk::Key::equal | gdk::Key::plus | gdk::Key::KP_Add => 0xBB,
        gdk::Key::comma | gdk::Key::less => 0xBC,
        gdk::Key::minus | gdk::Key::underscore | gdk::Key::KP_Subtract => 0xBD,
        gdk::Key::period | gdk::Key::greater => 0xBE,
        gdk::Key::slash | gdk::Key::question => 0xBF,
        gdk::Key::grave | gdk::Key::asciitilde => 0xC0,
        gdk::Key::bracketleft | gdk::Key::braceleft => 0xDB,
        gdk::Key::backslash | gdk::Key::bar => 0xDC,
        gdk::Key::bracketright | gdk::Key::braceright => 0xDD,
        gdk::Key::apostrophe | gdk::Key::quotedbl => 0xDE,
        _ => 0,
    }
}

fn cef_modifiers(mods: gdk::ModifierType) -> u32 {
    let mut f = 0u32;
    if mods.contains(gdk::ModifierType::SHIFT_MASK) {
        f |= sys::cef_event_flags_t_EVENTFLAG_SHIFT_DOWN;
    }
    if mods.contains(gdk::ModifierType::CONTROL_MASK) {
        f |= sys::cef_event_flags_t_EVENTFLAG_CONTROL_DOWN;
    }
    if mods.contains(gdk::ModifierType::ALT_MASK) {
        f |= sys::cef_event_flags_t_EVENTFLAG_ALT_DOWN;
    }
    f
}

fn send_key(vs: &ClientState, kv: gdk::Key, hw_code: u32, mods: gdk::ModifierType, pressed: bool) {
    let ptr_raw = *vs.browser.lock().unwrap();
    if ptr_raw == 0 {
        return;
    }
    let vk = map_gdk_vk(kv);
    let cef_mods = cef_modifiers(mods);
    unsafe {
        let b = ptr_raw as *mut sys::cef_browser_t;
        if let Some(get_host) = (*b).get_host {
            let host = get_host(b);
            if !host.is_null() {
                if let Some(send) = (*host).send_key_event {
                    let mut ev = sys::cef_key_event_t {
                        size: std::mem::size_of::<sys::cef_key_event_t>(),
                        type_: if pressed {
                            sys::cef_key_event_type_t_KEYEVENT_RAWKEYDOWN
                        } else {
                            sys::cef_key_event_type_t_KEYEVENT_KEYUP
                        },
                        modifiers: cef_mods,
                        windows_key_code: vk,
                        native_key_code: hw_code as c_int,
                        is_system_key: 0,
                        character: 0,
                        unmodified_character: 0,
                        focus_on_editable_field: 1,
                    };
                    send(host, &ev);
                    if pressed && !mods.contains(gdk::ModifierType::CONTROL_MASK) {
                        if let Some(ch) = kv.to_unicode() {
                            if !ch.is_control() || ch == '\r' || ch == '\n' {
                                ev.type_ = sys::cef_key_event_type_t_KEYEVENT_CHAR;
                                ev.character = ch as u16;
                                ev.unmodified_character = ch as u16;
                                send(host, &ev);
                            }
                        }
                    }
                }
                cef_release(host);
            }
        }
    }
}

struct ClientState {
    /// Start of the console messages that carry `eval_with_reply` results.
    marker: String,
    frame: Arc<Mutex<FrameBuffer>>,
    browser: Arc<Mutex<usize>>,
    policy: Arc<Mutex<BrowserPolicy>>,
    events: Arc<Mutex<Vec<BrowserEvent>>>,
    logical_size: Mutex<(i32, i32)>,
    scale_factor: Mutex<f32>,
}

fn create_client(state: Arc<ClientState>) -> *mut sys::cef_client_t {
    CefObject::new(
        |c: &mut sys::cef_client_t| {
            c.get_render_handler = Some(client_get_render);
            c.get_life_span_handler = Some(client_get_lifespan);
            c.get_display_handler = Some(client_get_display);
            c.get_load_handler = Some(client_get_load);
            c.get_request_handler = Some(client_get_request);
            c.get_audio_handler = Some(client_get_audio);
            c.get_find_handler = Some(client_get_find);
            c.get_jsdialog_handler = Some(client_get_jsdialog);
        },
        state,
    )
}

unsafe extern "C" fn client_get_render(self_: *mut sys::cef_client_t) -> *mut sys::cef_render_handler_t {
    let st: &Arc<ClientState> = CefObject::state_from(self_);
    let st = Arc::clone(st);
    CefObject::new(
        |h: &mut sys::cef_render_handler_t| {
            h.get_view_rect = Some(render_get_view_rect);
            h.get_screen_info = Some(render_get_screen_info);
            h.on_paint = Some(render_on_paint);
            h.on_popup_show = Some(render_on_popup_show);
            h.on_popup_size = Some(render_on_popup_size);
        },
        st,
    )
}

unsafe extern "C" fn client_get_lifespan(self_: *mut sys::cef_client_t) -> *mut sys::cef_life_span_handler_t {
    let st: &Arc<ClientState> = CefObject::state_from(self_);
    let st = Arc::clone(st);
    CefObject::new(
        |h: &mut sys::cef_life_span_handler_t| {
            h.on_after_created = Some(life_on_after_created);
            h.on_before_popup = Some(life_on_before_popup);
            h.on_before_close = Some(life_on_before_close);
        },
        st,
    )
}

unsafe extern "C" fn client_get_display(self_: *mut sys::cef_client_t) -> *mut sys::cef_display_handler_t {
    let st: &Arc<ClientState> = CefObject::state_from(self_);
    let st = Arc::clone(st);
    CefObject::new(
        |h: &mut sys::cef_display_handler_t| {
            h.on_address_change = Some(disp_on_address);
            h.on_title_change = Some(disp_on_title);
            h.on_console_message = Some(disp_on_console);
        },
        st,
    )
}

unsafe extern "C" fn client_get_load(self_: *mut sys::cef_client_t) -> *mut sys::cef_load_handler_t {
    let st: &Arc<ClientState> = CefObject::state_from(self_);
    let st = Arc::clone(st);
    CefObject::new(
        |h: &mut sys::cef_load_handler_t| {
            h.on_loading_state_change = Some(load_state_change);
            h.on_load_start = Some(load_start);
            h.on_load_end = Some(load_end);
        },
        st,
    )
}

unsafe extern "C" fn client_get_request(self_: *mut sys::cef_client_t) -> *mut sys::cef_request_handler_t {
    let st: &Arc<ClientState> = CefObject::state_from(self_);
    let st = Arc::clone(st);
    CefObject::new(
        |h: &mut sys::cef_request_handler_t| {
            h.get_resource_request_handler = Some(req_get_resource_handler);
        },
        st,
    )
}

unsafe extern "C" fn client_get_audio(self_: *mut sys::cef_client_t) -> *mut sys::cef_audio_handler_t {
    let st: &Arc<ClientState> = CefObject::state_from(self_);
    let st = Arc::clone(st);
    CefObject::new(
        |h: &mut sys::cef_audio_handler_t| {
            h.on_audio_stream_started = Some(audio_started);
            h.on_audio_stream_stopped = Some(audio_stopped);
        },
        st,
    )
}

unsafe extern "C" fn client_get_find(self_: *mut sys::cef_client_t) -> *mut sys::cef_find_handler_t {
    let st: &Arc<ClientState> = CefObject::state_from(self_);
    let st = Arc::clone(st);
    CefObject::new(
        |h: &mut sys::cef_find_handler_t| {
            h.on_find_result = Some(find_result);
        },
        st,
    )
}

unsafe extern "C" fn client_get_jsdialog(self_: *mut sys::cef_client_t) -> *mut sys::cef_jsdialog_handler_t {
    let st: &Arc<ClientState> = CefObject::state_from(self_);
    let st = Arc::clone(st);
    CefObject::new(
        |h: &mut sys::cef_jsdialog_handler_t| {
            h.on_jsdialog = Some(jsdialog_on_dialog);
        },
        st,
    )
}

/// Windowless CEF has no dialog UI of its own (it answers "cancel" at once), so page dialogs
/// go to the GTK window as `BrowserEvent::JsDialog`.
unsafe extern "C" fn jsdialog_on_dialog(
    self_: *mut sys::cef_jsdialog_handler_t,
    _browser: *mut sys::cef_browser_t,
    origin_url: *const sys::cef_string_t,
    dialog_type: sys::cef_jsdialog_type_t,
    message_text: *const sys::cef_string_t,
    default_prompt_text: *const sys::cef_string_t,
    callback: *mut sys::cef_jsdialog_callback_t,
    suppress_message: *mut c_int,
) -> c_int {
    if !suppress_message.is_null() {
        *suppress_message = 0;
    }
    if callback.is_null() {
        return 0;
    }
    let kind = match dialog_type {
        sys::cef_jsdialog_type_t_JSDIALOGTYPE_CONFIRM => JsDialogKind::Confirm,
        sys::cef_jsdialog_type_t_JSDIALOGTYPE_PROMPT => JsDialogKind::Prompt,
        _ => JsDialogKind::Alert,
    };
    cef_add_ref(callback);
    let reply = JsDialogReply(Arc::new(JsDialogCallback(Mutex::new(Some(callback as usize)))));
    let st: &Arc<ClientState> = CefObject::state_from(self_);
    st.events.lock().unwrap().push(BrowserEvent::JsDialog {
        kind,
        origin: read_cef_str(origin_url),
        message: read_cef_str(message_text),
        default_text: read_cef_str(default_prompt_text),
        reply,
    });
    1
}

unsafe extern "C" fn render_get_view_rect(
    self_: *mut sys::cef_render_handler_t,
    _browser: *mut sys::cef_browser_t,
    rect: *mut sys::cef_rect_t,
) {
    let st: &Arc<ClientState> = CefObject::state_from(self_);
    let (w, h) = *st.logical_size.lock().unwrap();
    if !rect.is_null() {
        (*rect) = sys::cef_rect_t { x: 0, y: 0, width: w.max(1), height: h.max(1) };
    }
}

unsafe extern "C" fn render_get_screen_info(
    self_: *mut sys::cef_render_handler_t,
    _browser: *mut sys::cef_browser_t,
    info: *mut sys::cef_screen_info_t,
) -> c_int {
    let st: &Arc<ClientState> = CefObject::state_from(self_);
    let (w, h) = *st.logical_size.lock().unwrap();
    let scale = (*st.scale_factor.lock().unwrap()).max(1.0);
    if !info.is_null() {
        (*info).size = std::mem::size_of::<sys::cef_screen_info_t>();
        (*info).device_scale_factor = scale;
        (*info).depth = 24;
        (*info).depth_per_component = 8;
        (*info).rect = sys::cef_rect_t { x: 0, y: 0, width: w.max(1), height: h.max(1) };
        (*info).available_rect = (*info).rect;
    }
    1
}

unsafe extern "C" fn render_on_paint(
    self_: *mut sys::cef_render_handler_t,
    _browser: *mut sys::cef_browser_t,
    type_: sys::cef_paint_element_type_t,
    _dirty_count: usize,
    _dirty: *const sys::cef_rect_t,
    buffer: *const std::ffi::c_void,
    width: c_int,
    height: c_int,
) {
    if buffer.is_null() || width <= 0 || height <= 0 {
        return;
    }
    let st: &Arc<ClientState> = CefObject::state_from(self_);
    let byte_len = (width as usize) * (height as usize) * 4;
    let slice = std::slice::from_raw_parts(buffer.cast::<u8>(), byte_len);
    let mut fb = st.frame.lock().unwrap();
    if type_ == sys::cef_paint_element_type_t_PET_POPUP {
        let p = &mut fb.popup;
        p.width = width;
        p.height = height;
        p.bgra.clear();
        p.bgra.extend_from_slice(slice);
        fb.dirty = true;
        return;
    }
    if type_ != sys::cef_paint_element_type_t_PET_VIEW {
        return;
    }
    fb.width = width;
    fb.height = height;
    fb.dirty = true;
    fb.bgra.clear();
    fb.bgra.extend_from_slice(slice);
}

unsafe extern "C" fn render_on_popup_show(
    self_: *mut sys::cef_render_handler_t,
    _browser: *mut sys::cef_browser_t,
    show: c_int,
) {
    let st: &Arc<ClientState> = CefObject::state_from(self_);
    let mut fb = st.frame.lock().unwrap();
    if show == 0 {
        // Closed: forget it, so the next one never flashes the old list.
        fb.popup = PopupLayer::default();
    } else {
        fb.popup.visible = true;
    }
    fb.dirty = true;
}

unsafe extern "C" fn render_on_popup_size(
    self_: *mut sys::cef_render_handler_t,
    _browser: *mut sys::cef_browser_t,
    rect: *const sys::cef_rect_t,
) {
    if rect.is_null() {
        return;
    }
    let st: &Arc<ClientState> = CefObject::state_from(self_);
    let r = *rect;
    let mut fb = st.frame.lock().unwrap();
    fb.popup.rect = (r.x, r.y, r.width, r.height);
    fb.dirty = true;
}

unsafe extern "C" fn life_on_after_created(
    self_: *mut sys::cef_life_span_handler_t,
    browser: *mut sys::cef_browser_t,
) {
    let st: &Arc<ClientState> = CefObject::state_from(self_);
    crate::ffi::cef_add_ref(browser);
    *st.browser.lock().unwrap() = browser as usize;
}

unsafe extern "C" fn life_on_before_popup(
    self_: *mut sys::cef_life_span_handler_t,
    _browser: *mut sys::cef_browser_t,
    _frame: *mut sys::cef_frame_t,
    _popup_id: c_int,
    target_url: *const sys::cef_string_t,
    _target_frame_name: *const sys::cef_string_t,
    _target_disposition: sys::cef_window_open_disposition_t,
    _user_gesture: c_int,
    _popup_features: *const sys::cef_popup_features_t,
    _window_info: *mut sys::cef_window_info_t,
    _client: *mut *mut sys::cef_client_t,
    _settings: *mut sys::cef_browser_settings_t,
    _extra_info: *mut *mut sys::cef_dictionary_value_t,
    _no_javascript_access: *mut c_int,
) -> c_int {
    let url = read_cef_str(target_url);
    if !url.is_empty() {
        let st: &Arc<ClientState> = CefObject::state_from(self_);
        st.events.lock().unwrap().push(BrowserEvent::OpenPopup(url));
    }
    1
}

unsafe extern "C" fn life_on_before_close(
    self_: *mut sys::cef_life_span_handler_t,
    _browser: *mut sys::cef_browser_t,
) {
    let st: &Arc<ClientState> = CefObject::state_from(self_);
    let raw = std::mem::take(&mut *st.browser.lock().unwrap());
    if raw != 0 {
        cef_release(raw as *mut sys::cef_browser_t);
    }
}

unsafe extern "C" fn disp_on_address(
    self_: *mut sys::cef_display_handler_t,
    _browser: *mut sys::cef_browser_t,
    frame: *mut sys::cef_frame_t,
    url: *const sys::cef_string_t,
) {
    if !frame.is_null() && (*frame).is_main.map(|f| f(frame)).unwrap_or(0) == 0 {
        return;
    }
    let u = read_cef_str(url);
    let st: &Arc<ClientState> = CefObject::state_from(self_);
    st.events.lock().unwrap().push(BrowserEvent::UrlChanged(u));
}

unsafe extern "C" fn disp_on_title(
    self_: *mut sys::cef_display_handler_t,
    _browser: *mut sys::cef_browser_t,
    title: *const sys::cef_string_t,
) {
    let t = read_cef_str(title);
    let st: &Arc<ClientState> = CefObject::state_from(self_);
    st.events.lock().unwrap().push(BrowserEvent::TitleChanged(t));
}

/// A random prefix per tab, so a page cannot forge script replies.
fn reply_marker() -> String {
    use std::hash::{BuildHasher, Hasher};
    let nanos = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_nanos())
        .unwrap_or_default();
    let mut out = String::from("\u{1}ulb:");
    for i in 0..2u8 {
        let mut h = std::collections::hash_map::RandomState::new().build_hasher();
        h.write_u128(nanos);
        h.write_u8(i);
        out.push_str(&format!("{:016x}", h.finish()));
    }
    out.push(':');
    out
}

/// Splits `<marker><tag>:<json>` into the tag and the JSON.
fn parse_reply<'a>(marker: &str, message: &'a str) -> Option<(&'a str, &'a str)> {
    message.strip_prefix(marker)?.split_once(':')
}

unsafe extern "C" fn disp_on_console(
    self_: *mut sys::cef_display_handler_t,
    _browser: *mut sys::cef_browser_t,
    _level: sys::cef_log_severity_t,
    message: *const sys::cef_string_t,
    _source: *const sys::cef_string_t,
    _line: c_int,
) -> c_int {
    let st: &Arc<ClientState> = CefObject::state_from(self_);
    let text = read_cef_str(message);
    let Some((tag, value)) = parse_reply(&st.marker, &text) else {
        return 0;
    };
    st.events.lock().unwrap().push(BrowserEvent::ScriptReply {
        tag: tag.to_string(),
        value: value.to_string(),
    });
    1
}


unsafe extern "C" fn load_state_change(
    self_: *mut sys::cef_load_handler_t,
    _browser: *mut sys::cef_browser_t,
    is_loading: c_int,
    can_go_back: c_int,
    can_go_forward: c_int,
) {
    let st: &Arc<ClientState> = CefObject::state_from(self_);
    st.events
        .lock()
        .unwrap()
        .push(BrowserEvent::LoadingChanged {
            loading: is_loading != 0,
            can_go_back: can_go_back != 0,
            can_go_forward: can_go_forward != 0,
        });
}

unsafe extern "C" fn load_start(
    self_: *mut sys::cef_load_handler_t,
    _browser: *mut sys::cef_browser_t,
    frame: *mut sys::cef_frame_t,
    _transition_type: sys::cef_transition_type_t,
) {
    if frame.is_null() {
        return;
    }
    let url = (*frame).get_url.map(|f| take_userfree_str(f(frame))).unwrap_or_default();
    let is_selftest = url.contains("selftest.html");
    if is_internal_url(&url) && !is_selftest {
        return;
    }
    let st: &Arc<ClientState> = CefObject::state_from(self_);
    let (stealth, cosmetic, early_scripts) = {
        let p = st.policy.lock().unwrap();
        let stealth = if p.ua_profile == "macos-edge" {
            let prof = &MAC_DEVICE_PROFILES[p.mac_profile_idx % MAC_DEVICE_PROFILES.len()];
            Some(build_mac_stealth_script(prof, Some(&p.user_agent_string)))
        } else {
            None
        };
        let cosmetic = if p.adblock_enabled && !is_selftest {
            Some(cosmetic_script(true, &p.adblock_disabled_hosts))
        } else {
            None
        };
        (
            stealth,
            cosmetic,
            if is_selftest {
                Vec::new()
            } else {
                p.early_scripts_js.clone()
            },
        )
    };
    if let Some(exec) = (*frame).execute_java_script {
        let src = CefStr::from_str("");
        if let Some(js) = stealth {
            let cs = CefStr::from_str(&js);
            exec(frame, cs.as_ptr(), src.as_ptr(), 1);
        }
        if let Some(cjs) = cosmetic {
            let cs = CefStr::from_str(&cjs);
            exec(frame, cs.as_ptr(), src.as_ptr(), 1);
        }
        for js in early_scripts {
            let cs = CefStr::from_str(&js);
            exec(frame, cs.as_ptr(), src.as_ptr(), 1);
        }
    }
}

unsafe extern "C" fn load_end(
    self_: *mut sys::cef_load_handler_t,
    _browser: *mut sys::cef_browser_t,
    frame: *mut sys::cef_frame_t,
    _http_status: c_int,
) {
    if frame.is_null() {
        return;
    }
    let url = (*frame).get_url.map(|f| take_userfree_str(f(frame))).unwrap_or_default();
    if is_internal_url(&url) {
        return;
    }
    let st: &Arc<ClientState> = CefObject::state_from(self_);
    let (audio_js, idle_scripts) = {
        let p = st.policy.lock().unwrap();
        (p.audio_dsp_js.clone(), p.idle_scripts_js.clone())
    };
    if let Some(exec) = (*frame).execute_java_script {
        let src = CefStr::from_str("");
        if !audio_js.is_empty() {
            let cs = CefStr::from_str(&audio_js);
            exec(frame, cs.as_ptr(), src.as_ptr(), 1);
        }
        let diag = CefStr::from_str(VIDEO_DIAGNOSTICS_JS);
        exec(frame, diag.as_ptr(), src.as_ptr(), 1);
        for js in idle_scripts {
            let cs = CefStr::from_str(&js);
            exec(frame, cs.as_ptr(), src.as_ptr(), 1);
        }
    }
}

unsafe extern "C" fn req_get_resource_handler(
    self_: *mut sys::cef_request_handler_t,
    _browser: *mut sys::cef_browser_t,
    _frame: *mut sys::cef_frame_t,
    _request: *mut sys::cef_request_t,
    _is_navigation: c_int,
    _is_download: c_int,
    _request_initiator: *const sys::cef_string_t,
    _disable_default_handling: *mut c_int,
) -> *mut sys::cef_resource_request_handler_t {
    let st: &Arc<ClientState> = CefObject::state_from(self_);
    let st = Arc::clone(st);
    CefObject::new(
        |h: &mut sys::cef_resource_request_handler_t| {
            h.on_before_resource_load = Some(res_req_before_load);
            h.get_resource_handler = Some(res_req_get_handler);
        },
        st,
    )
}

unsafe extern "C" fn res_req_before_load(
    self_: *mut sys::cef_resource_request_handler_t,
    _browser: *mut sys::cef_browser_t,
    frame: *mut sys::cef_frame_t,
    request: *mut sys::cef_request_t,
    _callback: *mut sys::cef_callback_t,
) -> sys::cef_return_value_t {
    if request.is_null() {
        return sys::cef_return_value_t_RV_CONTINUE;
    }
    let url = (*request).get_url.map(|f| take_userfree_str(f(request))).unwrap_or_default();
    if is_internal_url(&url) {
        return sys::cef_return_value_t_RV_CONTINUE;
    }

    let st: &Arc<ClientState> = CefObject::state_from(self_);
    let (profile, ver, adblock_on, disabled_hosts) = {
        let p = st.policy.lock().unwrap();
        (
            p.ua_profile.clone(),
            p.mac_platform_version.clone(),
            p.adblock_enabled,
            p.adblock_disabled_hosts.clone(),
        )
    };

    // 1. Adblock evaluation
    if adblock_on {
        let page_url = if !frame.is_null() {
            (*frame).get_url.map(|f| take_userfree_str(f(frame))).unwrap_or_default()
        } else {
            String::new()
        };
        let top_host = extract_host(&page_url);
        let site_disabled = !top_host.is_empty()
            && disabled_hosts
                .iter()
                .any(|h| h.eq_ignore_ascii_case(&top_host));
        if !site_disabled {
            let rt = (*request)
                .get_resource_type
                .map(|f| map_cef_resource_type(f(request)))
                .unwrap_or(ResourceKind::Other);
            let dec = evaluate(&url, &top_host, rt);
            if dec.block && dec.surrogate.is_none() {
                st.events.lock().unwrap().push(BrowserEvent::BlockedResource);
                return sys::cef_return_value_t_RV_CANCEL;
            }
        }
    }

    // 2. MacStealth HTTP User-Agent + Client Hints
    if profile == "macos-edge" {
        let ua_k = CefStr::from_str("User-Agent");
        let existing_ua = (*request)
            .get_header_by_name
            .map(|f| take_userfree_str(f(request, ua_k.as_ptr())))
            .unwrap_or_default();
        let base_ua = if existing_ua.is_empty() {
            "Mozilla/5.0 (X11; Linux x86_64) AppleWebKit/537.36 (KHTML, like Gecko) Chrome/156.0.0.0 Safari/537.36".to_string()
        } else {
            existing_ua
        };
        if let Some(set_hdr) = (*request).set_header_by_name {
            for (k, v) in macos_edge_request_headers(&base_ua, &profile, &ver) {
                let ck = CefStr::from_str(&k);
                let cv = CefStr::from_str(&v);
                set_hdr(request, ck.as_ptr(), cv.as_ptr(), 1);
            }
        }
    }

    sys::cef_return_value_t_RV_CONTINUE
}

unsafe extern "C" fn res_req_get_handler(
    self_: *mut sys::cef_resource_request_handler_t,
    _browser: *mut sys::cef_browser_t,
    frame: *mut sys::cef_frame_t,
    request: *mut sys::cef_request_t,
) -> *mut sys::cef_resource_handler_t {
    if request.is_null() {
        return ptr::null_mut();
    }
    let st: &Arc<ClientState> = CefObject::state_from(self_);
    let (adblock_on, disabled_hosts) = {
        let p = st.policy.lock().unwrap();
        (p.adblock_enabled, p.adblock_disabled_hosts.clone())
    };
    if !adblock_on {
        return ptr::null_mut();
    }
    let url = (*request).get_url.map(|f| take_userfree_str(f(request))).unwrap_or_default();
    let page_url = if !frame.is_null() {
        (*frame).get_url.map(|f| take_userfree_str(f(frame))).unwrap_or_default()
    } else {
        String::new()
    };
    let top_host = extract_host(&page_url);
    if !top_host.is_empty()
        && disabled_hosts
            .iter()
            .any(|h| h.eq_ignore_ascii_case(&top_host))
    {
        return ptr::null_mut();
    }
    let rt = (*request)
        .get_resource_type
        .map(|f| map_cef_resource_type(f(request)))
        .unwrap_or(ResourceKind::Other);
    let dec = evaluate(&url, &top_host, rt);
    if let Some(js_body) = dec.surrogate {
        return make_static_resource_handler(200, "application/javascript", js_body.as_bytes().to_vec());
    }
    ptr::null_mut()
}

unsafe extern "C" fn audio_started(
    self_: *mut sys::cef_audio_handler_t,
    _browser: *mut sys::cef_browser_t,
    _params: *const sys::cef_audio_parameters_t,
    _channels: c_int,
) {
    let st: &Arc<ClientState> = CefObject::state_from(self_);
    st.events.lock().unwrap().push(BrowserEvent::AudioChanged(true));
}

unsafe extern "C" fn audio_stopped(
    self_: *mut sys::cef_audio_handler_t,
    _browser: *mut sys::cef_browser_t,
) {
    let st: &Arc<ClientState> = CefObject::state_from(self_);
    st.events.lock().unwrap().push(BrowserEvent::AudioChanged(false));
}

unsafe extern "C" fn find_result(
    self_: *mut sys::cef_find_handler_t,
    _browser: *mut sys::cef_browser_t,
    _identifier: c_int,
    count: c_int,
    _selection_rect: *const sys::cef_rect_t,
    active_match_ordinal: c_int,
    _final_update: c_int,
) {
    let st: &Arc<ClientState> = CefObject::state_from(self_);
    st.events.lock().unwrap().push(BrowserEvent::FindResult {
        count,
        active_ordinal: active_match_ordinal,
    });
}

#[cfg(test)]
mod reply_tests {
    use super::{parse_reply, reply_marker};

    #[test]
    fn replies_need_the_tabs_marker() {
        let m = reply_marker();
        assert_ne!(m, reply_marker());
        let msg = format!("{m}extract:{{\"a\":\"x:y\"}}");
        assert_eq!(parse_reply(&m, &msg), Some(("extract", "{\"a\":\"x:y\"}")));
        assert_eq!(parse_reply(&m, "\u{1}ulb:0000:extract:true"), None);
        assert_eq!(parse_reply(&m, "hello"), None);
    }
}

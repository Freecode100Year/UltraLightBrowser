use crate::ffi::{read_cef_str, take_userfree_str, CefObject, CefStr, sys};
use std::ffi::c_void;
use std::os::raw::c_int;
use std::sync::{Arc, Mutex};
use ulb_core::internal_pages::{lookup_asset, page_name};

/// Answer to one `__rpc` request: ready now, or produced later by `RpcResponder::send`.
pub enum RpcReply {
    Now(String),
    /// Called once with the responder; it may answer from any thread, at any time.
    Later(Box<dyn FnOnce(RpcResponder) + Send>),
}

pub type RpcCallback = Arc<Mutex<Box<dyn FnMut(&str) -> RpcReply + Send>>>;

/// Completes a deferred `__rpc` request. Dropping it unanswered completes the request with
/// `fallback` so the page never waits forever.
pub struct RpcResponder {
    slot: Arc<AsyncSlot>,
    fallback: String,
    sent: bool,
}

impl RpcResponder {
    pub fn send(mut self, json: String) {
        self.sent = true;
        self.slot.complete(json.into_bytes());
    }
}

impl Drop for RpcResponder {
    fn drop(&mut self) {
        if !self.sent {
            self.slot.complete(std::mem::take(&mut self.fallback).into_bytes());
        }
    }
}

struct SendPtr(*mut sys::cef_callback_t);
// SAFETY: CEF callbacks are refcounted thread-safe objects; `cont` may run on any thread.
unsafe impl Send for SendPtr {}

#[derive(Default)]
struct AsyncState {
    body: Option<Vec<u8>>,
    offset: usize,
    waiting: Option<SendPtr>,
    canceled: bool,
}

#[derive(Default)]
struct AsyncSlot {
    state: Mutex<AsyncState>,
}

impl AsyncSlot {
    fn complete(&self, bytes: Vec<u8>) {
        let waiting = {
            let mut st = self.state.lock().unwrap();
            if st.body.is_some() {
                return;
            }
            st.body = Some(bytes);
            st.waiting.take()
        };
        if let Some(SendPtr(cb)) = waiting {
            unsafe {
                if let Some(cont) = (*cb).cont {
                    cont(cb);
                }
                crate::ffi::cef_release(cb);
            }
        }
    }
}

fn make_async_resource_handler(slot: Arc<AsyncSlot>) -> *mut sys::cef_resource_handler_t {
    CefObject::new(
        |h: &mut sys::cef_resource_handler_t| {
            h.open = Some(async_open);
            h.get_response_headers = Some(async_headers);
            h.read = Some(async_read);
            h.cancel = Some(async_cancel);
        },
        slot,
    )
}

unsafe extern "C" fn async_open(
    self_: *mut sys::cef_resource_handler_t,
    _request: *mut sys::cef_request_t,
    handle_request: *mut c_int,
    callback: *mut sys::cef_callback_t,
) -> c_int {
    let slot: &Arc<AsyncSlot> = CefObject::state_from(self_);
    let mut st = slot.state.lock().unwrap();
    let ready = st.body.is_some() || callback.is_null();
    if !ready {
        crate::ffi::cef_add_ref(callback);
        st.waiting = Some(SendPtr(callback));
    }
    if !handle_request.is_null() {
        *handle_request = c_int::from(ready);
    }
    1
}

unsafe extern "C" fn async_headers(
    self_: *mut sys::cef_resource_handler_t,
    response: *mut sys::cef_response_t,
    response_length: *mut i64,
    _redirect_url: *mut sys::cef_string_t,
) {
    let slot: &Arc<AsyncSlot> = CefObject::state_from(self_);
    let len = slot.state.lock().unwrap().body.as_ref().map_or(0, Vec::len);
    if !response.is_null() {
        if let Some(set_status) = (*response).set_status {
            set_status(response, 200);
        }
        let cs = CefStr::from_str("application/json");
        if let Some(set_mime) = (*response).set_mime_type {
            set_mime(response, cs.as_ptr());
        }
        let cc_k = CefStr::from_str("Cache-Control");
        let cc_v = CefStr::from_str("no-store");
        if let Some(set_hdr) = (*response).set_header_by_name {
            set_hdr(response, cc_k.as_ptr(), cc_v.as_ptr(), 1);
        }
    }
    if !response_length.is_null() {
        *response_length = len as i64;
    }
}

unsafe extern "C" fn async_read(
    self_: *mut sys::cef_resource_handler_t,
    data_out: *mut c_void,
    bytes_to_read: c_int,
    bytes_read: *mut c_int,
    _callback: *mut sys::cef_resource_read_callback_t,
) -> c_int {
    let slot: &Arc<AsyncSlot> = CefObject::state_from(self_);
    let mut st = slot.state.lock().unwrap();
    let st = &mut *st;
    let body = st.body.as_deref().unwrap_or_default();
    let avail = body.len().saturating_sub(st.offset);
    if avail == 0 || bytes_to_read <= 0 || data_out.is_null() || st.canceled {
        if !bytes_read.is_null() {
            *bytes_read = 0;
        }
        return 0;
    }
    let n = avail.min(bytes_to_read as usize);
    std::ptr::copy_nonoverlapping(body.as_ptr().add(st.offset), data_out.cast::<u8>(), n);
    st.offset += n;
    if !bytes_read.is_null() {
        *bytes_read = n as c_int;
    }
    1
}

unsafe extern "C" fn async_cancel(self_: *mut sys::cef_resource_handler_t) {
    let slot: &Arc<AsyncSlot> = CefObject::state_from(self_);
    let waiting = {
        let mut st = slot.state.lock().unwrap();
        st.canceled = true;
        st.waiting.take()
    };
    if let Some(SendPtr(cb)) = waiting {
        crate::ffi::cef_release(cb);
    }
}

/// JS shim injected ahead of `ui.js` inside `https://ulb.internal/*.html` pages so existing UI pages
/// seamlessly communicate over `POST https://ulb.internal/__rpc`.
const BRIDGE_JS: &str = r#"(function(){
  if (window.chrome && window.chrome.webview) return;
  const listeners = new Set();
  // The browser pushes events (`{ event, data }`, e.g. "tabs" or "library") through this.
  Object.defineProperty(window, "__ulbHostEvent", { value(m) {
    const ev = { data: m };
    listeners.forEach(fn => { try { fn(ev); } catch (e) {} });
  } });
  window.chrome = window.chrome || {};
  window.chrome.webview = {
    addEventListener(type, fn) { if (type === "message" && typeof fn === "function") listeners.add(fn); },
    removeEventListener(type, fn) { if (type === "message") listeners.delete(fn); },
    postMessage(msg) {
      fetch("https://ulb.internal/__rpc", {
        method: "POST",
        headers: { "content-type": "application/json" },
        body: JSON.stringify(msg)
      }).then(r => r.json()).then(resp => {
        const ev = { data: resp };
        listeners.forEach(fn => { try { fn(ev); } catch (e) {} });
      }).catch(err => {
        if (msg && msg.id) {
          const ev = { data: { id: msg.id, error: String(err) } };
          listeners.forEach(fn => { try { fn(ev); } catch (e) {} });
        }
      });
    }
  };
})();"#;

/// The pages talk to the browser with `fetch("/__rpc")`. A page whose CSP has no
/// `connect-src` and `default-src 'none'` (reader.html) would refuse that, so let it
/// connect to its own origin.
fn allow_rpc_in_csp(html: &str) -> std::borrow::Cow<'_, str> {
    const META: &str = "http-equiv=\"Content-Security-Policy\" content=\"";
    let Some(start) = html.find(META).map(|i| i + META.len()) else {
        return html.into();
    };
    let policy = &html[start..start + html[start..].find('"').unwrap_or(0)];
    if policy.contains("connect-src") {
        return html.into();
    }
    let mut out = String::with_capacity(html.len() + 24);
    out.push_str(&html[..start]);
    out.push_str("connect-src 'self'; ");
    out.push_str(&html[start..]);
    out.into()
}


struct ResourceData {
    status: c_int,
    mime: String,
    body: Mutex<ResourceCursor>,
}

struct ResourceCursor {
    bytes: Vec<u8>,
    offset: usize,
}

/// Allocates a static in-memory `cef_resource_handler_t` returning `status`, `mime`, and `bytes`.
pub fn make_static_resource_handler(
    status: c_int,
    mime: &str,
    bytes: Vec<u8>,
) -> *mut sys::cef_resource_handler_t {
    CefObject::new(
        |h: &mut sys::cef_resource_handler_t| {
            h.open = Some(res_open);
            h.get_response_headers = Some(res_headers);
            h.read = Some(res_read);
        },
        ResourceData {
            status,
            mime: mime.to_string(),
            body: Mutex::new(ResourceCursor { bytes, offset: 0 }),
        },
    )
}

unsafe extern "C" fn res_open(
    _self_: *mut sys::cef_resource_handler_t,
    _request: *mut sys::cef_request_t,
    handle_request: *mut c_int,
    _callback: *mut sys::cef_callback_t,
) -> c_int {
    if !handle_request.is_null() {
        *handle_request = 1;
    }
    1
}

unsafe extern "C" fn res_headers(
    self_: *mut sys::cef_resource_handler_t,
    response: *mut sys::cef_response_t,
    response_length: *mut i64,
    _redirect_url: *mut sys::cef_string_t,
) {
    let data: &ResourceData = CefObject::state_from(self_);
    if !response.is_null() {
        if let Some(set_status) = (*response).set_status {
            set_status(response, data.status);
        }
        let mime_only = data.mime.split(';').next().unwrap_or("text/plain").trim();
        let cs = CefStr::from_str(mime_only);
        if let Some(set_mime) = (*response).set_mime_type {
            set_mime(response, cs.as_ptr());
        }
        let cc_k = CefStr::from_str("Cache-Control");
        let cc_v = CefStr::from_str("no-store");
        if let Some(set_hdr) = (*response).set_header_by_name {
            set_hdr(response, cc_k.as_ptr(), cc_v.as_ptr(), 1);
        }
    }
    if !response_length.is_null() {
        *response_length = data.body.lock().unwrap().bytes.len() as i64;
    }
}

unsafe extern "C" fn res_read(
    self_: *mut sys::cef_resource_handler_t,
    data_out: *mut c_void,
    bytes_to_read: c_int,
    bytes_read: *mut c_int,
    _callback: *mut sys::cef_resource_read_callback_t,
) -> c_int {
    let data: &ResourceData = CefObject::state_from(self_);
    let mut cur = data.body.lock().unwrap();
    let avail = cur.bytes.len().saturating_sub(cur.offset);
    if avail == 0 || bytes_to_read <= 0 || data_out.is_null() {
        if !bytes_read.is_null() {
            *bytes_read = 0;
        }
        return 0;
    }
    let n = avail.min(bytes_to_read as usize);
    std::ptr::copy_nonoverlapping(
        cur.bytes.as_ptr().add(cur.offset),
        data_out.cast::<u8>(),
        n,
    );
    cur.offset += n;
    if !bytes_read.is_null() {
        *bytes_read = n as c_int;
    }
    1
}

/// State for the `https://ulb.internal/` scheme factory.
#[derive(Clone)]
pub struct InternalSchemeState {
    pub rpc: RpcCallback,
}

pub fn create_internal_scheme_factory(
    state: InternalSchemeState,
) -> *mut sys::cef_scheme_handler_factory_t {
    CefObject::new(
        |f: &mut sys::cef_scheme_handler_factory_t| {
            f.create = Some(factory_create);
        },
        state,
    )
}

unsafe fn read_post_body(request: *mut sys::cef_request_t) -> String {
    let Some(get_post) = (*request).get_post_data else {
        return String::new();
    };
    let post = get_post(request);
    if post.is_null() {
        return String::new();
    }
    let mut result = String::new();
    let mut count = (*post).get_element_count.map(|f| f(post)).unwrap_or(0);
    if count > 0 {
        if let Some(get_els) = (*post).get_elements {
            let mut elements: Vec<*mut sys::cef_post_data_element_t> =
                vec![std::ptr::null_mut(); count];
            get_els(post, &mut count, elements.as_mut_ptr());
            for el in elements.into_iter().take(count) {
                if el.is_null() {
                    continue;
                }
                let size = (*el).get_bytes_count.map(|f| f(el)).unwrap_or(0);
                if size > 0 && size <= 4 * 1024 * 1024 {
                    let mut buf = vec![0u8; size];
                    if let Some(get_b) = (*el).get_bytes {
                        let read = get_b(el, size, buf.as_mut_ptr().cast::<c_void>());
                        buf.truncate(read);
                        result.push_str(&String::from_utf8_lossy(&buf));
                    }
                }
                crate::ffi::cef_release(el);
            }
        }
    }
    crate::ffi::cef_release(post);
    result
}

unsafe extern "C" fn factory_create(
    self_: *mut sys::cef_scheme_handler_factory_t,
    _browser: *mut sys::cef_browser_t,
    _frame: *mut sys::cef_frame_t,
    _scheme_name: *const sys::cef_string_t,
    request: *mut sys::cef_request_t,
) -> *mut sys::cef_resource_handler_t {
    if request.is_null() {
        return std::ptr::null_mut();
    }
    let state: &InternalSchemeState = CefObject::state_from(self_);
    let url = (*request)
        .get_url
        .map(|f| take_userfree_str(f(request)))
        .unwrap_or_default();

    let path = page_name(&url).unwrap_or_default();
    if path == "__rpc" {
        let req_json = read_post_body(request);
        let reply = state.rpc.lock().unwrap()(req_json.as_str());
        return match reply {
            RpcReply::Now(resp) => {
                make_static_resource_handler(200, "application/json", resp.into_bytes())
            }
            RpcReply::Later(start) => {
                let slot = Arc::new(AsyncSlot::default());
                let handler = make_async_resource_handler(Arc::clone(&slot));
                let id = serde_json::from_str::<serde_json::Value>(&req_json)
                    .ok()
                    .and_then(|v| v.get("id").cloned())
                    .unwrap_or(serde_json::Value::Null);
                start(RpcResponder {
                    slot,
                    fallback: serde_json::json!({ "id": id, "error": "操作没有完成，请重试" }).to_string(),
                    sent: false,
                });
                handler
            }
        };
    }
    if path == "__bridge.js" {
        return make_static_resource_handler(
            200,
            "application/javascript",
            BRIDGE_JS.as_bytes().to_vec(),
        );
    }

    if let Some((bytes, mime)) = lookup_asset(&url) {
        if mime.starts_with("text/html") {
            let html = String::from_utf8_lossy(bytes);
            let patched = allow_rpc_in_csp(&html).replacen(
                "<script src=\"ui.js\">",
                "<script src=\"__bridge.js\"></script><script src=\"ui.js\">",
                1,
            );
            return make_static_resource_handler(200, mime, patched.into_bytes());
        }
        return make_static_resource_handler(200, mime, bytes.to_vec());
    }

    let _ = read_cef_str(std::ptr::null());
    make_static_resource_handler(404, "text/plain", b"Not Found".to_vec())
}

#[cfg(test)]
mod csp_tests {
    use super::allow_rpc_in_csp;

    #[test]
    fn reader_page_may_reach_the_bridge() {
        let reader = r#"<meta http-equiv="Content-Security-Policy" content="default-src 'none'; script-src 'self'">"#;
        assert_eq!(
            allow_rpc_in_csp(reader),
            r#"<meta http-equiv="Content-Security-Policy" content="connect-src 'self'; default-src 'none'; script-src 'self'">"#
        );
        let done = r#"<meta http-equiv="Content-Security-Policy" content="connect-src 'self'; default-src 'none'">"#;
        assert_eq!(allow_rpc_in_csp(done), done);
        assert_eq!(allow_rpc_in_csp("<p>no policy</p>"), "<p>no policy</p>");
    }
}

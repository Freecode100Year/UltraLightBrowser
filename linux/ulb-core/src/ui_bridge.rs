use crate::config::{migrate_mac_platform_version, AppSettings, ConfigStore};
use crate::extension_pkg::{find_recommended_extension, recommended_extensions};
use crate::extensions_store::ExtensionsStore;
use crate::internal_pages::{internal_url, is_internal_url, page_name};
use crate::library::{Library, SavedTab, BOOKMARKS_FOLDER, FAVORITES_FOLDER};
use crate::line_store::{LineEntry, LineStore};
use crate::user_scripts::UserScriptStore;
use crate::util::{domain_of, now_epoch_ms};
use crate::warp_host::WarpStatus;
use serde_json::{json, Value};

/// Lightweight snapshot of one open browser tab passed to UI bridge queries (`getTabs`, `saveGroup`, `getArticle`).
#[derive(Debug, Clone)]
pub struct TabView {
    pub id: u64,
    pub title: String,
    pub url: String,
    pub loading: bool,
    pub audio: bool,
    pub muted: bool,
    pub active: bool,
    pub reader_source: String,
}

/// Active reader article state passed when the current tab is `reader.html`.
#[derive(Debug, Clone, Default)]
pub struct ReaderView {
    pub title: String,
    pub byline: String,
    pub site_name: String,
    pub url: String,
    pub html: String,
}

/// Host side effects emitted by a UI RPC command for the shell/runtime to execute.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SideEffect {
    SaveConfig,
    SaveLibrary,
    SaveLines,
    SyncAdblock,
    RestartWarp,
    RescanWarp,
    ScriptsChanged,
    ReloadExtensionsRuntime,
    OpenExtensionPage { dir: String, options: bool },
    OpenUrl { url: String, new_tab: bool, activate: bool },
    NewPrivateWindow,
    ActivateTab(u64),
    CloseTab(u64),
    NewTab(bool),
    CloseOverview,
    ExitReader,
}

/// Work a command cannot finish while the stores are locked: it runs on a helper thread or
/// needs the GTK main thread, and answers the page when it is done (`reply_ok` / `reply_err`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Deferred {
    /// Check share links with `ulb-warp -probe -parse-only`, then add the usable ones.
    AddLines { links: Vec<String> },
    /// Measure lines with `ulb-warp -probe`; answers `{ id: { ms } | { error } }`.
    ProbeLines { lines: Vec<LineEntry> },
    /// Download a subscription; `sub_id` empty adds a new one named `name`. Answers `{ count, skipped }`.
    FetchSub { sub_id: String, url: String, name: String },
    /// Download and verify a recommended extension into the staging file.
    DownloadRecommended { key: String },
    /// Ask for an unpacked extension folder (`folder`) or a .crx / .zip file, then install it.
    PickExtension { folder: bool },
    /// Ask for a user script file, then install it or ask the page for its sites.
    PickScriptFile,
}

/// Result of dispatching one JSON RPC message from an internal `ulb.internal` page.
#[derive(Debug, Clone)]
pub struct RpcOutcome {
    pub response_json: String,
    pub side_effects: Vec<SideEffect>,
    /// When set, `response_json` is empty: the page gets its answer once this work is done.
    pub deferred: Option<(Value, Deferred)>,
}

/// JSON answer `{ id, result }` for a request.
pub fn reply_ok(id: &Value, result: Value) -> String {
    json!({ "id": id, "result": result }).to_string()
}

/// JSON answer `{ id, error }` for a request; the page shows `msg`.
pub fn reply_err(id: &Value, msg: &str) -> String {
    json!({ "id": id, "error": msg }).to_string()
}

/// Mutable references to browser stores and current UI context for RPC dispatch.
pub struct BridgeContext<'a> {
    pub config: &'a mut ConfigStore,
    pub library: &'a mut Library,
    pub lines: &'a mut LineStore,
    pub extensions: &'a mut ExtensionsStore,
    pub scripts: &'a mut UserScriptStore,
    pub warp: &'a WarpStatus,
    pub tabs: &'a [TabView],
    pub reader: Option<&'a ReaderView>,
    pub private_mode: bool,
    pub active_tab_id: u64,
    pub total_blocked_ads: u64,
}

fn str_arg(args: &Value, key: &str) -> String {
    args.get(key)
        .and_then(|v| v.as_str())
        .unwrap_or_default()
        .to_string()
}

fn bool_arg(args: &Value, key: &str, default: bool) -> bool {
    args.get(key).and_then(|v| v.as_bool()).unwrap_or(default)
}

fn ok_response(id: &Value, result: Value, side_effects: Vec<SideEffect>) -> RpcOutcome {
    RpcOutcome {
        response_json: reply_ok(id, result),
        side_effects,
        deferred: None,
    }
}

fn err_response(id: &Value, msg: &str) -> RpcOutcome {
    RpcOutcome {
        response_json: reply_err(id, msg),
        side_effects: Vec::new(),
        deferred: None,
    }
}

fn deferred_response(id: &Value, work: Deferred, side_effects: Vec<SideEffect>) -> RpcOutcome {
    RpcOutcome {
        response_json: String::new(),
        side_effects,
        deferred: Some((id.clone(), work)),
    }
}

/// Splits pasted text into trimmed non-empty lines.
/// Where a downloaded recommended extension waits between `downloadRecommendedExtension`
/// and `installRecommendedExtension`.
pub fn recommended_staging_file(ext: &ExtensionsStore, key: &str) -> std::path::PathBuf {
    ext.folder().join(format!(".staging-download-{key}"))
}

fn split_lines(text: &str) -> Vec<String> {
    text.lines()
        .map(str::trim)
        .filter(|l| !l.is_empty())
        .map(str::to_string)
        .collect()
}

/// The settings page's network status line, e.g. "已连接，入口 162.159.192.1:2408".
fn warp_status_text(s: &AppSettings, w: &WarpStatus) -> String {
    let mut text = if !s.warp_enabled {
        "已关闭".to_string()
    } else if w.up {
        "已连接".to_string()
    } else if !w.error.is_empty() && !w.running && w.port == 0 {
        format!("不可用（{}）", w.error)
    } else if w.reason.is_empty() && w.error.is_empty() {
        "正在连接…".to_string()
    } else {
        let mut t = if s.warp_fail_closed || s.use_line {
            "未连接（已阻止联网）".to_string()
        } else {
            "未连接（直接连接）".to_string()
        };
        match w.reason.as_str() {
            "noipv6" => t.push_str("：本机没有 IPv6 网络，这条线路需要 IPv6"),
            "unreachable" => t.push_str("：连不到入口服务器"),
            "handshake" => t.push_str("：入口服务器拒绝了连接，链接可能已失效"),
            _ => {}
        }
        t
    };
    if s.warp_enabled && !w.endpoint.is_empty() {
        text.push_str("，入口 ");
        text.push_str(&w.endpoint);
    }
    text
}

fn extensions_json(ext: &mut ExtensionsStore) -> Value {
    let list: Vec<Value> = ext
        .list()
        .iter()
        .map(|e| {
            json!({
                "dir": e.dir,
                "name": e.name,
                "version": e.version,
                "description": e.description,
                "enabled": e.enabled,
                "loaded": !e.id.is_empty(),
                "error": e.error,
                "popup": !e.popup.is_empty(),
                "options": !e.options.is_empty(),
                "proxy": e.proxy,
                "source": e.source,
            })
        })
        .collect();
    Value::Array(list)
}

fn scripts_json(scripts: &UserScriptStore) -> Value {
    let list: Vec<Value> = scripts
        .scripts()
        .iter()
        .map(|s| {
            let sites: Vec<&String> = s.matches.iter().chain(s.includes.iter()).collect();
            json!({
                "id": s.id,
                "name": s.name,
                "version": s.version,
                "description": s.description,
                "sites": sites,
                "enabled": s.enabled,
                "ignored": s.ignored,
                "runAt": s.run_at,
            })
        })
        .collect();
    Value::Array(list)
}

fn lines_snapshot(ctx: &BridgeContext<'_>) -> Value {
    let lines: Vec<Value> = ctx
        .lines
        .lines()
        .iter()
        .map(|l| {
            json!({
                "id": l.id,
                "name": l.name,
                "proto": LineStore::protocol_of(&l.link),
                "server": LineStore::server_of(&l.link),
                "sub": l.sub,
            })
        })
        .collect();
    let subs: Vec<Value> = ctx
        .lines
        .subs()
        .iter()
        .map(|s| {
            json!({
                "id": s.id,
                "name": s.name,
                "url": s.url,
                "updated": s.updated,
                "count": s.count,
            })
        })
        .collect();
    json!({
        "selected": ctx.lines.selected(),
        "lines": lines,
        "subs": subs,
        "autoMax": LineStore::AUTO_MAX,
    })
}

fn settings_snapshot(ctx: &BridgeContext<'_>) -> Value {
    let s = &ctx.config.settings;
    json!({
        "platform": "linux",
        "version": ctx.scripts.app_version(),
        "startupPage": s.startup_page,
        "newTabPage": s.new_tab_page,
        "startUrl": s.start_url,
        "homeUrl": s.start_url,
        "supportsUiOpacity": false,
        "supportsVideoEnhancement": false,
        "networkMode": if !s.warp_enabled { "direct" } else if s.use_line { "line" } else { "warp" },
        "lineMode": s.warp_enabled && s.use_line,
        "warpStatus": warp_status_text(s, ctx.warp),
        "siteCount": ctx.library.site_count(),
        "preloadAvailable": false,
        "supportsPreload": false,
        "searchEngine": s.search_engine,
        "userAgentProfile": s.user_agent_profile,
        "macPlatformVersion": s.mac_platform_version,
        "supportsTabSuspend": false,
        "hardwareAcceleration": s.hardware_acceleration,
        "videoEnhancement": s.video_enhancement,
        "enableAdBlock": s.enable_ad_block,
        "saveHistory": s.save_history,
        "preloadLinks": s.preload_links,
        "warpEnabled": s.warp_enabled,
        "warpFailClosed": s.warp_fail_closed,
        "useLine": s.use_line,
        "systemAudioPassthrough": s.system_audio_passthrough,
        "enableSurroundSound": s.enable_surround_sound,
        "surroundSoundMode": s.surround_sound_mode,
        "audioDeviceMode": s.audio_device_mode,
        "enableDeEsser": s.enable_de_esser,
        "enableNightMode": s.enable_night_mode,
        "enableVocalBoost": s.enable_vocal_boost,
        "audioVolumeBoost": s.audio_volume_boost,
        "enableMonoDownmix": s.enable_mono_downmix,
        "startShowFavorites": s.start_show_favorites,
        "startShowReading": s.start_show_reading,
        "startBackground": s.start_background,
        "readerTheme": s.reader_theme,
        "readerFont": s.reader_font,
        "readerFontSize": s.reader_font_size,
    })
}

/// Applies one `setSetting` from a page. Keys and values are the ones the shared UI pages send
/// (the same contract as the Windows build); anything else is refused with a message.
fn apply_setting(s: &mut AppSettings, key: &str, v: &Value, fx: &mut Vec<SideEffect>) -> Result<(), String> {
    let invalid = || "invalid value".to_string();
    let boolean = || v.as_bool().ok_or_else(invalid);
    let choice = |allowed: &[&str]| -> Result<String, String> {
        v.as_str()
            .filter(|x| allowed.contains(x))
            .map(str::to_string)
            .ok_or_else(invalid)
    };
    let int = || v.as_i64().ok_or_else(invalid);

    match key {
        "startupPage" => s.startup_page = choice(&["start", "home"])?,
        "newTabPage" => s.new_tab_page = choice(&["start", "blank", "home"])?,
        "homeUrl" | "startUrl" => {
            let raw = v.as_str().ok_or_else(invalid)?.trim();
            let url = if raw.contains("://") { raw.to_string() } else { format!("https://{raw}") };
            let ok = (url.starts_with("https://") || url.starts_with("http://"))
                && !domain_of(&url).is_empty();
            if !ok {
                return Err("主页必须是 http/https 网址".to_string());
            }
            s.start_url = url;
        }
        "searchEngine" => {
            s.search_engine = choice(&["google", "brave", "bing", "duckduckgo", "startpage", "baidu"])?
        }
        "userAgentProfile" => s.user_agent_profile = choice(&["default", "macos-edge"])?,
        "macPlatformVersion" => {
            let val = v.as_str().filter(|x| !x.is_empty() && x.len() <= 16).ok_or_else(invalid)?;
            s.mac_platform_version = migrate_mac_platform_version(val);
        }
        "hardwareAcceleration" => s.hardware_acceleration = boolean()?,
        "videoEnhancement" => s.video_enhancement = boolean()?,
        "enableAdBlock" => {
            s.enable_ad_block = boolean()?;
            fx.push(SideEffect::SyncAdblock);
        }
        "saveHistory" => s.save_history = boolean()?,
        "preloadLinks" => s.preload_links = boolean()?,
        "networkMode" => {
            let mode = choice(&["direct", "warp", "line"])?;
            s.warp_enabled = mode != "direct";
            s.use_line = mode == "line";
            fx.push(SideEffect::RestartWarp);
        }
        "warpEnabled" => {
            s.warp_enabled = boolean()?;
            fx.push(SideEffect::RestartWarp);
        }
        "warpFailClosed" => {
            s.warp_fail_closed = boolean()?;
            fx.push(SideEffect::RestartWarp);
        }
        "useLine" => {
            s.use_line = boolean()?;
            fx.push(SideEffect::RestartWarp);
        }
        "systemAudioPassthrough" => s.system_audio_passthrough = boolean()?,
        "enableSurroundSound" => s.enable_surround_sound = boolean()?,
        "surroundSoundMode" => s.surround_sound_mode = choice(&["light", "standard", "cinema"])?,
        "audioDeviceMode" => s.audio_device_mode = choice(&["auto", "headphones", "speakers"])?,
        "enableDeEsser" => s.enable_de_esser = boolean()?,
        "enableNightMode" => s.enable_night_mode = boolean()?,
        "enableVocalBoost" => s.enable_vocal_boost = boolean()?,
        "audioVolumeBoost" => s.audio_volume_boost = v.as_f64().ok_or_else(invalid)?.clamp(1.0, 2.5),
        "enableMonoDownmix" => s.enable_mono_downmix = boolean()?,
        "startShowFavorites" => s.start_show_favorites = boolean()?,
        "startShowReading" => s.start_show_reading = boolean()?,
        "startBackground" => s.start_background = choice(&["aurora", "ocean", "sunset", "plain"])?,
        "readerTheme" => s.reader_theme = choice(&["light", "sepia", "gray", "dark"])?,
        "readerFont" => s.reader_font = choice(&["serif", "sans"])?,
        "readerFontSize" => s.reader_font_size = int()?.clamp(12, 40) as i32,
        _ => return Err("unknown setting".to_string()),
    }
    Ok(())
}

/// Handles one JSON RPC request from an internal `ulb.internal` page (`{id, cmd, args}`).
pub fn dispatch_rpc(ctx: &mut BridgeContext<'_>, raw_json: &str) -> Option<RpcOutcome> {
    let msg: Value = serde_json::from_str(raw_json).ok()?;
    let id = msg.get("id")?.clone();
    let cmd = msg.get("cmd").and_then(|v| v.as_str())?;
    let args = msg.get("args").cloned().unwrap_or_else(|| json!({}));

    let mut fx = Vec::new();
    let result = match cmd {
        "getStart" => {
            let favs: Vec<Value> = ctx
                .library
                .bookmarks_in(FAVORITES_FOLDER)
                .into_iter()
                .map(|b| json!({ "id": b.id, "title": b.title, "url": b.url }))
                .collect();
            let reading: Vec<Value> = ctx
                .library
                .reading_list()
                .iter()
                .take(8)
                .map(|r| json!({ "id": r.id, "title": r.title, "url": r.url, "read": r.read, "added": r.added }))
                .collect();
            json!({
                "favorites": favs,
                "reading": reading,
                "blocked": ctx.total_blocked_ads,
                "private": ctx.private_mode,
                "show": {
                    "favorites": ctx.config.settings.start_show_favorites,
                    "reading": ctx.config.settings.start_show_reading,
                    "memorial": false,
                },
                "background": ctx.config.settings.start_background,
                "warp": {
                    "enabled": ctx.config.settings.warp_enabled,
                    "up": ctx.warp.up,
                    "endpoint": ctx.warp.endpoint,
                    "reason": ctx.warp.reason,
                    "error": ctx.warp.error,
                    "mode": ctx.warp.mode,
                    "probing": ctx.warp.probing,
                    "useLine": ctx.config.settings.use_line,
                    "lineId": ctx.lines.selected(),
                    "lineName": ctx.lines.find(ctx.lines.selected()).map(|l| l.name.clone()).unwrap_or_default(),
                }
            })
        }
        "getHistory" => {
            let q = str_arg(&args, "query");
            let items: Vec<Value> = ctx
                .library
                .query_history(&q, 500)
                .into_iter()
                .map(|h| json!({ "url": h.url, "title": h.title, "last": h.last, "visits": h.visits }))
                .collect();
            json!({ "items": items })
        }
        "deleteHistory" => {
            ctx.library.remove_history(&str_arg(&args, "url"));
            fx.push(SideEffect::SaveLibrary);
            json!({ "ok": true })
        }
        "clearHistory" => {
            let minutes = args.get("minutes").and_then(|v| v.as_i64()).unwrap_or(0);
            let since = if minutes > 0 {
                now_epoch_ms().saturating_sub(minutes * 60_000)
            } else {
                0
            };
            ctx.library.clear_history(since);
            fx.push(SideEffect::SaveLibrary);
            json!({ "ok": true })
        }
        "getBookmarks" => {
            let folders: Vec<Value> = ctx
                .library
                .folders()
                .iter()
                .map(|f| Value::String(f.clone()))
                .collect();
            let items: Vec<Value> = ctx
                .library
                .bookmarks()
                .iter()
                .map(|b| json!({ "id": b.id, "title": b.title, "url": b.url, "folder": b.folder, "added": b.added }))
                .collect();
            let reading: Vec<Value> = ctx
                .library
                .reading_list()
                .iter()
                .map(|r| json!({ "id": r.id, "title": r.title, "url": r.url, "added": r.added, "read": r.read }))
                .collect();
            json!({ "folders": folders, "items": items, "reading": reading })
        }
        "addBookmark" => {
            let folder = str_arg(&args, "folder");
            let folder = if folder.is_empty() { BOOKMARKS_FOLDER } else { &folder };
            let id_added = ctx.library.add_bookmark(
                &str_arg(&args, "title"),
                &str_arg(&args, "url"),
                folder,
                now_epoch_ms(),
            );
            fx.push(SideEffect::SaveLibrary);
            json!({ "id": id_added })
        }
        "updateBookmark" => {
            ctx.library.update_bookmark(
                &str_arg(&args, "id"),
                &str_arg(&args, "title"),
                &str_arg(&args, "url"),
                &str_arg(&args, "folder"),
            );
            fx.push(SideEffect::SaveLibrary);
            json!({ "ok": true })
        }
        "removeBookmark" => {
            ctx.library.remove_bookmark(&str_arg(&args, "id"));
            fx.push(SideEffect::SaveLibrary);
            json!({ "ok": true })
        }
        "moveBookmark" => {
            ctx.library
                .move_bookmark(&str_arg(&args, "id"), &str_arg(&args, "beforeId"));
            fx.push(SideEffect::SaveLibrary);
            json!({ "ok": true })
        }
        "addFolder" => {
            let ok = ctx.library.add_folder(&str_arg(&args, "name"));
            if ok {
                fx.push(SideEffect::SaveLibrary);
            }
            json!({ "ok": ok })
        }
        "renameFolder" => {
            let ok = ctx
                .library
                .rename_folder(&str_arg(&args, "from"), &str_arg(&args, "to"));
            if ok {
                fx.push(SideEffect::SaveLibrary);
            }
            json!({ "ok": ok })
        }
        "removeFolder" => {
            ctx.library.remove_folder(&str_arg(&args, "name"));
            fx.push(SideEffect::SaveLibrary);
            json!({ "ok": true })
        }
        "removeReading" => {
            ctx.library.remove_reading(&str_arg(&args, "id"));
            fx.push(SideEffect::SaveLibrary);
            json!({ "ok": true })
        }
        "markRead" => {
            ctx.library
                .set_read(&str_arg(&args, "id"), bool_arg(&args, "read", true));
            fx.push(SideEffect::SaveLibrary);
            json!({ "ok": true })
        }
        "warpRescan" => {
            fx.push(SideEffect::RescanWarp);
            json!({ "ok": true })
        }
        "getScripts" => {
            ctx.scripts.load();
            scripts_json(ctx.scripts)
        }
        "importScriptFile" => return Some(deferred_response(&id, Deferred::PickScriptFile, fx)),
        "installScript" => {
            ctx.scripts.load();
            if let Err(e) = ctx.scripts.install(
                &str_arg(&args, "code"),
                &str_arg(&args, "name"),
                &str_arg(&args, "sites"),
            ) {
                return Some(err_response(&id, &e));
            }
            if ctx.scripts.save().is_err() {
                return Some(err_response(&id, "无法保存脚本"));
            }
            fx.push(SideEffect::ScriptsChanged);
            json!(true)
        }
        "setScriptEnabled" | "removeScript" => {
            ctx.scripts.load();
            let sid = str_arg(&args, "id");
            let ok = if cmd == "removeScript" {
                ctx.scripts.remove(&sid)
            } else {
                ctx.scripts.set_enabled(&sid, bool_arg(&args, "enabled", true))
            };
            if ok {
                if ctx.scripts.save().is_err() {
                    return Some(err_response(&id, "无法保存脚本"));
                }
                fx.push(SideEffect::ScriptsChanged);
            }
            json!(ok)
        }
        "getExtensions" => json!({ "list": extensions_json(ctx.extensions), "private": ctx.private_mode }),
        "installExtensionFolder" | "installExtensionFile" => {
            let folder = cmd == "installExtensionFolder";
            return Some(deferred_response(&id, Deferred::PickExtension { folder }, fx));
        }
        "getRecommendedExtensions" => {
            let list: Vec<Value> = recommended_extensions()
                .iter()
                .map(|r| {
                    json!({
                        "key": r.key,
                        "name": r.name,
                        "summary": r.summary,
                        "note": r.note,
                        "homepage": r.homepage,
                        "proxy": r.proxy,
                    })
                })
                .collect();
            Value::Array(list)
        }
        "downloadRecommendedExtension" => {
            let key = str_arg(&args, "key");
            if find_recommended_extension(&key).is_none() {
                return Some(err_response(&id, "未知的推荐扩展"));
            }
            if ctx.private_mode {
                return Some(err_response(&id, "无痕窗口不运行扩展，请在普通窗口安装"));
            }
            if ctx.config.settings.warp_enabled && ctx.warp.port == 0 {
                return Some(err_response(&id, "线路还没连上，连上后再安装"));
            }
            return Some(deferred_response(&id, Deferred::DownloadRecommended { key }, fx));
        }
        "installRecommendedExtension" => {
            let key = str_arg(&args, "key");
            let Some(rec) = find_recommended_extension(&key) else {
                return Some(err_response(&id, "未知的推荐扩展"));
            };
            let staged = recommended_staging_file(ctx.extensions, rec.key);
            if !staged.exists() {
                return Some(err_response(&id, "请先下载"));
            }
            let installed = ctx.extensions.install_package(&staged, rec.key);
            let _ = std::fs::remove_file(&staged);
            match installed {
                Ok(name) => {
                    fx.push(SideEffect::ReloadExtensionsRuntime);
                    json!({ "installed": name })
                }
                Err(e) => return Some(err_response(&id, &e)),
            }
        }
        "setExtensionEnabled" => {
            let ok = ctx
                .extensions
                .set_enabled(&str_arg(&args, "dir"), bool_arg(&args, "enabled", true));
            if ok {
                fx.push(SideEffect::ReloadExtensionsRuntime);
            }
            json!(ok)
        }
        "removeExtension" => {
            let ok = ctx.extensions.remove(&str_arg(&args, "dir"));
            if ok {
                fx.push(SideEffect::ReloadExtensionsRuntime);
            }
            json!(ok)
        }
        "openExtensionPage" => {
            if ctx.private_mode {
                return Some(err_response(&id, "无痕窗口不运行扩展，请在普通窗口打开"));
            }
            let dir = str_arg(&args, "dir");
            let options = str_arg(&args, "page") == "options" || bool_arg(&args, "options", false);
            if ctx.extensions.page_url(&dir, options).is_none() {
                return Some(err_response(&id, "扩展还没有加载，或没有这个页面"));
            }
            fx.push(SideEffect::OpenExtensionPage { dir, options });
            json!(true)
        }
        "getLines" => lines_snapshot(ctx),
        "addLines" => {
            let links = split_lines(&str_arg(&args, "text"));
            if links.is_empty() {
                return Some(err_response(&id, "没有找到链接"));
            }
            if links.len() > 64 {
                return Some(err_response(&id, "一次最多导入 64 条，订阅请用“添加订阅”"));
            }
            return Some(deferred_response(&id, Deferred::AddLines { links }, fx));
        }
        "removeLine" | "renameLine" | "selectLine" | "removeSub" => {
            let target = str_arg(&args, "id");
            let before = ctx.lines.selected().to_string();
            let ok = match cmd {
                "removeLine" => ctx.lines.remove(&target),
                "renameLine" => ctx.lines.rename(&target, &str_arg(&args, "name")),
                "selectLine" => ctx.lines.select(&target),
                _ => ctx.lines.remove_sub(&target),
            };
            if ok {
                fx.push(SideEffect::SaveLines);
                let s = &mut ctx.config.settings;
                if cmd == "selectLine" {
                    // Choosing a line also switches the network to "我的线路".
                    s.warp_enabled = true;
                    s.use_line = true;
                    fx.push(SideEffect::SaveConfig);
                    fx.push(SideEffect::RestartWarp);
                } else if before != ctx.lines.selected() && s.warp_enabled && s.use_line {
                    fx.push(SideEffect::RestartWarp);
                }
            }
            json!(ok)
        }
        "probeLines" => {
            let mut lines = Vec::new();
            if let Some(ids) = args.get("ids").and_then(Value::as_array) {
                for lid in ids.iter().filter_map(Value::as_str) {
                    if let Some(l) = ctx.lines.find(lid) {
                        if lines.len() < 64 {
                            lines.push(l.clone());
                        }
                    }
                }
            }
            if lines.is_empty() {
                json!({})
            } else {
                return Some(deferred_response(&id, Deferred::ProbeLines { lines }, fx));
            }
        }
        "addSub" | "updateSub" => {
            let mut url = str_arg(&args, "url").trim().to_string();
            let name = str_arg(&args, "name");
            let sub_id = if cmd == "updateSub" { str_arg(&args, "id") } else { String::new() };
            if cmd == "updateSub" {
                match ctx.lines.subs().iter().find(|s| s.id == sub_id) {
                    Some(sub) => url = sub.url.clone(),
                    None => return Some(err_response(&id, "订阅不存在")),
                }
            } else if !(url.starts_with("https://") || url.starts_with("http://")) {
                return Some(err_response(&id, "订阅地址要以 https:// 开头"));
            }
            return Some(deferred_response(&id, Deferred::FetchSub { sub_id, url, name }, fx));
        }
        "getSettings" => settings_snapshot(ctx),
        "setSetting" => {
            let key = str_arg(&args, "key");
            let val = args.get("value").cloned().unwrap_or(Value::Null);
            if let Err(e) = apply_setting(&mut ctx.config.settings, &key, &val, &mut fx) {
                return Some(err_response(&id, &e));
            }
            fx.push(SideEffect::SaveConfig);
            json!(true)
        }
        "clearSiteSettings" => {
            ctx.library.clear_sites();
            fx.push(SideEffect::SaveLibrary);
            fx.push(SideEffect::SyncAdblock);
            json!({ "ok": true })
        }
        "getTabs" => {
            let list: Vec<Value> = ctx
                .tabs
                .iter()
                .map(|t| {
                    let is_start = is_internal_url(&t.url)
                        && page_name(&t.url).as_deref() == Some("start.html");
                    let url = if t.reader_source.is_empty() {
                        &t.url
                    } else {
                        &t.reader_source
                    };
                    let dom = if is_start { String::new() } else { domain_of(url) };
                    json!({
                        "id": t.id,
                        "title": if t.title.is_empty() { "新标签页" } else { &t.title },
                        "url": if is_start { "" } else { url },
                        "domain": dom,
                        "active": t.id == ctx.active_tab_id,
                        "loading": t.loading,
                        "audio": t.audio,
                        "muted": t.muted,
                    })
                })
                .collect();
            json!({ "tabs": list, "private": ctx.private_mode })
        }
        "activateTab" => {
            fx.push(SideEffect::ActivateTab(args.get("id").and_then(|v| v.as_u64()).unwrap_or(0)));
            json!({ "ok": true })
        }
        "closeTab" => {
            fx.push(SideEffect::CloseTab(args.get("id").and_then(|v| v.as_u64()).unwrap_or(0)));
            json!({ "ok": true })
        }
        "newTab" => {
            fx.push(SideEffect::NewTab(true));
            json!({ "ok": true })
        }
        "closeOverview" => {
            fx.push(SideEffect::CloseOverview);
            json!({ "ok": true })
        }
        "getSidebar" => {
            let groups: Vec<Value> = ctx
                .library
                .groups()
                .iter()
                .map(|g| json!({ "id": g.id, "name": g.name, "count": g.tabs.len() }))
                .collect();
            let favorites: Vec<Value> = ctx
                .library
                .bookmarks_in(FAVORITES_FOLDER)
                .into_iter()
                .map(|b| json!({ "id": b.id, "title": b.title, "url": b.url }))
                .collect();
            let bookmarks: Vec<Value> = ctx
                .library
                .bookmarks_in(BOOKMARKS_FOLDER)
                .into_iter()
                .map(|b| json!({ "id": b.id, "title": b.title, "url": b.url }))
                .collect();
            let reading: Vec<Value> = ctx
                .library
                .reading_list()
                .iter()
                .map(|r| json!({ "id": r.id, "title": r.title, "url": r.url, "read": r.read }))
                .collect();
            json!({
                "groups": groups,
                "favorites": favorites,
                "bookmarks": bookmarks,
                "reading": reading,
            })
        }
        "saveGroup" => {
            let tabs_saved: Vec<SavedTab> = ctx
                .tabs
                .iter()
                .filter(|t| !is_internal_url(&t.url) && !t.url.is_empty())
                .map(|t| SavedTab {
                    title: t.title.clone(),
                    url: t.url.clone(),
                })
                .collect();
            if tabs_saved.is_empty() {
                return Some(err_response(&id, "当前没有可保存的网页标签页"));
            }
            let name = str_arg(&args, "name");
            let gid = ctx.library.save_group(&name, &tabs_saved, now_epoch_ms());
            fx.push(SideEffect::SaveLibrary);
            json!({ "id": gid })
        }
        "openGroup" => {
            let gid = str_arg(&args, "id");
            let Some(group) = ctx.library.find_group(&gid) else {
                return Some(err_response(&id, "找不到标签页组"));
            };
            for (idx, t) in group.tabs.iter().enumerate() {
                fx.push(SideEffect::OpenUrl {
                    url: t.url.clone(),
                    new_tab: true,
                    activate: idx == 0,
                });
            }
            json!({ "ok": true })
        }
        "deleteGroup" => {
            ctx.library.remove_group(&str_arg(&args, "id"));
            fx.push(SideEffect::SaveLibrary);
            json!({ "ok": true })
        }
        "open" => {
            let url = str_arg(&args, "url");
            if !url.is_empty() {
                fx.push(SideEffect::OpenUrl {
                    url,
                    new_tab: bool_arg(&args, "newTab", false),
                    activate: true,
                });
            }
            json!({ "ok": true })
        }
        "newPrivateWindow" => {
            fx.push(SideEffect::NewPrivateWindow);
            json!({ "ok": true })
        }
        "getArticle" => {
            let article = ctx.reader.cloned().unwrap_or_default();
            json!({
                "title": article.title,
                "byline": article.byline,
                "siteName": article.site_name,
                "url": article.url,
                "domain": domain_of(&article.url),
                "html": article.html,
                "theme": ctx.config.settings.reader_theme,
                "font": ctx.config.settings.reader_font,
                "fontSize": ctx.config.settings.reader_font_size,
            })
        }
        "setReaderPrefs" => {
            if let Some(theme) = args.get("theme").and_then(|v| v.as_str()) {
                let _ = apply_setting(&mut ctx.config.settings, "readerTheme", &json!(theme), &mut fx);
            }
            if let Some(font) = args.get("font").and_then(|v| v.as_str()) {
                let _ = apply_setting(&mut ctx.config.settings, "readerFont", &json!(font), &mut fx);
            }
            if let Some(size) = args.get("fontSize").and_then(|v| v.as_i64()) {
                let _ = apply_setting(&mut ctx.config.settings, "readerFontSize", &json!(size), &mut fx);
            }
            fx.push(SideEffect::SaveConfig);
            json!({ "ok": true })
        }
        "exitReader" => {
            fx.push(SideEffect::ExitReader);
            json!({ "ok": true })
        }
        _ => return Some(err_response(&id, &format!("未知命令: {cmd}"))),
    };

    let _ = internal_url("start.html");
    Some(ok_response(&id, result, fx))
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::PathBuf;

    fn temp_root(tag: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("ulb-bridge-{tag}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    #[test]
    fn settings_bookmarks_lines_and_tabs_rpc_roundtrip() {
        let dir = temp_root("rpc");
        let mut config = ConfigStore::new(dir.join("config.json"));
        let mut library = Library::new(dir.join("library.json"));
        let mut lines = LineStore::new();
        let mut extensions = ExtensionsStore::new(&dir);
        let mut scripts = UserScriptStore::new(dir.join("scripts"), "2.10.1");
        let warp = WarpStatus::default();
        let tabs = vec![TabView {
            id: 42,
            title: "Example".to_string(),
            url: "https://example.com/news".to_string(),
            loading: false,
            audio: true,
            muted: false,
            active: true,
            reader_source: String::new(),
        }];

        let mut ctx = BridgeContext {
            config: &mut config,
            library: &mut library,
            lines: &mut lines,
            extensions: &mut extensions,
            scripts: &mut scripts,
            warp: &warp,
            tabs: &tabs,
            reader: None,
            private_mode: false,
            active_tab_id: 42,
            total_blocked_ads: 128,
        };

        let out = dispatch_rpc(
            &mut ctx,
            r#"{"id":1,"cmd":"setSetting","args":{"key":"warpFailClosed","value":true}}"#,
        )
        .unwrap();
        assert!(out.side_effects.contains(&SideEffect::RestartWarp));
        assert!(out.side_effects.contains(&SideEffect::SaveConfig));
        assert!(ctx.config.settings.warp_fail_closed);

        let bm = dispatch_rpc(
            &mut ctx,
            r#"{"id":2,"cmd":"addBookmark","args":{"title":"Arch","url":"https://archlinux.org"}}"#,
        )
        .unwrap();
        let v: Value = serde_json::from_str(&bm.response_json).unwrap();
        assert!(!v["result"]["id"].as_str().unwrap().is_empty());

        let tabs_res = dispatch_rpc(&mut ctx, r#"{"id":3,"cmd":"getTabs","args":{}}"#).unwrap();
        let tv: Value = serde_json::from_str(&tabs_res.response_json).unwrap();
        assert_eq!(tv["result"]["tabs"][0]["domain"], "example.com");

        let start = dispatch_rpc(&mut ctx, r#"{"id":4,"cmd":"getStart","args":{}}"#).unwrap();
        let sv: Value = serde_json::from_str(&start.response_json).unwrap();
        assert_eq!(sv["result"]["blocked"], 128);

        let _ = std::fs::remove_dir_all(&dir);
    }

    fn call(ctx: &mut BridgeContext<'_>, req: Value) -> (Value, RpcOutcome) {
        let out = dispatch_rpc(ctx, &req.to_string()).unwrap();
        let v = if out.response_json.is_empty() {
            Value::Null
        } else {
            serde_json::from_str(&out.response_json).unwrap()
        };
        (v, out)
    }

    /// The settings page (ui/settings.js) reads these exact shapes; a mismatch leaves it blank.
    #[test]
    fn settings_page_contract() {
        let dir = temp_root("settings-page");
        let mut config = ConfigStore::new(dir.join("config.json"));
        let mut library = Library::new(dir.join("library.json"));
        let mut lines = LineStore::new();
        lines.add(&["vless://11111111-1111-1111-1111-111111111111@example.com:443#JP"], "");
        let mut extensions = ExtensionsStore::new(&dir);
        let mut scripts = UserScriptStore::new(dir.join("scripts"), "9.8.7");
        let warp = WarpStatus { up: true, endpoint: "162.159.192.1:2408".to_string(), ..Default::default() };
        let mut ctx = BridgeContext {
            config: &mut config,
            library: &mut library,
            lines: &mut lines,
            extensions: &mut extensions,
            scripts: &mut scripts,
            warp: &warp,
            tabs: &[],
            reader: None,
            private_mode: false,
            active_tab_id: 0,
            total_blocked_ads: 0,
        };

        let (v, _) = call(&mut ctx, json!({"id": 1, "cmd": "getSettings"}));
        let s = &v["result"];
        assert_eq!(s["platform"], "linux");
        assert_eq!(s["version"], "9.8.7");
        assert_eq!(s["networkMode"], "warp");
        assert_eq!(s["warpStatus"], "已连接，入口 162.159.192.1:2408");
        assert_eq!(s["homeUrl"], ctx.config.settings.start_url.as_str());
        assert!(s["siteCount"].is_u64());
        for key in ["supportsTabSuspend", "supportsUiOpacity", "supportsVideoEnhancement", "supportsPreload"] {
            assert_eq!(s[key], false, "{key}");
        }

        let (v, _) = call(&mut ctx, json!({"id": 2, "cmd": "getLines"}));
        assert_eq!(v["result"]["autoMax"], LineStore::AUTO_MAX);
        assert!(v["result"]["lines"].is_array());
        let (v, _) = call(&mut ctx, json!({"id": 3, "cmd": "getExtensions"}));
        assert!(v["result"]["list"].is_array());
        assert_eq!(v["result"]["private"], false);
        let (v, _) = call(&mut ctx, json!({"id": 4, "cmd": "getRecommendedExtensions"}));
        assert!(!v["result"].as_array().unwrap().is_empty());
        let (v, _) = call(&mut ctx, json!({"id": 5, "cmd": "getScripts"}));
        assert!(v["result"].as_array().unwrap().is_empty());

        // Values the page offers are accepted; others come back as errors the page shows.
        for (key, value) in [
            ("startupPage", json!("start")),
            ("newTabPage", json!("blank")),
            ("searchEngine", json!("startpage")),
            ("startBackground", json!("ocean")),
            ("readerTheme", json!("dark")),
            ("readerFontSize", json!(24)),
            ("homeUrl", json!("example.org")),
        ] {
            let (v, out) = call(&mut ctx, json!({"id": 6, "cmd": "setSetting", "args": {"key": key, "value": value}}));
            assert_eq!(v["result"], true, "{key}");
            assert!(out.side_effects.contains(&SideEffect::SaveConfig));
        }
        assert_eq!(ctx.config.settings.start_url, "https://example.org");
        assert_eq!(ctx.config.settings.reader_theme, "dark");
        let (v, _) = call(&mut ctx, json!({"id": 7, "cmd": "setSetting", "args": {"key": "searchEngine", "value": "yahoo"}}));
        assert!(v["error"].is_string());
        let (v, _) = call(&mut ctx, json!({"id": 8, "cmd": "setSetting", "args": {"key": "homeUrl", "value": "ftp://x"}}));
        assert_eq!(v["error"], "主页必须是 http/https 网址");

        let (v, out) = call(&mut ctx, json!({"id": 9, "cmd": "setSetting", "args": {"key": "networkMode", "value": "direct"}}));
        assert_eq!(v["result"], true);
        assert!(!ctx.config.settings.warp_enabled);
        assert!(out.side_effects.contains(&SideEffect::RestartWarp));

        // Choosing a line switches the network to "我的线路".
        let lid = ctx.lines.lines()[0].id.clone();
        let (v, _) = call(&mut ctx, json!({"id": 10, "cmd": "selectLine", "args": {"id": lid}}));
        assert_eq!(v["result"], true);
        assert!(ctx.config.settings.warp_enabled && ctx.config.settings.use_line);

        // Slow work is answered later, by the window.
        let (_, out) = call(&mut ctx, json!({"id": 11, "cmd": "probeLines", "args": {"ids": [lid]}}));
        assert!(matches!(out.deferred, Some((_, Deferred::ProbeLines { ref lines })) if lines.len() == 1));
        let (_, out) = call(&mut ctx, json!({"id": 12, "cmd": "addLines", "args": {"text": "a://b\n\n c://d "}}));
        assert_eq!(out.deferred.unwrap().1, Deferred::AddLines { links: vec!["a://b".into(), "c://d".into()] });
        let (_, out) = call(&mut ctx, json!({"id": 13, "cmd": "addSub", "args": {"url": "https://example.com/s", "name": "x"}}));
        assert!(matches!(out.deferred, Some((_, Deferred::FetchSub { .. }))));
        let (v, _) = call(&mut ctx, json!({"id": 14, "cmd": "addSub", "args": {"url": "ftp://x"}}));
        assert!(v["error"].is_string());
        let (_, out) = call(&mut ctx, json!({"id": 15, "cmd": "installExtensionFile"}));
        assert_eq!(out.deferred.unwrap().1, Deferred::PickExtension { folder: false });

        // Scripts are saved and the injection list refreshed.
        let (v, out) = call(&mut ctx, json!({"id": 16, "cmd": "installScript", "args": {"code": "console.log(1)", "name": "s", "sites": "*://*/*"}}));
        assert_eq!(v["result"], true);
        assert!(out.side_effects.contains(&SideEffect::ScriptsChanged));
        let mut reloaded = UserScriptStore::new(dir.join("scripts"), "9.8.7");
        reloaded.load();
        assert_eq!(reloaded.scripts().len(), 1);
        let (v, _) = call(&mut ctx, json!({"id": 17, "cmd": "getScripts"}));
        assert_eq!(v["result"][0]["sites"][0], "*://*/*");

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn warp_status_text_explains_why_it_is_down() {
        let mut s = AppSettings::default();
        let mut w = WarpStatus::default();
        assert_eq!(warp_status_text(&s, &w), "正在连接…");
        w.reason = "noipv6".to_string();
        s.use_line = true;
        assert_eq!(warp_status_text(&s, &w), "未连接（已阻止联网）：本机没有 IPv6 网络，这条线路需要 IPv6");
        s.warp_enabled = false;
        assert_eq!(warp_status_text(&s, &w), "已关闭");
    }
}

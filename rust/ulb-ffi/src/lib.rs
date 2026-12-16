use std::ffi::{c_char, CString};
use std::panic::catch_unwind;
use std::path::Path;
use std::slice;
use std::str;

// ---- Ad and tracker rules (moved here from `rust/adblock`) -----------------

unsafe fn read_utf8<'a>(ptr: *const c_char, len: usize) -> &'a str {
    if ptr.is_null() {
        return "";
    }
    str::from_utf8(slice::from_raw_parts(ptr as *const u8, len)).unwrap_or("")
}
unsafe fn copy_out(s: &str, out: *mut c_char, cap: usize) -> usize {
    let bytes = s.as_bytes();
    if !out.is_null() && cap > 0 {
        let n = bytes.len().min(cap);
        std::ptr::copy_nonoverlapping(bytes.as_ptr(), out as *mut u8, n);
    }
    bytes.len()
}
#[no_mangle]
pub extern "C" fn ulb_domain_count() -> usize {
    ulb_adblock::domains().len()
}
/// # Safety
/// `out` must be null or valid for writes of `cap` bytes.
#[no_mangle]
pub unsafe extern "C" fn ulb_domain_at(i: usize, out: *mut c_char, cap: usize) -> usize {
    ulb_adblock::domains()
        .get(i)
        .map_or(0, |s| copy_out(s, out, cap))
}
#[no_mangle]
pub extern "C" fn ulb_pattern_count() -> usize {
    ulb_adblock::request_filter_patterns().len()
}
/// # Safety
/// `out` must be null or valid for writes of `cap` bytes.
#[no_mangle]
pub unsafe extern "C" fn ulb_pattern_at(i: usize, out: *mut c_char, cap: usize) -> usize {
    ulb_adblock::request_filter_patterns()
        .get(i)
        .map_or(0, |s| copy_out(s, out, cap))
}
/// # Safety
/// `uri` must be null or valid for reads of `len` bytes; `out` must be null or valid for writes of `cap` bytes.
#[no_mangle]
pub unsafe extern "C" fn ulb_extract_host(
    uri: *const c_char,
    len: usize,
    out: *mut c_char,
    cap: usize,
) -> usize {
    copy_out(&ulb_adblock::extract_host(read_utf8(uri, len)), out, cap)
}
/// # Safety
/// `host` must be null or valid for reads of `len` bytes; `out` must be null or valid for writes of `cap` bytes.
#[no_mangle]
pub unsafe extern "C" fn ulb_base_domain(
    host: *const c_char,
    len: usize,
    out: *mut c_char,
    cap: usize,
) -> usize {
    copy_out(&ulb_adblock::base_domain(read_utf8(host, len)), out, cap)
}
/// # Safety
/// `host` must be null or valid for reads of `len` bytes; `out` must be null or valid for writes of `cap` bytes.
#[no_mangle]
pub unsafe extern "C" fn ulb_match_host(
    host: *const c_char,
    len: usize,
    out: *mut c_char,
    cap: usize,
) -> usize {
    ulb_adblock::match_host(read_utf8(host, len)).map_or(0, |s| copy_out(s, out, cap))
}
/// # Safety
/// `uri` and `top` must be null or valid for reads of `uri_len` and `top_len` bytes respectively.
#[no_mangle]
pub unsafe extern "C" fn ulb_evaluate(
    uri: *const c_char,
    uri_len: usize,
    top: *const c_char,
    top_len: usize,
    kind: i32,
) -> i32 {
    ulb_adblock::evaluate(read_utf8(uri, uri_len), read_utf8(top, top_len), kind)
}

// ---- Chrome extension packages (ulb-core::extension_pkg) -------------------
//
// Strings returned from this library are allocated by Rust and must be released
// with `ulb_string_free`.

fn into_c_string(s: String) -> *mut c_char {
    CString::new(s.replace('\0', "")).map_or(std::ptr::null_mut(), CString::into_raw)
}

/// # Safety
/// `p` must be null or a pointer previously returned by this library.
#[no_mangle]
pub unsafe extern "C" fn ulb_string_free(p: *mut c_char) {
    if !p.is_null() {
        drop(CString::from_raw(p));
    }
}

/// Reads `<dir>/manifest.json` and returns the manifest as a JSON object
/// (`name`, `version`, `description`, `manifestVersion`, `popup`, `options`,
/// `proxy`, `error`). Returns null only on an internal failure.
///
/// # Safety
/// `dir` must be null or valid for reads of `len` bytes.
#[no_mangle]
pub unsafe extern "C" fn ulb_ext_read_manifest(dir: *const c_char, len: usize) -> *mut c_char {
    let dir = read_utf8(dir, len).to_owned();
    catch_unwind(|| {
        let m = ulb_core::extension_pkg::read_extension_manifest(Path::new(&dir));
        into_c_string(
            serde_json::json!({
                "name": m.name,
                "version": m.version,
                "description": m.description,
                "manifestVersion": m.manifest_version,
                "popup": m.popup,
                "options": m.options,
                "proxy": m.proxy,
                "error": m.error,
            })
            .to_string(),
        )
    })
    .unwrap_or(std::ptr::null_mut())
}

/// Offset of the ZIP inside a CRX2/CRX3 file (0 for a plain ZIP), or -1.
///
/// # Safety
/// `data` must be null or valid for reads of `len` bytes.
#[no_mangle]
pub unsafe extern "C" fn ulb_ext_crx_zip_offset(data: *const u8, len: usize) -> i64 {
    if data.is_null() {
        return -1;
    }
    let bytes = slice::from_raw_parts(data, len);
    catch_unwind(|| ulb_core::extension_pkg::crx_zip_offset(bytes).map_or(-1, |o| o as i64))
        .unwrap_or(-1)
}

/// Normalizes an extension page path for a `chrome-extension://` URL ("" if unsafe).
///
/// # Safety
/// `page` must be null or valid for reads of `len` bytes.
#[no_mangle]
pub unsafe extern "C" fn ulb_ext_page_path(page: *const c_char, len: usize) -> *mut c_char {
    let page = read_utf8(page, len).to_owned();
    catch_unwind(|| into_c_string(ulb_core::extension_pkg::extension_page_path(&page)))
        .unwrap_or(std::ptr::null_mut())
}

// ---- User scripts ------------------------------------------------------------

/// Like `read_utf8`, but bytes that are not UTF-8 (a script saved as GBK, say) become
/// U+FFFD instead of making the whole text vanish.
unsafe fn read_lossy<'a>(ptr: *const c_char, len: usize) -> std::borrow::Cow<'a, str> {
    if ptr.is_null() {
        return std::borrow::Cow::Borrowed("");
    }
    String::from_utf8_lossy(slice::from_raw_parts(ptr as *const u8, len))
}

/// `@match` pattern as an ECMAScript regex source ("" if the pattern is invalid).
///
/// # Safety
/// `pattern` must be null or valid for reads of `len` bytes.
#[no_mangle]
pub unsafe extern "C" fn ulb_us_match_to_regex(pattern: *const c_char, len: usize) -> *mut c_char {
    let p = read_lossy(pattern, len).into_owned();
    catch_unwind(|| into_c_string(ulb_core::user_scripts::match_to_regex(&p)))
        .unwrap_or(std::ptr::null_mut())
}

/// `@include` glob (or `/regex/`) as an ECMAScript regex source ("" if empty).
///
/// # Safety
/// `pattern` must be null or valid for reads of `len` bytes.
#[no_mangle]
pub unsafe extern "C" fn ulb_us_include_to_regex(
    pattern: *const c_char,
    len: usize,
) -> *mut c_char {
    let p = read_lossy(pattern, len).into_owned();
    catch_unwind(|| into_c_string(ulb_core::user_scripts::include_to_regex(&p)))
        .unwrap_or(std::ptr::null_mut())
}

/// Reads the `==UserScript==` block of `source`. Returns null when there is none
/// (or on an internal failure). Otherwise a JSON object: `name`, `ns`, `version`,
/// `description`, `matches`, `includes`, `excludes`, `runAt`, `noframes`, `ignored`
/// and `error` ("" when the script is usable).
///
/// # Safety
/// `source` must be null or valid for reads of `len` bytes.
#[no_mangle]
pub unsafe extern "C" fn ulb_us_parse_meta(source: *const c_char, len: usize) -> *mut c_char {
    let src = read_lossy(source, len).into_owned();
    catch_unwind(|| {
        let Some((m, error)) = ulb_core::user_scripts::parse_meta_lenient(&src) else {
            return std::ptr::null_mut();
        };
        into_c_string(
            serde_json::json!({
                "name": m.name,
                "ns": m.ns,
                "version": m.version,
                "description": m.description,
                "matches": m.matches,
                "includes": m.includes,
                "excludes": m.excludes,
                "runAt": m.run_at,
                "noframes": m.noframes,
                "ignored": m.ignored,
                "error": error.unwrap_or_default(),
            })
            .to_string(),
        )
    })
    .unwrap_or(std::ptr::null_mut())
}

// ---- "我的线路" store --------------------------------------------------------

/// Display helpers for a share link.
///
/// # Safety
/// `link` must be null or valid for reads of `len` bytes.
#[no_mangle]
pub unsafe extern "C" fn ulb_ls_name_of(link: *const c_char, len: usize) -> *mut c_char {
    let l = read_lossy(link, len).into_owned();
    catch_unwind(|| into_c_string(ulb_core::line_store::LineStore::name_of(&l)))
        .unwrap_or(std::ptr::null_mut())
}

/// # Safety
/// `link` must be null or valid for reads of `len` bytes.
#[no_mangle]
pub unsafe extern "C" fn ulb_ls_protocol_of(link: *const c_char, len: usize) -> *mut c_char {
    let l = read_lossy(link, len).into_owned();
    catch_unwind(|| into_c_string(ulb_core::line_store::LineStore::protocol_of(&l)))
        .unwrap_or(std::ptr::null_mut())
}

/// # Safety
/// `link` must be null or valid for reads of `len` bytes.
#[no_mangle]
pub unsafe extern "C" fn ulb_ls_server_of(link: *const c_char, len: usize) -> *mut c_char {
    let l = read_lossy(link, len).into_owned();
    catch_unwind(|| into_c_string(ulb_core::line_store::LineStore::server_of(&l)))
        .unwrap_or(std::ptr::null_mut())
}

fn str_of<'a>(v: &'a serde_json::Value, key: &str) -> &'a str {
    v.get(key).and_then(|x| x.as_str()).unwrap_or("")
}

fn strings_of(v: &serde_json::Value, key: &str) -> Vec<String> {
    v.get(key)
        .and_then(|x| x.as_array())
        .map(|a| {
            a.iter()
                .filter_map(|x| x.as_str().map(str::to_string))
                .collect()
        })
        .unwrap_or_default()
}

/// Applies one operation to a saved store and returns `{"state": <saved store>,
/// "result": <value>}`, so the caller needs no handle and the store stays freely
/// copyable. `state` is the text `save` produced ("" for an empty store); `op` is a
/// JSON object with an `"op"` of `load`, `add`, `remove`, `rename`, `select`,
/// `add_sub`, `remove_sub`, `replace_sub` or `selected_links` and its arguments.
/// Returns null on a malformed request or an internal failure.
///
/// # Safety
/// Both pointers must be null or valid for reads of their lengths.
#[no_mangle]
pub unsafe extern "C" fn ulb_ls_op(
    state: *const c_char,
    state_len: usize,
    op: *const c_char,
    op_len: usize,
) -> *mut c_char {
    let state = read_utf8(state, state_len).to_string();
    let op = read_utf8(op, op_len).to_string();
    catch_unwind(|| {
        use ulb_core::line_store::LineStore;
        let Ok(op) = serde_json::from_str::<serde_json::Value>(&op) else {
            return std::ptr::null_mut();
        };
        let mut store = LineStore::new();
        let name = str_of(&op, "op");
        if name != "load" && !state.is_empty() {
            store.load(&state);
        }
        let result = match name {
            "load" => serde_json::json!(store.load(str_of(&op, "text"))),
            "add" => {
                let links = strings_of(&op, "links");
                let refs: Vec<&str> = links.iter().map(String::as_str).collect();
                serde_json::json!(store.add(&refs, str_of(&op, "sub")))
            }
            "remove" => serde_json::json!(store.remove(str_of(&op, "id"))),
            "rename" => serde_json::json!(store.rename(str_of(&op, "id"), str_of(&op, "name"))),
            "select" => serde_json::json!(store.select(str_of(&op, "id"))),
            "add_sub" => serde_json::json!(store.add_sub(str_of(&op, "name"), str_of(&op, "url"))),
            "remove_sub" => serde_json::json!(store.remove_sub(str_of(&op, "id"))),
            "replace_sub" => {
                let links = strings_of(&op, "links");
                let refs: Vec<&str> = links.iter().map(String::as_str).collect();
                let now = op.get("now").and_then(|n| n.as_i64()).unwrap_or(0);
                serde_json::json!(store.replace_sub(str_of(&op, "id"), &refs, now))
            }
            "selected_links" => serde_json::json!(store.selected_links()),
            _ => return std::ptr::null_mut(),
        };
        into_c_string(serde_json::json!({"state": store.save(), "result": result}).to_string())
    })
    .unwrap_or(std::ptr::null_mut())
}

// ---- Bookmarks ---------------------------------------------------------------

/// Reads the links of a Netscape bookmark file. Returns a JSON array of
/// `{"folder", "title", "url"}` objects, or null on an internal failure.
///
/// # Safety
/// `html` must be null or valid for reads of `len` bytes.
#[no_mangle]
pub unsafe extern "C" fn ulb_lib_parse_netscape(html: *const c_char, len: usize) -> *mut c_char {
    let text = read_lossy(html, len).into_owned();
    catch_unwind(|| {
        let items: Vec<serde_json::Value> = ulb_core::library::parse_netscape_html(&text)
            .into_iter()
            .map(|p| serde_json::json!({"folder": p.folder, "title": p.title, "url": p.url}))
            .collect();
        into_c_string(serde_json::Value::Array(items).to_string())
    })
    .unwrap_or(std::ptr::null_mut())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::ffi::CStr;

    fn take(p: *mut c_char) -> String {
        assert!(!p.is_null());
        let s = unsafe { CStr::from_ptr(p) }.to_string_lossy().into_owned();
        unsafe { ulb_string_free(p) };
        s
    }

    #[test]
    fn page_path_and_crx_offset_cross_the_c_boundary() {
        let page = "/a\\b.html";
        assert_eq!(
            take(unsafe { ulb_ext_page_path(page.as_ptr().cast(), page.len()) }),
            "a/b.html"
        );
        let bad = "a/../../b.html";
        assert_eq!(
            take(unsafe { ulb_ext_page_path(bad.as_ptr().cast(), bad.len()) }),
            ""
        );
        let zip = b"PK\x03\x04rest";
        assert_eq!(
            unsafe { ulb_ext_crx_zip_offset(zip.as_ptr(), zip.len()) },
            0
        );
        let junk = b"<html>";
        assert_eq!(
            unsafe { ulb_ext_crx_zip_offset(junk.as_ptr(), junk.len()) },
            -1
        );
        assert_eq!(unsafe { ulb_ext_crx_zip_offset(std::ptr::null(), 0) }, -1);
    }

    #[test]
    fn manifest_is_returned_as_json() {
        let dir = std::env::temp_dir().join("ulb-ffi-ext-test");
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(
            dir.join("manifest.json"),
            r#"{"manifest_version":3,"name":"N","version":"1","permissions":["proxy"]}"#,
        )
        .unwrap();
        let d = dir.to_string_lossy().into_owned();
        let json: serde_json::Value = serde_json::from_str(&take(unsafe {
            ulb_ext_read_manifest(d.as_ptr().cast(), d.len())
        }))
        .unwrap();
        assert_eq!(json["name"], "N");
        assert_eq!(json["manifestVersion"], 3);
        assert_eq!(json["proxy"], true);
        assert_eq!(json["error"], "");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn user_script_parsing_crosses_the_c_boundary() {
        let re = "https://*.example.com/a?b/*";
        assert_eq!(
            take(unsafe { ulb_us_match_to_regex(re.as_ptr().cast(), re.len()) }),
            "^https://([^/]*\\.)?example\\.com(:\\d+)?\\/a\\?b\\/.*$"
        );
        assert_eq!(
            take(unsafe { ulb_us_match_to_regex(b"ftp://x/*".as_ptr().cast(), 9) }),
            ""
        );
        let inc = "*";
        assert_eq!(
            take(unsafe { ulb_us_include_to_regex(inc.as_ptr().cast(), 1) }),
            "^(https?|file)://"
        );
        let none = "alert(1)";
        assert!(unsafe { ulb_us_parse_meta(none.as_ptr().cast(), none.len()) }.is_null());
        let src = "// ==UserScript==\n// @name 你好\n// @match https://a.com/*\n// @match nonsense\n// @require x\n// ==/UserScript==\n";
        let v: serde_json::Value = serde_json::from_str(&take(unsafe {
            ulb_us_parse_meta(src.as_ptr().cast(), src.len())
        }))
        .unwrap();
        assert_eq!(v["name"], "你好");
        assert_eq!(v["matches"].as_array().unwrap().len(), 2);
        assert_eq!(v["error"], "无法识别的 @match：nonsense");
        assert_eq!(v["ignored"][0], "@require");
        // A script saved in a legacy encoding still has its header read.
        let mut gbk = b"// ==UserScript==\n// @name \xc4\xe3\n// @match https://a.com/*\n// ==/UserScript==\n".to_vec();
        gbk.push(b'\n');
        let v: serde_json::Value = serde_json::from_str(&take(unsafe {
            ulb_us_parse_meta(gbk.as_ptr().cast(), gbk.len())
        }))
        .unwrap();
        assert_eq!(v["error"], "");
    }

    #[test]
    fn line_store_operations_chain_through_saved_state() {
        let op = |state: &str, op: &str| -> serde_json::Value {
            let out = take(unsafe {
                ulb_ls_op(
                    state.as_ptr().cast(),
                    state.len(),
                    op.as_ptr().cast(),
                    op.len(),
                )
            });
            serde_json::from_str(&out).unwrap()
        };
        let r = op(
            "",
            r#"{"op":"add","links":["vless://u@a.com:1#a","vless://u@a.com:1#a","junk"],"sub":""}"#,
        );
        assert_eq!(r["result"], 1);
        let state = r["state"].as_str().unwrap().to_string();
        let r = op(&state, r#"{"op":"select","id":"l1"}"#);
        assert_eq!(r["result"], true);
        let state = r["state"].as_str().unwrap().to_string();
        let r = op(&state, r#"{"op":"selected_links"}"#);
        assert_eq!(r["result"][0], "vless://u@a.com:1#a");
        // A damaged saved store neither panics nor poisons the answer.
        let r = op(
            r#"{"lines":"no","next":"x"}"#,
            r#"{"op":"add","links":["trojan://p@b:2"],"sub":""}"#,
        );
        assert_eq!(r["result"], 1);
        assert!(
            unsafe { ulb_ls_op(b"{}".as_ptr().cast(), 2, b"nope".as_ptr().cast(), 4) }.is_null()
        );
    }

    #[test]
    fn bookmark_file_parsing_crosses_the_c_boundary() {
        let html = "<DL><DT><H3 PERSONAL_TOOLBAR_FOLDER=\"true\">x</H3><DL><DT><A HREF=\"https://a.com/?q=1&amp;r=2\">A &amp; B</A></DL><DT><A HREF=\"javascript:1\">no</A></DL>";
        let v: serde_json::Value = serde_json::from_str(&take(unsafe {
            ulb_lib_parse_netscape(html.as_ptr().cast(), html.len())
        }))
        .unwrap();
        assert_eq!(v.as_array().unwrap().len(), 1);
        assert_eq!(v[0]["url"], "https://a.com/?q=1&r=2");
        assert_eq!(v[0]["title"], "A & B");
        assert_eq!(v[0]["folder"], "个人收藏");
    }
}

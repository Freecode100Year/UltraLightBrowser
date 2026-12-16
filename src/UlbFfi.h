#pragma once

// C ABI of the Rust static library in rust/ulb-ffi (shared logic from ulb-core).
// Strings returned by the library must be released with ulb_string_free.

#include <stddef.h>
#include <stdint.h>

#ifdef __cplusplus
extern "C" {
#endif

void ulb_string_free(char* p);

// Chrome extension packages.
char* ulb_ext_read_manifest(const char* dir, size_t len);   // JSON object, or NULL
int64_t ulb_ext_crx_zip_offset(const uint8_t* data, size_t len);  // -1 if not a CRX/ZIP
char* ulb_ext_page_path(const char* page, size_t len);      // "" if unsafe, or NULL

// User scripts: header parsing and URL rules.
char* ulb_us_match_to_regex(const char* pattern, size_t len);    // "" if invalid
char* ulb_us_include_to_regex(const char* pattern, size_t len);  // "" if empty
char* ulb_us_parse_meta(const char* source, size_t len);         // JSON object, NULL if no ==UserScript== block

// "我的线路" store: display helpers, and one stateless operation on a saved store.
char* ulb_ls_name_of(const char* link, size_t len);
char* ulb_ls_protocol_of(const char* link, size_t len);
char* ulb_ls_server_of(const char* link, size_t len);
char* ulb_ls_op(const char* state, size_t state_len, const char* op, size_t op_len);  // JSON, NULL on error

// Bookmarks: the links of a Netscape bookmark file, as a JSON array of {folder,title,url}.
char* ulb_lib_parse_netscape(const char* html, size_t len);

#ifdef __cplusplus
}
#endif

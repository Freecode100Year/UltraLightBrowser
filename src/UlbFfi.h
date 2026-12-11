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

#ifdef __cplusplus
}
#endif

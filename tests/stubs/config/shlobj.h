#pragma once
#include <windows.h>
struct KnownFolderId { int id; };
constexpr KnownFolderId FOLDERID_LocalAppData{1};
// No known folders here: Config falls back to ./config.json, which the test controls.
inline HRESULT SHGetKnownFolderPath(const KnownFolderId&, unsigned long, void*, PWSTR* out) {
    *out = nullptr;
    return -1;
}

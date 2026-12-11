#include "ExtensionPackage.hpp"

#include "UlbFfi.h"

#include <nlohmann/json.hpp>

#include <memory>

namespace UltraLight {

using json = nlohmann::json;

namespace {

// The Rust side hands out strings it allocated; give them back when done.
struct RustFree {
    void operator()(char* p) const { ulb_string_free(p); }
};
using RustString = std::unique_ptr<char, RustFree>;

std::string Utf8(const std::filesystem::path& p) {
    const auto u = p.u8string();
    return std::string(u.begin(), u.end());
}

std::string Str(const json& o, const char* key) {
    const auto it = o.find(key);
    return it != o.end() && it->is_string() ? it->get<std::string>() : std::string();
}

} // namespace

ExtensionManifest ReadExtensionManifest(const std::filesystem::path& dir) {
    ExtensionManifest m;
    const std::string d = Utf8(dir);
    const RustString raw(ulb_ext_read_manifest(d.data(), d.size()));
    const json root = raw ? json::parse(raw.get(), nullptr, false) : json();
    if (!root.is_object()) {
        m.error = "无法读取扩展信息";
        return m;
    }
    m.name = Str(root, "name");
    m.version = Str(root, "version");
    m.description = Str(root, "description");
    m.manifestVersion = root.value("manifestVersion", 0);
    m.popup = Str(root, "popup");
    m.options = Str(root, "options");
    m.proxy = root.value("proxy", false);
    m.error = Str(root, "error");
    return m;
}

size_t CrxZipOffset(const std::string& bytes) {
    const int64_t at = ulb_ext_crx_zip_offset(reinterpret_cast<const uint8_t*>(bytes.data()), bytes.size());
    return at < 0 ? std::string::npos : static_cast<size_t>(at);
}

std::string ExtensionPagePath(const std::string& page) {
    const RustString out(ulb_ext_page_path(page.data(), page.size()));
    return out ? std::string(out.get()) : std::string();
}

} // namespace UltraLight

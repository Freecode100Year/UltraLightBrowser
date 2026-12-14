#include "LineStore.hpp"

#include "UlbFfi.h"

#include <nlohmann/json.hpp>

#include <memory>

namespace UltraLight {

using json = nlohmann::json;

namespace {

struct RustFree {
    void operator()(char* p) const { ulb_string_free(p); }
};
using RustString = std::unique_ptr<char, RustFree>;

std::string TakeString(char* p) {
    const RustString owned(p);
    return owned ? std::string(owned.get()) : std::string();
}

std::string Dump(const json& j) { return j.dump(-1, ' ', false, json::error_handler_t::replace); }

json Parse(const std::string& text) { return json::parse(text, nullptr, false); }

std::string Str(const json& o, const char* k) {
    const auto it = o.find(k);
    return it != o.end() && it->is_string() ? it->get<std::string>() : std::string();
}

} // namespace

std::string LineStore::NameOf(const std::string& link) {
    return TakeString(ulb_ls_name_of(link.data(), link.size()));
}

std::string LineStore::ProtocolOf(const std::string& link) {
    return TakeString(ulb_ls_protocol_of(link.data(), link.size()));
}

std::string LineStore::ServerOf(const std::string& link) {
    return TakeString(ulb_ls_server_of(link.data(), link.size()));
}

void LineStore::Adopt(const std::string& state) {
    m_state = state;
    m_lines.clear();
    m_subs.clear();
    m_selected = kPublic;
    const json root = json::parse(state, nullptr, false);
    if (!root.is_object()) return;
    if (const auto it = root.find("lines"); it != root.end() && it->is_array()) {
        for (const auto& l : *it) {
            if (l.is_object()) m_lines.push_back({Str(l, "id"), Str(l, "name"), Str(l, "link"), Str(l, "sub")});
        }
    }
    if (const auto it = root.find("subs"); it != root.end() && it->is_array()) {
        for (const auto& s : *it) {
            if (!s.is_object()) continue;
            SubEntry e{Str(s, "id"), Str(s, "name"), Str(s, "url")};
            e.updated = s.value("updated", std::int64_t{0});
            e.count = s.value("count", 0);
            m_subs.push_back(std::move(e));
        }
    }
    m_selected = Str(root, "selected");
    if (m_selected.empty()) m_selected = kPublic;
}

std::string LineStore::ApplyRaw(const std::string& opJson) {
    const RustString raw(ulb_ls_op(m_state.data(), m_state.size(), opJson.data(), opJson.size()));
    if (!raw) return "null";
    const json reply = json::parse(raw.get(), nullptr, false);
    if (!reply.is_object()) return "null";
    Adopt(Str(reply, "state"));
    const auto it = reply.find("result");
    return it == reply.end() ? "null" : it->dump();
}

bool LineStore::Load(const std::string& text) {
    const bool ok = Parse(ApplyRaw(Dump(json({{"op", "load"}, {"text", text}})))) == json(true);
    if (!ok) *this = LineStore();
    return ok;
}

std::string LineStore::Save() const {
    return m_state.empty() ? R"({"lines":[],"next":1,"selected":"public","subs":[]})" : m_state;
}

const LineEntry* LineStore::Find(const std::string& id) const {
    for (const auto& l : m_lines) if (l.id == id) return &l;
    return nullptr;
}

size_t LineStore::Add(const std::vector<std::string>& links, const std::string& sub) {
    const json r = Parse(ApplyRaw(Dump(json({{"op", "add"}, {"links", links}, {"sub", sub}}))));
    return r.is_number_unsigned() ? r.get<size_t>() : 0;
}

bool LineStore::Remove(const std::string& id) { return Parse(ApplyRaw(Dump(json({{"op", "remove"}, {"id", id}})))) == json(true); }

bool LineStore::Rename(const std::string& id, const std::string& name) {
    return Parse(ApplyRaw(Dump(json({{"op", "rename"}, {"id", id}, {"name", name}})))) == json(true);
}

bool LineStore::Select(const std::string& id) { return Parse(ApplyRaw(Dump(json({{"op", "select"}, {"id", id}})))) == json(true); }

std::string LineStore::AddSub(const std::string& name, const std::string& url) {
    const json r = Parse(ApplyRaw(Dump(json({{"op", "add_sub"}, {"name", name}, {"url", url}}))));
    return r.is_string() ? r.get<std::string>() : std::string();
}

bool LineStore::RemoveSub(const std::string& id) { return Parse(ApplyRaw(Dump(json({{"op", "remove_sub"}, {"id", id}})))) == json(true); }

bool LineStore::ReplaceSub(const std::string& id, const std::vector<std::string>& links, std::int64_t now) {
    return Parse(ApplyRaw(Dump(json({{"op", "replace_sub"}, {"id", id}, {"links", links}, {"now", now}})))) == json(true);
}

std::vector<std::string> LineStore::SelectedLinks() const {
    LineStore copy(*this);
    const json r = Parse(copy.ApplyRaw(Dump(json({{"op", "selected_links"}}))));
    std::vector<std::string> out;
    if (r.is_array()) {
        for (const auto& v : r) if (v.is_string()) out.push_back(v.get<std::string>());
    }
    return out;
}

} // namespace UltraLight

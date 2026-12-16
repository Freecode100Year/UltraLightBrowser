#pragma once
// Just enough of the Windows API to build src/Config.cpp and src/StringUtils.hpp on Linux.
#include <cstddef>
#include <cwchar>
#include <string>
using HRESULT = long;
using PWSTR = wchar_t*;
constexpr unsigned CP_UTF8 = 65001;
#define SUCCEEDED(hr) ((hr) >= 0)
#define FAILED(hr) ((hr) < 0)
inline void CoTaskMemFree(void*) {}

// UTF-8 <-> wchar_t. (wchar_t is 32-bit here, UTF-16 on Windows; BMP text is the same.)
inline int MultiByteToWideChar(unsigned, unsigned long, const char* s, int n, wchar_t* out, int cap) {
    std::wstring w;
    for (int i = 0; i < n;) {
        const unsigned char c = static_cast<unsigned char>(s[i]);
        int len = c < 0x80 ? 1 : c < 0xE0 ? 2 : c < 0xF0 ? 3 : 4;
        wchar_t cp = len == 1 ? c : c & (0xFF >> (len + 1));
        for (int k = 1; k < len && i + k < n; ++k) cp = (cp << 6) | (static_cast<unsigned char>(s[i + k]) & 0x3F);
        w += cp;
        i += len;
    }
    if (out) for (std::size_t i = 0; i < w.size() && static_cast<int>(i) < cap; ++i) out[i] = w[i];
    return static_cast<int>(w.size());
}
inline int WideCharToMultiByte(unsigned, unsigned long, const wchar_t* w, int n, char* out, int cap, const char*, int*) {
    std::string s;
    for (int i = 0; i < n; ++i) {
        const unsigned long cp = static_cast<unsigned long>(w[i]);
        if (cp < 0x80) s += static_cast<char>(cp);
        else if (cp < 0x800) { s += static_cast<char>(0xC0 | (cp >> 6)); s += static_cast<char>(0x80 | (cp & 0x3F)); }
        else if (cp < 0x10000) { s += static_cast<char>(0xE0 | (cp >> 12)); s += static_cast<char>(0x80 | ((cp >> 6) & 0x3F)); s += static_cast<char>(0x80 | (cp & 0x3F)); }
        else { s += static_cast<char>(0xF0 | (cp >> 18)); s += static_cast<char>(0x80 | ((cp >> 12) & 0x3F)); s += static_cast<char>(0x80 | ((cp >> 6) & 0x3F)); s += static_cast<char>(0x80 | (cp & 0x3F)); }
    }
    if (out) for (std::size_t i = 0; i < s.size() && static_cast<int>(i) < cap; ++i) out[i] = s[i];
    return static_cast<int>(s.size());
}

// MSVC's swprintf_s(buffer, format, ...) with the buffer size deduced from the array.
template <std::size_t N, class... A>
int swprintf_s(wchar_t (&buf)[N], const wchar_t* fmt, A... args) { return std::swprintf(buf, N, fmt, args...); }

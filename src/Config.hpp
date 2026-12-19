#pragma once

#include <string>
#include <vector>
#include <unordered_map>
#include <filesystem>
#include <mutex>

namespace UltraLight {

inline constexpr char kDefaultMacPlatformVersion[] = "27.2.0";
inline std::string MigrateMacPlatformVersion(const std::string& version) {
    return version == "26.2.0" ? kDefaultMacPlatformVersion : version;
}

// Default home and new-tab page. The address bar shows it as the empty start page.
inline constexpr const wchar_t* kDefaultHomeUrl = L"https://search.brave.com/?utm_source=freedom8964.com";
inline bool IsDefaultHomeUrl(const std::wstring& url) { return url == kDefaultHomeUrl; }

struct AppSettings {
    std::wstring startUrl = kDefaultHomeUrl;
    std::string userAgentProfile = "default"; // default / macos-edge / chrome-windows
    std::string macPlatformVersion = kDefaultMacPlatformVersion; // Sec-CH-UA-Platform-Version in macOS mode
    bool hardwareAcceleration = true;
    bool videoEnhancement = true;               // GPU video super resolution and RTX Video HDR
    bool enableAdBlock = true;
    bool systemAudioPassthrough = true;       // Keep original output for Windows spatial audio.
    bool enableSurroundSound = true;
    std::string surroundSoundMode = "standard"; // "light", "standard", "cinema"
    std::string audioDeviceMode = "auto";       // "auto", "headphones", "speakers"
    bool enableDeEsser = false;
    bool enableNightMode = false;
    bool enableVocalBoost = false;
    double audioVolumeBoost = 1.0;              // 1.0, 1.5, 2.0, 3.0
    bool enableMonoDownmix = false;

    // Browser (v2.0)
    std::string startupPage = "home";           // home / start (favorites page)
    std::string newTabPage = "home";            // home / start (favorites page) / blank
    std::string searchEngine = "google";        // google / brave / bing / duckduckgo / startpage / baidu
    bool saveHistory = true;
    int uiOpacity = 100;                        // Window opacity in percent (15-100); 100 = opaque.
    int tabSuspendMinutes = 10;                 // 0 = never
    bool startShowFavorites = true;
    bool startShowReading = true;
    std::string startBackground = "aurora";     // aurora / ocean / sunset / plain
    std::string readerTheme = "sepia";          // light / sepia / gray / dark
    std::string readerFont = "serif";           // serif / sans
    int readerFontSize = 19;
    bool sidebarVisible = false;
    bool preloadLinks = true;                   // prefetch same-site links on hover
    bool warpEnabled = true;                    // browse through the built-in Cloudflare WARP
    bool warpFailClosed = false;                // no direct connections while WARP is down
    bool useLine = false;                       // use the imported private line instead of WARP
};

class Config {
public:
    static Config& Instance();

    void Load();
    void Save();

    std::filesystem::path GetAppDataPath() const;
    std::filesystem::path GetUserDataDirectory() const;

    AppSettings& GetSettings() { return m_settings; }
    const AppSettings& GetSettings() const { return m_settings; }

    std::string GetBlockRulesForHost(const std::string& host);
    std::unordered_map<std::string, std::vector<std::string>> GetAllBlockRules() const;
    void AddBlockRule(const std::string& host, const std::string& selector);
    void ClearBlockRulesForHost(const std::string& host);

private:
    Config();
    ~Config() = default;

    Config(const Config&) = delete;
    Config& operator=(const Config&) = delete;

    std::filesystem::path m_configFilePath;
    AppSettings m_settings;
    std::unordered_map<std::string, std::vector<std::string>> m_hostBlockRules;
    mutable std::mutex m_mutex;
};

} // namespace UltraLight

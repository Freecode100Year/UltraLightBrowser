// A damaged or hand-edited config.json must never cost the user their other settings
// or their element-blocking rules.
//   g++ -std=c++20 -Wall -Wextra -Werror -Itests/stubs/config -Isrc tests/config_test.cpp src/Config.cpp -o /tmp/config-tests
#include "Config.hpp"

#include <sys/wait.h>
#include <unistd.h>

#include <cstdio>
#include <cstdlib>
#include <filesystem>
#include <fstream>
#include <iostream>

using namespace UltraLight;

#define CHECK(cond) do { if (!(cond)) { std::fprintf(stderr, "FAILED: %s (line %d)\n", #cond, __LINE__); std::exit(1); } } while (0)

// Each case runs in its own process because Config is a singleton.
template <class F>
static void Case(const char* name, const char* configJson, F check) {
    const auto pid = fork();
    if (pid == 0) {
        std::ofstream("config.json") << configJson;
        check(Config::Instance());
        std::exit(0);
    }
    int status = 0;
    waitpid(pid, &status, 0);
    if (!WIFEXITED(status) || WEXITSTATUS(status) != 0) {
        std::fprintf(stderr, "case failed: %s\n", name);
        std::exit(1);
    }
}

int main() {
    const auto dir = std::filesystem::temp_directory_path() / "ulb-config-test";
    std::filesystem::remove_all(dir);
    std::filesystem::create_directories(dir);
    std::filesystem::current_path(dir);

    Case("valid values are applied", R"({"settings":{"hardwareAcceleration":false,"enableAdBlock":false,"searchEngine":"bing"},"blockRules":{"a.com":["#x"]}})",
         [](Config& c) {
             CHECK(!c.GetSettings().hardwareAcceleration);
             CHECK(!c.GetSettings().enableAdBlock);
             CHECK(c.GetSettings().searchEngine == "bing");
             CHECK(c.GetAllBlockRules().at("a.com").size() == 1);
         });

    Case("a wrongly typed value does not stop the rest", R"({"settings":{"enableAdBlock":"yes","hardwareAcceleration":5,"enableSurroundSound":null,"enableVocalBoost":"x","enableMonoDownmix":[1],"searchEngine":"bing","saveHistory":false},"blockRules":{"a.com":["#x"]}})",
         [](Config& c) {
             CHECK(c.GetSettings().enableAdBlock);            // kept its default
             CHECK(c.GetSettings().hardwareAcceleration);
             CHECK(c.GetSettings().enableSurroundSound);
             CHECK(!c.GetSettings().enableVocalBoost);
             CHECK(!c.GetSettings().enableMonoDownmix);
             CHECK(c.GetSettings().searchEngine == "bing");   // after the bad ones, still applied
             CHECK(!c.GetSettings().saveHistory);
             CHECK(c.GetAllBlockRules().at("a.com").size() == 1);  // the user's rules survive
         });

    Case("bad selector entries are skipped, good ones kept", R"({"blockRules":{"a.com":["#x",5,null,"#y"],"b.com":"nope","c.com":[]}})",
         [](Config& c) {
             const auto rules = c.GetAllBlockRules();
             CHECK(rules.at("a.com").size() == 2);
             CHECK(rules.at("a.com")[0] == "#x" && rules.at("a.com")[1] == "#y");
             CHECK(rules.count("b.com") == 0);
         });

    Case("window opacity is accepted only within 5-100", R"({"settings":{"uiOpacity":35}})",
         [](Config& c) { CHECK(c.GetSettings().uiOpacity == 35); });
    Case("out-of-range or mistyped opacity keeps the opaque default", R"({"settings":{"uiOpacity":2,"searchEngine":"bing"}})",
         [](Config& c) { CHECK(c.GetSettings().uiOpacity == 100); CHECK(c.GetSettings().searchEngine == "bing"); });
    Case("string opacity keeps the opaque default", R"({"settings":{"uiOpacity":"50"}})",
         [](Config& c) { CHECK(c.GetSettings().uiOpacity == 100); });
    Case("not an object at all", "[1,2,3]", [](Config& c) { CHECK(c.GetSettings().enableAdBlock); });
    std::puts("Config tests passed");
    return 0;
}

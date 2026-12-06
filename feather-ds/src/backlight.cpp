// SPDX-License-Identifier: GPL-3.0-or-later
#include "backlight.h"

#include <dirent.h>

#include <cstdio>
#include <string>

namespace feather::backlight {

void set_all(bool on) {
  DIR* d = opendir("/sys/class/backlight");
  if (!d) return;
  while (const dirent* e = readdir(d)) {
    if (e->d_name[0] == '.') continue;
    const std::string path = std::string("/sys/class/backlight/") + e->d_name + "/bl_power";
    if (FILE* f = std::fopen(path.c_str(), "w")) {
      std::fputs(on ? "0" : "4", f);  // FB_BLANK_UNBLANK / FB_BLANK_POWERDOWN
      std::fclose(f);
    }
  }
  closedir(d);
}

namespace {
std::vector<std::string> names() {
  std::vector<std::string> out;
  if (DIR* d = opendir("/sys/class/backlight")) {
    while (const dirent* e = readdir(d))
      if (e->d_name[0] != '.') out.emplace_back(e->d_name);
    closedir(d);
  }
  return out;
}
std::string path(const std::string& name, const char* file) { return "/sys/class/backlight/" + name + "/" + file; }
}  // namespace

Hold::Hold() {
  for (const std::string& n : names()) {
    FILE* f = std::fopen(path(n, "brightness").c_str(), "r");
    if (!f) continue;
    char buf[32] = {};
    const bool ok = std::fgets(buf, sizeof buf, f) != nullptr;
    std::fclose(f);
    if (!ok) continue;
    std::string v(buf);
    while (!v.empty() && (v.back() == '\n' || v.back() == ' ')) v.pop_back();
    levels_.push_back({n, v});
    if (FILE* w = std::fopen(path(n, "brightness").c_str(), "w")) {
      std::fputs("0", w);
      std::fclose(w);
    }
  }
}

void Hold::release() {
  for (const Level& l : levels_)
    if (FILE* w = std::fopen(path(l.name, "brightness").c_str(), "w")) {
      std::fputs(l.value.c_str(), w);
      std::fclose(w);
    }
  levels_.clear();
}

}  // namespace feather::backlight

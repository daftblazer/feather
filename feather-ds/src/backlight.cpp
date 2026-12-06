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

}  // namespace feather::backlight

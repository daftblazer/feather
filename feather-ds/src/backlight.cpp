// SPDX-License-Identifier: GPL-3.0-or-later
#include "backlight.h"

#include <cstdio>
#include <cstdlib>
#include <string>

namespace feather::backlight {

void light() {
  const char* env = std::getenv("FEATHER_BACKLIGHTS");
  if (!env) return;
  const std::string all(env);
  size_t at = 0;
  while (at < all.size()) {
    size_t end = all.find(',', at);
    if (end == std::string::npos) end = all.size();
    const std::string entry = all.substr(at, end - at);
    at = end + 1;
    const size_t eq = entry.find('=');
    if (eq == std::string::npos || eq == 0 || entry.find('/') != std::string::npos) continue;
    const std::string path = "/sys/class/backlight/" + entry.substr(0, eq) + "/brightness";
    if (FILE* f = std::fopen(path.c_str(), "w")) {
      std::fputs(entry.c_str() + eq + 1, f);
      std::fclose(f);
    }
  }
}

}  // namespace feather::backlight

// SPDX-License-Identifier: GPL-3.0-or-later
#include "save.h"

#include <cerrno>
#include <cstdio>
#include <cstring>

namespace feather {

std::string sav_path_for(const std::string& rom_path) {
  const size_t n = rom_path.size();
  if (n >= 4 && rom_path[n - 4] == '.' && (rom_path[n - 3] | 0x20) == 'n' && (rom_path[n - 2] | 0x20) == 'd' && (rom_path[n - 1] | 0x20) == 's')
    return rom_path.substr(0, n - 4) + ".sav";
  return rom_path + ".sav";
}

bool SaveTimer::on_frame(bool dirty, uint32_t writes) {
  ++frame_;
  if (!dirty) { seen_ = writes; return false; }
  if (writes != seen_) {
    seen_ = writes;
    quiet_since_ = frame_;
    return false;
  }
  return frame_ - quiet_since_ >= kQuietFrames;
}

void SaveTimer::written(bool ok) {
  if (!ok) quiet_since_ = frame_;
}

SaveRead read_save(const std::string& path, std::string& bytes, std::string& err) {
  bytes.clear();
  std::FILE* f = std::fopen(path.c_str(), "rb");
  if (!f) {
    if (errno == ENOENT) return SaveRead::Missing;
    err = "cannot read " + path + ": " + std::strerror(errno);
    return SaveRead::Error;
  }
  char buf[65536];
  size_t n;
  while ((n = std::fread(buf, 1, sizeof buf, f)) > 0) bytes.append(buf, n);
  const bool bad = std::ferror(f) != 0;
  std::fclose(f);
  if (bad) { err = "cannot read " + path; return SaveRead::Error; }
  return SaveRead::Ok;
}

}  // namespace feather

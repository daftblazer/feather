// SPDX-License-Identifier: GPL-3.0-or-later
#include "start_blank.h"

namespace feather {

bool start_blank(const uint32_t* px, uint32_t pitch_px, uint32_t w, uint32_t h) {
  if (!px || w == 0 || h == 0) return false;
  const uint32_t c = px[0] & 0xFFFFFF;
  if (((c >> 16) & 0xFF) < 0xC0 || ((c >> 8) & 0xFF) < 0xC0 || (c & 0xFF) < 0xC0) return false;
  for (uint32_t y = 0; y < h; ++y) {
    const uint32_t* row = px + static_cast<uint64_t>(y) * pitch_px;
    for (uint32_t x = 0; x < w; ++x)
      if ((row[x] & 0xFFFFFF) != c) return false;
  }
  return true;
}

}  // namespace feather

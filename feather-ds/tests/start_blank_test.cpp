// SPDX-License-Identifier: GPL-3.0-or-later
#include "start_blank.h"

#include <vector>

#include "check.h"

using feather::start_blank;

int main() {
  const uint32_t w = 640, h = 480, pitch = 704;  // pitch wider than the picture: padding ignored
  std::vector<uint32_t> px(pitch * h, 0xFFFFFFFF);
  for (uint32_t y = 0; y < h; ++y)
    for (uint32_t x = w; x < pitch; ++x) px[y * pitch + x] = 0x00123456;
  CHECK(start_blank(px.data(), pitch, w, h));             // white
  std::fill(px.begin(), px.end(), 0xFFF8F8F8);
  CHECK(start_blank(px.data(), pitch, w, h));             // the panel's lifted white, alpha ignored
  px[h / 2 * pitch + w - 1] = 0xFF000000;
  CHECK(!start_blank(px.data(), pitch, w, h));            // one pixel of picture
  std::fill(px.begin(), px.end(), 0xFF000000);
  CHECK(!start_blank(px.data(), pitch, w, h));            // black: not white, lights the screen
  std::fill(px.begin(), px.end(), 0xFF2040F0);
  CHECK(!start_blank(px.data(), pitch, w, h));            // a plain coloured screen is a picture
  CHECK(!start_blank(nullptr, pitch, w, h));
  return check::finish("start_blank");
}

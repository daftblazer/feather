// SPDX-License-Identifier: GPL-3.0-or-later
#include "panel_pick.h"

namespace feather {

int crtc_rank(uint32_t possible_crtcs, size_t crtc_count) {
  int best = -1;
  for (size_t i = 0; i < crtc_count && i < 32; ++i)
    if (possible_crtcs >> i & 1u) best = static_cast<int>(i);
  return best;
}

namespace {
int lowest_free(uint32_t mask, size_t crtc_count, int taken) {
  for (size_t i = 0; i < crtc_count && i < 32; ++i)
    if ((mask >> i & 1u) && static_cast<int>(i) != taken) return static_cast<int>(i);
  return -1;
}
int bits(uint32_t mask, size_t crtc_count) {
  int n = 0;
  for (size_t i = 0; i < crtc_count && i < 32; ++i) n += static_cast<int>(mask >> i & 1u);
  return n;
}
}  // namespace

std::optional<PanelPick> pick_panels(const std::vector<uint32_t>& possible, size_t crtc_count) {
  if (possible.size() < 2) return std::nullopt;
  PanelPick p;
  int best = -2;
  for (size_t i = 0; i < possible.size(); ++i) {
    const int r = crtc_rank(possible[i], crtc_count);
    if (r > best) { best = r; p.top = i; }
  }
  best = -2;
  bool have = false;
  for (size_t i = 0; i < possible.size(); ++i) {
    if (i == p.top) continue;
    const int r = crtc_rank(possible[i], crtc_count);
    if (r > best) { best = r; p.bottom = i; have = true; }
  }
  if (!have) return std::nullopt;
  const uint32_t tm = possible[p.top], bm = possible[p.bottom];
  const bool top_first = bits(tm, crtc_count) <= bits(bm, crtc_count);
  int t, b;
  if (top_first) {
    t = lowest_free(tm, crtc_count, -1);
    b = lowest_free(bm, crtc_count, t);
  } else {
    b = lowest_free(bm, crtc_count, -1);
    t = lowest_free(tm, crtc_count, b);
  }
  if (t < 0 || b < 0) return std::nullopt;
  p.top_crtc = static_cast<size_t>(t);
  p.bottom_crtc = static_cast<size_t>(b);
  return p;
}

}  // namespace feather

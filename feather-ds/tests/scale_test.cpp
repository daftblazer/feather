// SPDX-License-Identifier: GPL-3.0-or-later
// The 2.5x panel scaler against a plain per-pixel reference of DSperate's `seam = blend_linear`:
// every panel pixel is one DS pixel, except the one straddling a boundary between two DS pixels
// (every odd boundary at 2.5x), which is the two blended half and half in linear light, rows
// first and then columns (the corner pixel is a blend of four).
#include "check.h"
#include "core/nds.h"
#include "panel_scale.h"

#include <cmath>
#include <memory>
#include <vector>

using namespace feather;

namespace {

// sRGB <-> linear as the core does it: 8-bit sRGB to 12-bit linear and back.
struct Gamma {
  uint16_t to_lin[256];
  uint8_t from_lin[4096];
  Gamma() {
    for (int i = 0; i < 256; ++i) {
      const double c = i / 255.0;
      const double l = c <= 0.04045 ? c / 12.92 : std::pow((c + 0.055) / 1.055, 2.4);
      to_lin[i] = static_cast<uint16_t>(std::lround(l * 4095.0));
    }
    for (int i = 0; i < 4096; ++i) {
      const double l = i / 4095.0;
      const double c = l <= 0.0031308 ? l * 12.92 : 1.055 * std::pow(l, 1.0 / 2.4) - 0.055;
      from_lin[i] = static_cast<uint8_t>(std::lround(c * 255.0));
    }
  }
};
const Gamma g;

uint32_t half_blend(uint32_t a, uint32_t b) {
  uint32_t r = 0xFF000000u;
  for (int sh = 0; sh < 24; sh += 8) {
    const uint32_t la = g.to_lin[(a >> sh) & 255], lb = g.to_lin[(b >> sh) & 255];
    r |= static_cast<uint32_t>(g.from_lin[(la * 128 + lb * 128 + 128) >> 8]) << sh;
  }
  return r;
}

// For panel index d on an axis of n panel pixels over m DS pixels: the DS pixel under it, and
// whether it straddles that one and the next (m DS pixels over n panel pixels, boundary k at k*n/m).
struct Axis { uint32_t src; bool straddle; };
Axis axis(uint32_t d, uint32_t n, uint32_t m) {
  for (uint32_t k = 1; k < m; ++k) {
    if ((k * n) % m == 0) continue;
    if (k * n / m == d) return {k - 1, true};
  }
  return {d * m / n, false};
}

}  // namespace

int main() {
  const uint32_t W = kPanelW, H = kPanelH;
  std::vector<uint32_t> src(ds::SCREEN_W * ds::SCREEN_H);
  uint32_t seed = 12345;
  for (uint32_t& p : src) {  // all channels, so the linear-light blend is exercised
    seed = seed * 1664525u + 1013904223u;
    p = 0xFF000000u | (seed >> 8 & 0xFFFFFF);
  }

  auto nds = std::make_unique<ds::NDS>();
  PanelScale scale;
  CHECK(scale.xrun().size() == 257 && scale.xrun()[0] == 0 && scale.xrun()[256] == W);
  CHECK(scale.xrun()[1] == 3 && scale.xrun()[2] == 5 && scale.xrun()[3] == 8);  // ceil(2.5 x)
  CHECK(scale.seam_w()[0] == 128 && scale.seam_w()[1] == 0 && scale.seam_w()[2] == 128);

  std::vector<uint32_t> out(static_cast<size_t>(W) * H, 0);
  nds->gpu.set_scale_target(0, scale.target(out.data(), W));
  CHECK(!nds->gpu.scaling());  // only one screen has a target; scale_image still uses it
  nds->gpu.scale_image(0, src.data());

  size_t bad = 0;
  for (uint32_t y = 0; y < H; ++y) {
    const Axis ay = axis(y, H, ds::SCREEN_H);
    for (uint32_t x = 0; x < W; ++x) {
      const Axis ax = axis(x, W, ds::SCREEN_W);
      auto at = [&](uint32_t sx, uint32_t sy) { return src[sy * ds::SCREEN_W + sx]; };
      uint32_t row_a, row_b;  // the pixel's left/right DS pixels after the vertical blend
      const uint32_t sx1 = ax.straddle ? ax.src + 1 : ax.src;
      row_a = ay.straddle ? half_blend(at(ax.src, ay.src), at(ax.src, ay.src + 1)) : at(ax.src, ay.src);
      row_b = ay.straddle ? half_blend(at(sx1, ay.src), at(sx1, ay.src + 1)) : at(sx1, ay.src);
      const uint32_t want = ax.straddle ? half_blend(row_a, row_b) : row_a;
      if (out[static_cast<size_t>(y) * W + x] != want) {
        if (bad++ < 5) std::fprintf(stderr, "pixel %u,%u: got %08x want %08x\n", x, y, out[static_cast<size_t>(y) * W + x], want);
      }
    }
  }
  CHECK(bad == 0);
  return check::finish("scale");
}

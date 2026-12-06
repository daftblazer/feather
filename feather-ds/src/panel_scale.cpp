// SPDX-License-Identifier: GPL-3.0-or-later
#include "panel_scale.h"

namespace feather {

PanelScale::PanelScale(uint32_t w, uint32_t h) : w_(w), h_(h), xrun_(ds::SCREEN_W + 1), seam_w_(ds::SCREEN_W, 0) {
  // Inverse of dst_x -> src_x = dst_x * 256 / w: pixel s covers [ceil(s*w/256), ceil((s+1)*w/256)).
  for (uint32_t x = 0; x <= ds::SCREEN_W; ++x) xrun_[x] = static_cast<uint16_t>((x * w + ds::SCREEN_W - 1) / ds::SCREEN_W);
  // The boundary between pixels s and s+1 lies at b = (s+1)*w/256; when that is fractional, the
  // panel pixel it falls in (the last of run s) covers pixel s up to the boundary and pixel s+1
  // for the rest. The weight stored is pixel s+1's share, 1 - frac(b), in 1/256.
  for (uint32_t s = 0; s + 1 < ds::SCREEN_W; ++s) {
    const uint32_t frac = ((s + 1) * w) % ds::SCREEN_W;
    if (frac && xrun_[s + 1] > xrun_[s]) seam_w_[s] = static_cast<uint8_t>(256 - (frac * 256) / ds::SCREEN_W);
  }
}

ds::gpu::Gpu::ScaleTarget PanelScale::target(uint32_t* px, uint32_t pitch_px) const {
  ds::gpu::Gpu::ScaleTarget t;
  t.px = px;
  t.pitch = pitch_px;
  t.h = h_;
  t.xrun = xrun_.data();
  t.grid = 256;       // no LCD grid
  t.chunky = 0;
  t.blend = 2;        // seams blended in linear light
  t.seam_w = seam_w_.data();
  return t;
}

}  // namespace feather

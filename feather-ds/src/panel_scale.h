// SPDX-License-Identifier: GPL-3.0-or-later
// The DS screen scaled to a 640x480 panel (2.5x), done by the core while it renders: each
// scanline is written straight into the panel's buffer through Gpu::ScaleTarget. Sharp pixels;
// only the panel pixel straddling two DS pixels (every other boundary at 2.5x) is blended, in
// linear light (DSperate's `seam = blend_linear`). The tables are DSperate's own (display.cpp,
// Display::build_scale), reduced to the one case Feather has: a whole panel per screen.
#pragma once

#include "core/gpu/gpu.h"

#include <cstdint>
#include <vector>

namespace feather {

constexpr uint32_t kPanelW = 640, kPanelH = 480;

class PanelScale {
 public:
  explicit PanelScale(uint32_t w = kPanelW, uint32_t h = kPanelH);
  PanelScale(const PanelScale&) = delete;
  PanelScale& operator=(const PanelScale&) = delete;

  // A scale target writing into `px` (top-left of the panel's buffer), `pitch_px` pixels per row.
  // Points into this object's tables: it must outlive the target.
  ds::gpu::Gpu::ScaleTarget target(uint32_t* px, uint32_t pitch_px) const;

  const std::vector<uint16_t>& xrun() const { return xrun_; }
  const std::vector<uint8_t>& seam_w() const { return seam_w_; }

 private:
  uint32_t w_, h_;
  std::vector<uint16_t> xrun_;   // 257 entries: DS pixel s covers panel columns [xrun[s], xrun[s+1])
  std::vector<uint8_t> seam_w_;  // 256 entries: weight (0..255) of pixel s+1 in run s's last pixel
};

}  // namespace feather

// SPDX-License-Identifier: GPL-3.0-or-later
// Which connected panel shows which DS screen, from what the display driver reports.
#pragma once

#include <cstddef>
#include <cstdint>
#include <optional>
#include <vector>

namespace feather {

// The highest CRTC index (position in the card's CRTC list) the encoder can use: bit i of
// `possible_crtcs` is CRTC i. -1 when it can use none of the `crtc_count` CRTCs.
int crtc_rank(uint32_t possible_crtcs, size_t crtc_count);

struct PanelPick {
  size_t top = 0, bottom = 0;           // indexes into the candidates
  size_t top_crtc = 0, bottom_crtc = 0; // CRTC indexes to drive them with
};

// The RG DS has two panels: the top one hangs off the second video port (vp1), the bottom one off
// the first (vp0). So the connector whose encoder reaches the highest CRTC index is the top
// screen's (the first on a tie), and the best of the others the bottom screen's. Each gets the
// lowest CRTC its encoder can use that the other has not taken, the more constrained one first.
// `possible` holds one encoder mask per connected connector. Empty when there are fewer than two
// connectors or no CRTCs can be shared out.
std::optional<PanelPick> pick_panels(const std::vector<uint32_t>& possible, size_t crtc_count);

}  // namespace feather

// SPDX-License-Identifier: GPL-3.0-or-later
// Whether a scaled screen is a DS start-up blank. While a game sets up, the DS blanks its screens
// (forced blank, engine powered down), which a real DS shows as plain white: SoulSilver for 2.7 s,
// Chrono Trigger for 0.9 s. Feather keeps the backlights off through it and lights them at the
// first other picture (a deliberate difference from the hardware, user 2026-12-06; README).
#pragma once

#include <cstdint>

namespace feather {

// True when every pixel of the w x h picture is one bright colour (each channel >= 0xC0).
bool start_blank(const uint32_t* px, uint32_t pitch_px, uint32_t w, uint32_t h);

}  // namespace feather

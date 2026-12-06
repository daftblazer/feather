// SPDX-License-Identifier: GPL-3.0-or-later
// The DS button bits as plain constants. <linux/input.h> #defines BTN_A, BTN_SELECT, BTN_START and
// others, which are also the core's enumerator names: this header takes the core's names first, so
// include it before <linux/input.h> and use these afterwards.
#pragma once

#include "core/io/io.h"

#include <cstdint>

namespace feather::ds_button {

using Button = ds::io::Io::Button;
constexpr uint32_t bit(Button b) { return 1u << static_cast<uint32_t>(b); }

constexpr uint32_t kA = bit(Button::BTN_A), kB = bit(Button::BTN_B), kX = bit(Button::BTN_X), kY = bit(Button::BTN_Y);
constexpr uint32_t kL = bit(Button::BTN_L), kR = bit(Button::BTN_R);
constexpr uint32_t kSelect = bit(Button::BTN_SELECT), kStart = bit(Button::BTN_START);
constexpr uint32_t kUp = bit(Button::BTN_UP), kDown = bit(Button::BTN_DOWN), kLeft = bit(Button::BTN_LEFT), kRight = bit(Button::BTN_RIGHT);

}  // namespace feather::ds_button

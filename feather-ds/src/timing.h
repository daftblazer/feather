// SPDX-License-Identifier: GPL-3.0-or-later
// Start-up lines on stderr are in seconds since power-on: the SoC's generic timer starts at
// power-on and is never reset, so the player's start can be placed in the boot timeline.
#pragma once

namespace feather {

// Seconds since power-on (CNTVCT_EL0 / CNTFRQ_EL0); on other hosts, seconds since the process started.
double since_power_on();

}  // namespace feather

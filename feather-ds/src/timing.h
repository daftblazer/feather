// SPDX-License-Identifier: GPL-3.0-or-later
// Start-up and frame-rate lines on stderr, in seconds since power-on: the SoC's generic timer
// starts at power-on and is never reset, so the player's start can be placed in the boot timeline.
#pragma once

#include <cstdint>

namespace feather {

// Seconds since power-on (CNTVCT_EL0 / CNTFRQ_EL0); on other hosts, seconds since the process started.
double since_power_on();

// Counts the top panel's page flips: logs the first, then one line per `kReportEvery` flips (about
// ten seconds at 59.6 Hz) with the rate since the previous line.
class FlipReport {
 public:
  static constexpr uint32_t kReportEvery = 600;
  void note_flip();
  uint32_t flips() const { return flips_; }

 private:
  uint32_t flips_ = 0;
  double last_ = 0.0;
};

}  // namespace feather

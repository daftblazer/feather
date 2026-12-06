// SPDX-License-Identifier: GPL-3.0-or-later
// The panels' backlights, switched as a pair so both screens light up at the same moment, with the
// first game frame on both (not as each panel is powered up). Only the switch (bl_power): the
// brightness level is feather-init's.
#pragma once

#include <string>
#include <vector>

namespace feather::backlight {

// Every backlight under /sys/class/backlight on (true) or off (false). Quietly does nothing
// without the sysfs files (a host test run).
void set_all(bool on);

// Every backlight's level held at 0 while panels are powered up (enabling a panel switches its
// backlight on; at level 0 a PWM backlight stays dark), put back by release().
class Hold {
 public:
  Hold();
  ~Hold() { release(); }
  void release();

 private:
  struct Level { std::string name, value; };
  std::vector<Level> levels_;
};

}  // namespace feather::backlight

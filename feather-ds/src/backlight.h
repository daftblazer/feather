// SPDX-License-Identifier: GPL-3.0-or-later
// The panels' backlights, switched as a pair so both screens light up at the same moment, with the
// first game frame on both (not as each panel is powered up). Only the switch (bl_power): the
// brightness level is feather-init's.
#pragma once

namespace feather::backlight {

// Every backlight under /sys/class/backlight on (true) or off (false). Quietly does nothing
// without the sysfs files (a host test run).
void set_all(bool on);

}  // namespace feather::backlight

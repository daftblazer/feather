// SPDX-License-Identifier: GPL-3.0-or-later
// The panels' backlights. feather-init keeps every backlight at level 0 until there is a picture
// and passes the levels to set in FEATHER_BACKLIGHTS ("name=level,..."); feather-ds sets them
// once both panels show the game, so both screens light up at the same moment.
#pragma once

namespace feather::backlight {

// The levels from FEATHER_BACKLIGHTS. Without it (started by hand, a host run) does nothing.
void light();

}  // namespace feather::backlight

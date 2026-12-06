// SPDX-License-Identifier: GPL-3.0-or-later
#include "check.h"
#include "ds_buttons.h"
#include "input.h"

#include <linux/input.h>

using namespace feather;
using namespace ds_button;

int main() {
  // Nintendo layout: east is A, south is B, north is X, west is Y.
  CHECK(button_bit_for_key(BTN_EAST) == kA);
  CHECK(button_bit_for_key(BTN_SOUTH) == kB);
  CHECK(button_bit_for_key(BTN_NORTH) == kX);
  CHECK(button_bit_for_key(BTN_WEST) == kY);
  CHECK(button_bit_for_key(BTN_TL) == kL);
  CHECK(button_bit_for_key(BTN_TR) == kR);
  CHECK(button_bit_for_key(BTN_SELECT) == kSelect);
  CHECK(button_bit_for_key(BTN_START) == kStart);
  CHECK(button_bit_for_key(BTN_DPAD_UP) == kUp);
  CHECK(button_bit_for_key(BTN_DPAD_RIGHT) == kRight);
  // Reserved for feather-init or unused.
  CHECK(button_bit_for_key(BTN_MODE) == 0);
  CHECK(button_bit_for_key(KEY_HOME) == 0);
  CHECK(button_bit_for_key(KEY_VOLUMEUP) == 0);
  CHECK(button_bit_for_key(KEY_POWER) == 0);
  CHECK(button_bit_for_key(KEY_PLAYPAUSE) == 0);
  CHECK(button_bit_for_key(BTN_TL2) == 0);

  // Stick past half its travel is the d-pad.
  CHECK(stick_dirs(512, 512, 0, 1023, 0, 1023) == 0);
  CHECK(stick_dirs(700, 512, 0, 1023, 0, 1023) == 0);
  CHECK(stick_dirs(900, 512, 0, 1023, 0, 1023) == kRight);
  CHECK(stick_dirs(100, 1000, 0, 1023, 0, 1023) == (kLeft | kDown));
  CHECK(stick_dirs(512, 50, 0, 1023, 0, 1023) == kUp);

  // Touch: the 640x480 panel onto 256x192 (2.5 panel pixels per DS pixel).
  auto p = touch_to_ds(0, 0, 0, 639, 0, 479);
  CHECK(p.x == 0 && p.y == 0);
  p = touch_to_ds(639, 479, 0, 639, 0, 479);
  CHECK(p.x == 255 && p.y == 191);
  p = touch_to_ds(320, 240, 0, 639, 0, 479);
  CHECK(p.x == 128 && p.y == 96);
  p = touch_to_ds(2, 2, 0, 639, 0, 479);
  CHECK(p.x == 0 && p.y == 0);
  p = touch_to_ds(3, 3, 0, 639, 0, 479);
  CHECK(p.x == 1 && p.y == 1);
  p = touch_to_ds(5000, -20, 0, 639, 0, 479);  // out of range clamps
  CHECK(p.x == 255 && p.y == 0);

  // Single-touch events.
  TouchState t;
  t.set_range(0, 639, 0, 479);
  CHECK(!t.down());
  t.feed(EV_ABS, ABS_X, 320);
  t.feed(EV_ABS, ABS_Y, 240);
  t.feed(EV_KEY, BTN_TOUCH, 1);
  CHECK(t.down() && t.point().x == 128 && t.point().y == 96);
  t.feed(EV_KEY, BTN_TOUCH, 0);
  CHECK(!t.down());
  // Multi-touch protocol: the tracking id carries contact.
  t.feed(EV_ABS, ABS_MT_TRACKING_ID, 7);
  t.feed(EV_ABS, ABS_MT_POSITION_X, 639);
  t.feed(EV_ABS, ABS_MT_POSITION_Y, 479);
  CHECK(t.down() && t.point().x == 255 && t.point().y == 191);
  t.feed(EV_ABS, ABS_MT_TRACKING_ID, -1);
  CHECK(!t.down());
  return check::finish("input");
}

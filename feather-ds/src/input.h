// SPDX-License-Identifier: GPL-3.0-or-later
// Buttons and the touch panel straight from evdev: the gpio-keys pad (Nintendo layout, east is A),
// and the bottom panel's Goodix touch controller mapped onto the bottom DS screen. The mapping
// functions are pure so they can be tested; `Input` reads the devices.
#pragma once

#include <cstdint>
#include <string>
#include <vector>

namespace feather {

constexpr const char* kTouchDeviceName = "Goodix Capacitive TouchScreen";

// The DS button bit (1 << ds::io::Io::Button) an evdev key code drives, 0 for keys that drive
// nothing: MODE, HOME, the volume keys, power and the shoulder buttons a DS lacks are
// feather-init's.
uint32_t button_bit_for_key(uint16_t code);

// D-pad bits for a stick position: a direction counts once the stick is past half of its travel.
uint32_t stick_dirs(int x, int y, int x_min, int x_max, int y_min, int y_max);

// A touch position from the controller's axis ranges onto the 256x192 bottom screen.
struct TouchPoint { int x, y; };
TouchPoint touch_to_ds(int raw_x, int raw_y, int x_min, int x_max, int y_min, int y_max);

// What the touch controller has reported (single-touch or multi-touch protocol).
class TouchState {
 public:
  void set_range(int x_min, int x_max, int y_min, int y_max);
  // One input event; returns true when it changes what a frame sees.
  void feed(uint16_t type, uint16_t code, int32_t value);
  bool down() const { return down_; }
  TouchPoint point() const { return touch_to_ds(x_, y_, x_min_, x_max_, y_min_, y_max_); }

 private:
  int x_ = 0, y_ = 0, x_min_ = 0, x_max_ = 639, y_min_ = 0, y_max_ = 479;
  bool down_ = false;
};

class Input {
 public:
  ~Input();
  // Opens every /dev/input/event*; the device called kTouchDeviceName is the touch screen.
  void open();
  // Reads everything pending (never blocks). Returns true if any state changed.
  bool poll();
  uint32_t buttons() const;            // DS button bits, d-pad from the sticks included
  bool touching() const { return touch_.down(); }
  TouchPoint touch() const { return touch_.point(); }
  size_t devices() const { return devs_.size(); }

 private:
  struct Dev {
    int fd;
    bool is_touch;
    bool has_stick;
    int range[4];  // x_min x_max y_min y_max of ABS_X / ABS_Y
    int pos[2];
  };
  std::vector<Dev> devs_;
  uint32_t keys_ = 0;
  TouchState touch_;
};

}  // namespace feather

// SPDX-License-Identifier: GPL-3.0-or-later
#include "input.h"

#include "ds_buttons.h"

#include <cstdio>
#include <cstring>
#include <fcntl.h>
#include <linux/input.h>
#include <sys/ioctl.h>
#include <unistd.h>

namespace feather {

using namespace ds_button;

namespace {
bool abs_range(int fd, unsigned axis, int& lo, int& hi) {
  input_absinfo info{};
  if (ioctl(fd, EVIOCGABS(axis), &info) != 0 || info.maximum <= info.minimum) return false;
  lo = info.minimum;
  hi = info.maximum;
  return true;
}
}  // namespace

uint32_t button_bit_for_key(uint16_t code) {
  switch (code) {
    case BTN_EAST: return kA;
    case BTN_SOUTH: return kB;
    case BTN_NORTH: return kX;
    case BTN_WEST: return kY;
    case BTN_TL: return kL;
    case BTN_TR: return kR;
    case BTN_SELECT: return kSelect;
    case BTN_START: return kStart;
    case BTN_DPAD_UP: return kUp;
    case BTN_DPAD_DOWN: return kDown;
    case BTN_DPAD_LEFT: return kLeft;
    case BTN_DPAD_RIGHT: return kRight;
    default: return 0;
  }
}

uint32_t stick_dirs(int x, int y, int x_min, int x_max, int y_min, int y_max) {
  auto dir = [](int v, int lo, int hi) {
    const int centre = (lo + hi) / 2, half = (hi - lo) / 2;
    if (half <= 0) return 0;
    if ((v - centre) * 2 < -half) return -1;
    if ((v - centre) * 2 > half) return 1;
    return 0;
  };
  const int dx = dir(x, x_min, x_max), dy = dir(y, y_min, y_max);
  return (dx < 0 ? kLeft : 0) | (dx > 0 ? kRight : 0) | (dy < 0 ? kUp : 0) |
         (dy > 0 ? kDown : 0);
}

TouchPoint touch_to_ds(int raw_x, int raw_y, int x_min, int x_max, int y_min, int y_max) {
  const long w = static_cast<long>(x_max) - x_min + 1, h = static_cast<long>(y_max) - y_min + 1;
  long x = (static_cast<long>(raw_x) - x_min) * static_cast<long>(ds::SCREEN_W) / (w > 0 ? w : 1);
  long y = (static_cast<long>(raw_y) - y_min) * static_cast<long>(ds::SCREEN_H) / (h > 0 ? h : 1);
  x = x < 0 ? 0 : (x > static_cast<long>(ds::SCREEN_W) - 1 ? static_cast<long>(ds::SCREEN_W) - 1 : x);
  y = y < 0 ? 0 : (y > static_cast<long>(ds::SCREEN_H) - 1 ? static_cast<long>(ds::SCREEN_H) - 1 : y);
  return {static_cast<int>(x), static_cast<int>(y)};
}

void TouchState::set_range(int x_min, int x_max, int y_min, int y_max) {
  x_min_ = x_min; x_max_ = x_max; y_min_ = y_min; y_max_ = y_max;
}

void TouchState::feed(uint16_t type, uint16_t code, int32_t value) {
  if (type == EV_ABS) {
    if (code == ABS_X || code == ABS_MT_POSITION_X) x_ = value;
    else if (code == ABS_Y || code == ABS_MT_POSITION_Y) y_ = value;
    else if (code == ABS_MT_TRACKING_ID) down_ = value >= 0;
  } else if (type == EV_KEY && code == BTN_TOUCH) {
    down_ = value != 0;
  }
}

Input::~Input() {
  for (const Dev& d : devs_) ::close(d.fd);
}

void Input::open() {
  for (int i = 0; i < 32; ++i) {
    char path[32];
    std::snprintf(path, sizeof path, "/dev/input/event%d", i);
    const int fd = ::open(path, O_RDONLY | O_NONBLOCK | O_CLOEXEC);
    if (fd < 0) continue;
    char name[128] = {};
    ioctl(fd, EVIOCGNAME(sizeof name - 1), name);
    Dev d{fd, std::strcmp(name, kTouchDeviceName) == 0, false, {0, 0, 0, 0}, {0, 0}};
    if (d.is_touch) {
      int xl = 0, xh = 639, yl = 0, yh = 479;
      const bool mt = abs_range(fd, ABS_MT_POSITION_X, xl, xh) && abs_range(fd, ABS_MT_POSITION_Y, yl, yh);
      if (!mt && !(abs_range(fd, ABS_X, xl, xh) && abs_range(fd, ABS_Y, yl, yh))) { xl = 0; xh = 639; yl = 0; yh = 479; }
      touch_.set_range(xl, xh, yl, yh);
    } else {
      d.has_stick = abs_range(fd, ABS_X, d.range[0], d.range[1]) && abs_range(fd, ABS_Y, d.range[2], d.range[3]);
      d.pos[0] = (d.range[0] + d.range[1]) / 2;
      d.pos[1] = (d.range[2] + d.range[3]) / 2;
    }
    devs_.push_back(d);
  }
}

bool Input::poll() {
  bool changed = false;
  for (Dev& d : devs_) {
    input_event ev[64];
    for (;;) {
      const ssize_t n = read(d.fd, ev, sizeof ev);
      if (n <= 0) break;
      for (size_t i = 0; i < static_cast<size_t>(n) / sizeof(input_event); ++i) {
        const input_event& e = ev[i];
        if (d.is_touch) {
          touch_.feed(e.type, e.code, e.value);
          changed = true;
        } else if (e.type == EV_KEY && e.value != 2) {
          if (const uint32_t b = button_bit_for_key(e.code)) {
            keys_ = e.value ? (keys_ | b) : (keys_ & ~b);
            changed = true;
          }
        } else if (e.type == EV_ABS && d.has_stick && (e.code == ABS_X || e.code == ABS_Y)) {
          d.pos[e.code == ABS_X ? 0 : 1] = e.value;
          changed = true;
        }
      }
    }
  }
  return changed;
}

uint32_t Input::buttons() const {
  uint32_t m = keys_;
  for (const Dev& d : devs_)
    if (d.has_stick) m |= stick_dirs(d.pos[0], d.pos[1], d.range[0], d.range[1], d.range[2], d.range[3]);
  return m;
}

}  // namespace feather

// SPDX-License-Identifier: GPL-3.0-or-later
// Both panels through KMS: per panel three XRGB8888 dumb buffers, page flips with completion
// events, one DRM file for the two of them. The CPU scaler (the core's, see panel_scale.h) draws
// the picture at its final size, so the display hardware does no scaling. No GPU, no GBM.
#pragma once

#include "timing.h"

#include <cstdint>
#include <string>

namespace feather {

class Kms;

class Panel {
 public:
  uint32_t width() const { return w_; }
  uint32_t height() const { return h_; }
  uint32_t pitch_px() const { return pitch_ / 4; }
  // A buffer no flip is using, waiting for the flip that frees one if need be (that wait is the
  // vblank pacing). Null when the display is gone.
  uint32_t* begin();
  // Hands the buffer from begin() to the display: flipped at the next vblank, or after the
  // flip still pending.
  void end();

 private:
  friend class Kms;
  enum class State : uint8_t { Free, Drawing, Shown, Pending, Queued };
  struct Buf {
    uint32_t handle = 0, fb = 0;
    uint32_t* px = nullptr;
    size_t bytes = 0;
    State state = State::Free;
  };
  static constexpr int kBufs = 3;

  bool flip(int i);
  void retire();

  Kms* kms_ = nullptr;
  uint32_t id_ = 0;       // user data of this panel's flip events
  uint32_t conn_ = 0, crtc_ = 0;
  uint32_t w_ = 0, h_ = 0, pitch_ = 0;
  Buf bufs_[kBufs];
  int cur_ = -1, pending_ = -1, queued_ = -1, shown_ = -1;
  bool dead_ = false;
  FlipReport* report_ = nullptr;
  bool shown_game_ = false;  // the frame drawn at content_ready() has reached the screen
  uint64_t flips_ = 0, retired_ = 0;   // flips issued, flips completed (in order)
  uint64_t light_at_ = UINT64_MAX;     // retired_ count at which that frame is on screen
};

class Kms {
 public:
  ~Kms();
  // The inherited descriptor (FEATHER_DRM_FD) when set and usable, else the first /dev/dri/card*
  // with two connected 640x480 panels. Empty on success, else why not. The panels are switched
  // on, black, when this returns.
  std::string open();
  Panel& top() { return panels_[0]; }
  Panel& bottom() { return panels_[1]; }
  // The top panel's refresh rate from its mode timings (the pace of the game).
  double refresh_hz() const { return refresh_hz_; }
  // Counts the top panel's flips for the timing lines.
  void report_flips(FlipReport* r) { panels_[0].report_ = r; }
  // Reads pending flip events; waits for one (at most a second) when `block`. False on a stuck display.
  bool pump(bool block);
  // Lets the flips in flight finish.
  void settle();
  // The frame being drawn is the game's first picture (not its start-up white): the backlights
  // go on once it is on both panels. Until then the screens stay dark.
  void content_ready();
  bool has_content() const { return content_; }

 private:
  friend class Panel;
  std::string setup(int fd);
  std::string make_buffers(Panel& p);
  void drop(Panel& p);

  // Both backlights go on together once both panels show a game frame (Panel::retire).
  void panel_shown();

  int fd_ = -1;
  bool lit_ = false;
  bool content_ = false;
  Panel panels_[2];
  double refresh_hz_ = 60.0;
};

}  // namespace feather

// SPDX-License-Identifier: GPL-3.0-or-later
// The speaker through ALSA: the emulation thread resamples the SPU's output to the codec's 48 kHz
// into a ring, and a thread of its own owns the PCM and drains the ring in small periods. The
// resampling ratio follows the ring's fill (feather-play's scheme), so the sound neither runs dry
// nor overflows while the display sets the pace. Volume and routing are feather-init's.
#pragma once

#include "audio_ring.h"

#include <atomic>
#include <memory>
#include <mutex>
#include <string>
#include <thread>
#include <vector>

namespace feather {

struct AudioStats {
  uint64_t underruns;
  size_t min_fill, max_fill;
};

// The ids of the sound cards the kernel registered (/sys/class/sound/cardN/id).
std::vector<std::string> sound_card_ids();

class Audio {
 public:
  ~Audio();
  // `rate`: the input rate the core's samples arrive at, per second of wall time. `trim`: the rate
  // trim learned on an earlier run. Empty string on success, else why there is no sound.
  std::string open(double rate, double trim);
  bool is_open() const { return pcm_ != nullptr; }
  // Resamples interleaved stereo frames and queues them; never blocks, drops what does not fit.
  void push(const int16_t* frames, size_t count);
  AudioStats take_stats();
  double trim() const { return drc_.trim(); }
  // The latest resampling step relative to the nominal one, as a fraction (+0.005 = 0.5 % faster).
  double drc_offset() const { return nominal_ > 0 ? step_ / nominal_ - 1.0 : 0.0; }
  void close();

 private:
  void drain_loop(size_t period);

  struct Pcm;
  Pcm* pcm_ = nullptr;
  std::mutex mu_;
  Ring ring_{kRingFrames};
  std::atomic<bool> stop_{false};
  std::thread thread_;
  Resampler resampler_;
  Drc drc_;
  double nominal_ = 0.0, step_ = 0.0;
  std::vector<int16_t> scratch_;
};

}  // namespace feather

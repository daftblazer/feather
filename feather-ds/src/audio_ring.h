// SPDX-License-Identifier: GPL-3.0-or-later
// The audio path's pure parts, as in feather-play (Rust): a ring of S16 stereo frames between the
// emulation thread and the thread that owns the ALSA device, dynamic rate control that keeps the
// ring half full, and a linear resampler that follows the controlled ratio.
#pragma once

#include <cstddef>
#include <cstdint>
#include <string>
#include <vector>

namespace feather {

constexpr uint32_t kOutRate = 48000;           // the codec's rate
constexpr size_t kRingFrames = 3840;           // 80 ms
constexpr size_t kTargetFrames = kRingFrames / 2;
constexpr double kMaxDrc = 0.005;              // largest ratio change from the fill error alone
constexpr double kMaxTrim = 0.015;             // largest learned steady mismatch on top
// Per step, the fill error's share added to the trim. With the proportional part this makes the
// loop damped (~0.7) and settled in ~20 s at one step per frame (same figure as feather-play).
constexpr double kTrimGain = 5e-6;

// Fixed-size ring of interleaved stereo frames, with the statistics of a reporting interval.
class Ring {
 public:
  explicit Ring(size_t frames);
  size_t frames() const { return len_ / 2; }
  size_t capacity() const { return buf_.size() / 2; }
  // Appends what fits; returns the number of frames dropped because the ring was full.
  size_t push(const int16_t* samples, size_t sample_count);
  // Fills `out` with the oldest samples, the rest with silence; returns the frames that were real.
  // A short count after the first push is an underrun.
  size_t pop(int16_t* out, size_t sample_count);

  uint64_t underruns = 0;
  size_t min_fill, max_fill = 0;
  void reset_stats();

 private:
  void note_fill();
  std::vector<int16_t> buf_;
  size_t read_ = 0, len_ = 0;
  bool primed_ = false;
};

// Input frames consumed per output frame. A fuller ring consumes faster, draining it.
class Drc {
 public:
  Drc() = default;
  explicit Drc(double trim);
  double step(double nominal, size_t fill, size_t target, size_t capacity);
  double trim() const { return trim_; }

 private:
  double trim_ = 0.0;
};

// Linear-interpolating stereo resampler that keeps its position between calls.
class Resampler {
 public:
  // `step` input frames per output frame; appends the interleaved result to `out`.
  void process(const int16_t* in, size_t frames, double step, std::vector<int16_t>& out);

 private:
  double pos_ = 0.0;
  int16_t last_[2] = {0, 0};
};

// The ALSA card to play on: the RG DS codec first, then the RG353VS one, else the first card.
// Empty when `ids` is empty.
std::string pick_card_id(const std::vector<std::string>& ids);

}  // namespace feather

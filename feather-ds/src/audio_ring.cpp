// SPDX-License-Identifier: GPL-3.0-or-later
#include "audio_ring.h"

#include <algorithm>
#include <cmath>

namespace feather {

Ring::Ring(size_t frames) : min_fill(frames), buf_(frames * 2, 0) {}

void Ring::note_fill() {
  min_fill = std::min(min_fill, frames());
  max_fill = std::max(max_fill, frames());
}

void Ring::reset_stats() {
  underruns = 0;
  min_fill = max_fill = frames();
}

size_t Ring::push(const int16_t* samples, size_t n) {
  const size_t room = buf_.size() - len_;
  const size_t take = std::min(room, n) & ~size_t{1};
  const size_t start = (read_ + len_) % buf_.size();
  const size_t first = std::min(take, buf_.size() - start);
  std::copy(samples, samples + first, buf_.begin() + static_cast<std::ptrdiff_t>(start));
  std::copy(samples + first, samples + take, buf_.begin());
  len_ += take;
  if (take > 0) primed_ = true;
  note_fill();
  return (n - take) / 2;
}

size_t Ring::pop(int16_t* out, size_t n) {
  const size_t take = std::min(len_, n) & ~size_t{1};
  const size_t first = std::min(take, buf_.size() - read_);
  std::copy(buf_.begin() + static_cast<std::ptrdiff_t>(read_), buf_.begin() + static_cast<std::ptrdiff_t>(read_ + first), out);
  std::copy(buf_.begin(), buf_.begin() + static_cast<std::ptrdiff_t>(take - first), out + first);
  std::fill(out + take, out + n, int16_t{0});
  read_ = (read_ + take) % buf_.size();
  len_ -= take;
  if (take < n && primed_) ++underruns;
  note_fill();
  return take / 2;
}

Drc::Drc(double trim) : trim_(std::isfinite(trim) ? std::clamp(trim, -kMaxTrim, kMaxTrim) : 0.0) {}

double Drc::step(double nominal, size_t fill, size_t target, size_t capacity) {
  const double err = std::clamp((static_cast<double>(fill) - static_cast<double>(target)) / (static_cast<double>(capacity) / 2.0), -1.0, 1.0);
  trim_ = std::clamp(trim_ + err * kTrimGain, -kMaxTrim, kMaxTrim);
  return nominal * (1.0 + err * kMaxDrc + trim_);
}

void Resampler::process(const int16_t* in, size_t n, double step, std::vector<int16_t>& out) {
  if (n == 0) return;
  // Frame 0 of the virtual signal is the last frame of the previous call, 1..=n the input.
  auto at = [&](size_t i, size_t c) -> double { return i == 0 ? last_[c] : in[(i - 1) * 2 + c]; };
  while (pos_ < static_cast<double>(n)) {
    const size_t i = static_cast<size_t>(pos_);
    const double f = pos_ - static_cast<double>(i);
    for (size_t c = 0; c < 2; ++c) out.push_back(static_cast<int16_t>(at(i, c) * (1.0 - f) + at(i + 1, c) * f));
    pos_ += step;
  }
  pos_ -= static_cast<double>(n);
  last_[0] = in[(n - 1) * 2];
  last_[1] = in[(n - 1) * 2 + 1];
}

std::string pick_card_id(const std::vector<std::string>& ids) {
  for (const char* known : {"rk817ext", "rk817int"})
    for (const std::string& id : ids)
      if (id == known) return id;
  return ids.empty() ? std::string() : ids.front();
}

}  // namespace feather

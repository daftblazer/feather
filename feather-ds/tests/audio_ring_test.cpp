// SPDX-License-Identifier: GPL-3.0-or-later
#include "audio_ring.h"
#include "check.h"

#include <algorithm>
#include <cmath>
#include <vector>

using namespace feather;

int main() {
  // Ring order across the wrap.
  {
    Ring r(4);
    const int16_t a[] = {1, 1, 2, 2, 3, 3};
    CHECK(r.push(a, 6) == 0);
    int16_t out[4];
    CHECK(r.pop(out, 4) == 2);
    CHECK(out[0] == 1 && out[1] == 1 && out[2] == 2 && out[3] == 2);
    const int16_t b[] = {4, 4, 5, 5, 6, 6, 7, 7};
    CHECK(r.push(b, 8) == 1);  // one frame does not fit
    int16_t out2[8];
    CHECK(r.pop(out2, 8) == 4);
    const int16_t want[] = {3, 3, 4, 4, 5, 5, 6, 6};
    for (int i = 0; i < 8; ++i) CHECK(out2[i] == want[i]);
  }
  // Silence on an underrun, counted only after the start.
  {
    Ring r(8);
    int16_t out[4] = {9, 9, 9, 9};
    CHECK(r.pop(out, 4) == 0);
    CHECK(out[0] == 0 && out[3] == 0 && r.underruns == 0);
    const int16_t s[] = {7, 7};
    r.push(s, 2);
    CHECK(r.pop(out, 4) == 1);
    CHECK(out[0] == 7 && out[2] == 0 && r.underruns == 1);
    r.reset_stats();
    CHECK(r.underruns == 0);
  }
  // DRC: nominal at the target, clamped, trim bounded.
  {
    const double n = 32728.5 / 48000.0;
    auto fresh = [&](size_t fill) { return Drc().step(n, fill, 1920, 3840); };
    CHECK(fresh(1920) == n);
    CHECK(std::fabs(fresh(3840) / n - 1.005 - kTrimGain) < 1e-12);
    CHECK(std::fabs(fresh(0) / n - 0.995 + kTrimGain) < 1e-12);
    CHECK(fresh(100000) == fresh(3840));
    CHECK(fresh(2500) > n);
    Drc d;
    for (int i = 0; i < 100000; ++i) d.step(n, 0, 1920, 3840);
    CHECK(d.trim() == -kMaxTrim);
    CHECK(Drc(1.0).trim() == kMaxTrim);
    CHECK(Drc(std::nan("")).trim() == 0.0);
  }
  // The RG DS case: the codec drains ~0.85% faster than the nominal ratio feeds it. The
  // proportional part alone cannot cover that; the learned trim keeps the ring from running dry.
  {
    const double n = 32728.5 / 48000.0;
    const double target = 1920, cap = 3840;
    const double in_per_push = 32728.5 / 59.61;
    const double drain_per_push = 48000.0 / 59.61 * 1.0085;
    Drc d;
    double fill = target;
    int dry_late = 0;
    for (int push = 0; push < 60 * 120; ++push) {
      const double step = d.step(n, static_cast<size_t>(std::max(fill, 0.0)), 1920, 3840);
      fill = std::min(fill + in_per_push / step, cap) - drain_per_push;
      if (fill < 0) {
        fill = 0;
        if (push > 60 * 60) ++dry_late;
      }
    }
    CHECK(dry_late == 0);
    CHECK(std::fabs(fill - target) < 400.0);
    CHECK(d.trim() < -0.003 && d.trim() > -kMaxTrim);
  }
  // Resampler: a ramp stays a ramp across calls; 2:1 gives half the frames.
  {
    std::vector<int16_t> in;
    for (int i = 0; i < 200; ++i) { in.push_back(static_cast<int16_t>(i * 10)); in.push_back(static_cast<int16_t>(-i * 10)); }
    Resampler rs;
    std::vector<int16_t> out;
    rs.process(in.data(), 100, 2.0, out);
    rs.process(in.data() + 200, 100, 2.0, out);
    CHECK(std::llabs(static_cast<long long>(out.size() / 2) - 100) <= 1);
    for (size_t i = 2; i + 1 < out.size() / 2; ++i) CHECK(out[i * 2] - out[(i - 1) * 2] == 20);
  }
  // Card choice.
  CHECK(pick_card_id({"rk817ext"}) == "rk817ext");
  CHECK(pick_card_id({"rk817int", "rk817ext"}) == "rk817ext");
  CHECK(pick_card_id({"rk817int"}) == "rk817int");
  CHECK(pick_card_id({"other"}) == "other");
  CHECK(pick_card_id({}).empty());
  return check::finish("audio_ring");
}

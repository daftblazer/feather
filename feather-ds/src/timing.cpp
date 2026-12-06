// SPDX-License-Identifier: GPL-3.0-or-later
#include "timing.h"

#include <cstdio>
#include <ctime>

namespace feather {

namespace {
double process_clock() {
  timespec ts{};
  clock_gettime(CLOCK_MONOTONIC, &ts);
  return static_cast<double>(ts.tv_sec) + static_cast<double>(ts.tv_nsec) * 1e-9;
}
const double g_started = process_clock();
}  // namespace

double since_power_on() {
#if defined(__aarch64__)
  uint64_t cnt = 0, frq = 0;
  asm volatile("isb; mrs %0, cntvct_el0" : "=r"(cnt));
  asm volatile("mrs %0, cntfrq_el0" : "=r"(frq));
  return frq ? static_cast<double>(cnt) / static_cast<double>(frq) : 0.0;
#else
  return process_clock() - g_started;
#endif
}

void FlipReport::note_flip() {
  ++flips_;
  if (flips_ != 1 && flips_ % kReportEvery != 0) return;
  const double now = since_power_on();
  if (flips_ == 1)
    std::fprintf(stderr, "feather-ds: page flip 1 at %.3fs since power-on\n", now);
  else
    std::fprintf(stderr, "feather-ds: page flip %u at %.3fs, %.2f flips/s per panel since the last report\n", flips_, now,
                 static_cast<double>(kReportEvery) / (now - last_));
  last_ = now;
}

namespace {
struct Start {
  Start() { std::fprintf(stderr, "feather-ds: process start at %.3fs since power-on\n", since_power_on()); }
} g_start;
}  // namespace

}  // namespace feather

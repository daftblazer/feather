// SPDX-License-Identifier: GPL-3.0-or-later
#include "timing.h"

#include <cstdint>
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

}  // namespace feather

// SPDX-License-Identifier: GPL-3.0-or-later
// A minimal check macro for the unit tests: reports every failure, exits non-zero at the end.
#pragma once
#include <cstdio>

namespace check {
inline int& failures() { static int n = 0; return n; }
inline int finish(const char* name) {
  if (failures()) std::fprintf(stderr, "%s: %d check(s) failed\n", name, failures());
  else std::printf("%s: ok\n", name);
  return failures() ? 1 : 0;
}
}  // namespace check

#define CHECK(cond)                                                                  \
  do {                                                                               \
    if (!(cond)) {                                                                   \
      std::fprintf(stderr, "%s:%d: CHECK failed: %s\n", __FILE__, __LINE__, #cond); \
      ++check::failures();                                                           \
    }                                                                                \
  } while (0)

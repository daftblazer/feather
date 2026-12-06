// SPDX-License-Identifier: GPL-3.0-or-later
#include "check.h"
#include "panel_pick.h"

using namespace feather;

int main() {
  CHECK(crtc_rank(0b01, 3) == 0);
  CHECK(crtc_rank(0b10, 3) == 1);
  CHECK(crtc_rank(0b11, 3) == 1);
  CHECK(crtc_rank(0b1000, 3) == -1);  // a CRTC the card does not have
  CHECK(crtc_rank(0, 3) == -1);

  // RG DS: dsi0 -> vp0 (bottom), dsi1 -> vp1 (top), in either connector order.
  auto a = pick_panels({0b01, 0b10}, 3);
  CHECK(a && a->top == 1 && a->bottom == 0 && a->top_crtc == 1 && a->bottom_crtc == 0);
  auto b = pick_panels({0b10, 0b01}, 3);
  CHECK(b && b->top == 0 && b->bottom == 1 && b->top_crtc == 1 && b->bottom_crtc == 0);
  // A tie goes to the first connector.
  auto c = pick_panels({0b10, 0b10}, 3);
  CHECK(!c);  // both need vp1: they cannot be shared out
  auto d = pick_panels({0b11, 0b11}, 2);
  CHECK(d && d->top == 0 && d->bottom == 1 && d->top_crtc != d->bottom_crtc);
  // The more constrained encoder gets its CRTC first.
  auto e = pick_panels({0b11, 0b01}, 2);
  CHECK(e && e->top == 0 && e->top_crtc == 1 && e->bottom == 1 && e->bottom_crtc == 0);
  // A third connected output is ignored: the best of the others is the bottom.
  auto f = pick_panels({0b001, 0b100, 0b010}, 3);
  CHECK(f && f->top == 1 && f->bottom == 2);
  // One panel is not enough.
  CHECK(!pick_panels({0b10}, 3));
  CHECK(!pick_panels({}, 3));
  return check::finish("panel_pick");
}

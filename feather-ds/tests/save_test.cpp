// SPDX-License-Identifier: GPL-3.0-or-later
#include "check.h"
#include "core/safe_file.h"
#include "save.h"

#include <cstdio>
#include <unistd.h>

using namespace feather;

int main() {
  // The .sav name: next to the ROM, .nds replaced.
  CHECK(sav_path_for("/cart/Game.nds") == "/cart/Game.sav");
  CHECK(sav_path_for("/cart/Game.NDS") == "/cart/Game.sav");
  CHECK(sav_path_for("/cart/Pokemon - SoulSilver Version (USA).nds") == "/cart/Pokemon - SoulSilver Version (USA).sav");
  CHECK(sav_path_for("/cart/a.b.nds") == "/cart/a.b.sav");
  CHECK(sav_path_for("/cart/Game.srl") == "/cart/Game.srl.sav");
  CHECK(sav_path_for("nds") == "nds.sav");

  // Timing: written 60 quiet frames after the last chip write, not before, never while clean.
  {
    SaveTimer t;
    for (int i = 0; i < 100; ++i) CHECK(!t.on_frame(false, 0));
    CHECK(!t.on_frame(true, 1));  // the write frame
    int frames_until = 0;
    bool due = false;
    while (!due && frames_until < 1000) {
      due = t.on_frame(true, 1);
      ++frames_until;
    }
    CHECK(due && frames_until == 60);
    // The game keeps writing: nothing is due, and the wait starts over from the last write.
    SaveTimer u;
    for (uint32_t w = 1; w <= 500; ++w) CHECK(!u.on_frame(true, w));
    int n = 0;
    while (!u.on_frame(true, 500)) ++n;
    CHECK(n == 59);
    // A failed write waits another quiet spell instead of retrying every frame.
    u.written(false);
    int m = 0;
    while (!u.on_frame(true, 500) && m < 1000) ++m;
    CHECK(m == 59);
  }

  // Atomic write: a temp file in the same folder, renamed over the old one, none left behind.
  {
    const std::string path = "feather_ds_save_test.sav";
    std::remove(path.c_str());
    std::string err;
    const char v1[] = "first", v2[] = "second save";
    CHECK(ds::write_file_atomic(path, v1, sizeof v1 - 1, err));
    CHECK(access((path + ".tmp").c_str(), F_OK) != 0);
    CHECK(ds::write_file_atomic(path, v2, sizeof v2 - 1, err));
    CHECK(access((path + ".tmp").c_str(), F_OK) != 0);
    std::string bytes;
    CHECK(read_save(path, bytes, err) == SaveRead::Ok && bytes == v2);
    std::remove(path.c_str());
    CHECK(read_save(path, bytes, err) == SaveRead::Missing);
  }
  return check::finish("save");
}

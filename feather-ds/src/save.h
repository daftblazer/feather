// SPDX-License-Identifier: GPL-3.0-or-later
// The battery save: <rom without .nds>.sav next to the ROM, written atomically (temp file in the
// same folder, then rename) shortly after the game stops writing its save chip, and at exit.
#pragma once

#include <cstdint>
#include <string>

namespace feather {

// "dir/Game.nds" -> "dir/Game.sav" (any case of .nds); other names just get ".sav" appended.
std::string sav_path_for(const std::string& rom_path);

// Decides when a dirty save is written: once the game has not written the chip for
// `kQuietFrames` frames (60 frames, about a second, as DSperate's own frontend waits).
class SaveTimer {
 public:
  static constexpr uint64_t kQuietFrames = 60;
  // Call once per frame with the chip's dirty flag and its write counter; true when to write now.
  bool on_frame(bool dirty, uint32_t writes);
  // Report the result of a write asked for: a failure waits another quiet spell before retrying.
  void written(bool ok);

 private:
  uint64_t frame_ = 0, quiet_since_ = 0;
  uint32_t seen_ = 0;
};

enum class SaveRead { Ok, Missing, Error };
// The save file's bytes; Error carries the reason in `err`.
SaveRead read_save(const std::string& path, std::string& bytes, std::string& err);

}  // namespace feather

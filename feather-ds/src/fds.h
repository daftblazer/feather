// SPDX-License-Identifier: GPL-3.0-or-later
// The plain C interface of libfeather-dscore.so: DSperate's DS core behind a handful of calls,
// loaded at run time by feather-play, which owns the display, sound, input and saves. One game
// per process; none of the calls is thread safe. All of the core's DSperate-specific start-up
// (BIOS and ROM, direct boot, recompiler, thread placement, ROM read-ahead) is behind these.
#pragma once

#include <stddef.h>
#include <stdint.h>

#ifdef __cplusplus
extern "C" {
#endif

// The core's frame rate and the sample rate of its sound (both per second of emulated time).
void fds_av_info(double* fps, double* sample_rate);

// Before any thread exists, and after feather-play set its own real-time class: latches what the
// video workers run at and the thread layout. `realtime` is 0 for a test run on a PC.
void fds_init(int realtime);

// Loads the BIOS (or the built-in one), the ROM, the battery save (`save`, `save_len`, may be
// empty) and starts the recompiler. `mapped(user)` is called as soon as the ROM is mapped, so the
// caller can start opening the display while the core loads. 0 on success, else -1 with the
// reason in `err`.
int fds_open(const char* rom, const char* bios_dir, const uint8_t* save, size_t save_len, void (*mapped)(void*), void* user, char* err, size_t err_len);

// The end of the start-up: logs the timeline (`display_wait_ms` and `scaler_ms` are the caller's
// own steps, negative when it had none) and moves this thread to the emulation class.
void fds_begin(double display_wait_ms, double scaler_ms);

// Buttons as DS button bits, and the touch point (256x192 bottom screen coordinates).
void fds_set_input(uint32_t buttons, int touch_x, int touch_y, int touching);

// The two screens are scaled by the core straight into the caller's panel buffers. The tables
// (`xrun`: 257 entries, `seam_w`: 256) are copied; the target is per frame, `screen` 0 = top.
void fds_set_scale_tables(uint32_t panel_h, const uint16_t* xrun, const uint8_t* seam_w);
void fds_set_scale_target(int screen, uint32_t* px, uint32_t pitch_px);

void fds_run_frame(void);
// The nap of the real-time budget (rt_budget.h): once per frame, after the work.
void fds_nap(void);

// The frame's sound as interleaved s16 stereo: up to `cap_frames` frames, 0 when none are left.
size_t fds_take_audio(int16_t* out, size_t cap_frames);
void fds_drop_audio(void);

// Battery save: the chip's contents (null when the game has none), whether it was written since
// the last clear, and its write counter.
const uint8_t* fds_sram(size_t* len);
int fds_sram_dirty(void);
uint32_t fds_sram_writes(void);
void fds_sram_clear(void);

// How many times the Rumble Pak's motor line has changed since the game started (the core
// has the pak in slot 2 for every game; games without rumble never touch it). The player turns
// each change into a short pulse of the vibration motor, as DSperate's own frontend does.
uint32_t fds_rumble_events(void);

// For tests without a display: a hash of both finished screens, and how many pixels are lit.
uint64_t fds_screens_hash(void);
uint32_t fds_screens_lit(void);

// Stops the ROM read-ahead and keeps its record. The process may exit right after.
void fds_close(void);

#ifdef __cplusplus
}
#endif

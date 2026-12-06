// SPDX-License-Identifier: GPL-3.0-or-later
// libfeather-dscore.so: DSperate's DS core behind the C interface of fds.h. The start-up
// sequence, thread layout, real-time scheduling and ROM read-ahead follow DSperate's own SDL
// frontend (src/frontend/sdl/main.cpp), whose helper headers are included from there.
#include "fds.h"

#include "timing.h"

#include "core/cpu/jit/jit.h"
#include "core/gpu/gpu_raster.h"
#include "core/host_cores.h"
#include "core/nds.h"
#include "frontend/sdl/cpu_gov.h"
#include "frontend/sdl/rom_ahead.h"
#include "frontend/sdl/rt_budget.h"

#include <cstdio>
#include <cstdlib>
#include <cstring>
#include <fcntl.h>
#include <memory>
#include <optional>
#include <string>
#include <sys/stat.h>
#include <unistd.h>
#include <vector>

namespace {

// Feather's fixed Wi-Fi MAC suffix (the same figure as `net.mac_suffix` in its DSperate
// configuration): a random draw would wait for the kernel's entropy pool at boot (6.4 s once).
constexpr uint32_t kWifiMacSuffix = 4607057 & 0xFFFFFF;
constexpr uint64_t kRomAheadCap = 96ull << 20;  // DSperate's cap on the read-ahead record
constexpr uint64_t kFnvBasis = 1469598103934665603ull;
constexpr uint64_t kFnvPrime = 1099511628211ull;
// The emulation thread is placed again this many frames in: the core starts threads lazily.
constexpr uint64_t kReplaceFrame = 120;

struct Core {
  bool realtime = false;
  std::unique_ptr<ds::NDS> nds;
  std::unique_ptr<ds::cart::RomSource> rom_src;
  std::optional<ds::sdl::OffRealtime> startup_off_rt;
  std::optional<ds::sdl::RtBudget> rt_budget;
  ds::sdl::RomReadAhead rom_ahead;
  std::string rom_record;
  std::string steps, map_note;
  double step_at = 0;
  uint64_t frames = 0;
  std::vector<uint16_t> xrun;
  std::vector<uint8_t> seam_w;
  uint32_t panel_h = 0;
};

Core g;

bool exists(const std::string& p) { return access(p.c_str(), R_OK) == 0; }

uint64_t fnv(const uint32_t* p, size_t n, uint64_t h) {
  for (size_t i = 0; i < n; ++i) h = (h ^ p[i]) * kFnvPrime;
  return h;
}

std::string stem_of(const std::string& path) {
  const size_t slash = path.find_last_of('/');
  std::string base = slash == std::string::npos ? path : path.substr(slash + 1);
  const size_t dot = base.find_last_of('.');
  return dot == std::string::npos ? base : base.substr(0, dot);
}

// Each start-up step's cost, for the log (the time to the first frame is the sum).
void step(const char* name) {
  const double now = feather::since_power_on();
  char b[48];
  std::snprintf(b, sizeof b, "%s%s %.0f ms", g.steps.empty() ? "" : ", ", name, (now - g.step_at) * 1000.0);
  g.steps += b;
  g.step_at = now;
}

int fail(char* err, size_t len, const std::string& what) {
  if (err && len) std::snprintf(err, len, "%s", what.c_str());
  return -1;
}

}  // namespace

extern "C" {

void fds_av_info(double* fps, double* sample_rate) {
  *fps = static_cast<double>(ds::ARM9_CLOCK_HZ) / static_cast<double>(ds::CYCLES_PER_FRAME);
  *sample_rate = static_cast<double>(ds::ARM9_CLOCK_HZ) / 2048.0;
}

void fds_init(int realtime) {
  g.realtime = realtime != 0;
  if (g.realtime) {
    ds::latch_worker_sched();  // what the video workers run at
    ds::set_thread_layout(true);
    std::string gov = ds::sdl::cpu_governor();
    std::fprintf(stderr, "feather-ds: %u cores, cpu governor %s%s\n", ds::host_cores(), gov.empty() ? "?" : gov.c_str(),
                 ds::sdl::host_governor_polls() ? " (polls busy%)" : "");
  }
  // Start-up never sleeps, so under a finite RLIMIT_RTTIME it would be killed: an ordinary task
  // until the first frame (rt_budget.h).
  g.startup_off_rt.emplace();
}

int fds_open(const char* rom, const char* bios_dir, const uint8_t* save, size_t save_len, void (*mapped)(void*), void* user, char* err, size_t err_len) {
  const std::string rom_path = rom, bios = bios_dir;
  // The ROM mapped page by page as the game reads it. Preload Off (never Auto): Auto asks
  // fstatfs whether the file is on a network filesystem, and on FAT the first statfs after mount
  // counts the free clusters by reading the whole allocation table: 330 ms on a 16 GB card
  // (RG DS, 2026-12-06). A cartridge is a local card.
  ds::cart::RomSource::set_preload(ds::cart::RomSource::Preload::Off);
  const double map_at = feather::since_power_on();
  std::string map_err;
  g.rom_src = ds::cart::RomSource::map_file(rom_path, map_err);
  const double map_ms = (feather::since_power_on() - map_at) * 1000.0;
  if (mapped) mapped(user);

  g.step_at = feather::since_power_on();
  g.nds = std::make_unique<ds::NDS>();
  ds::NDS& nds = *g.nds;
  step("core");
  {
    const std::string b9 = bios + "/bios9.bin", b7 = bios + "/bios7.bin", fw = bios + "/firmware.bin";
    std::string e;
    if (!nds.load_bios(exists(b9) ? b9 : "", exists(b7) ? b7 : "", exists(fw) ? fw : "", {}, &e)) return fail(err, err_len, "bios: " + e);
    nds.set_wifi_mac_suffix(kWifiMacSuffix);
    if (!nds.bios_native) std::fprintf(stderr, "feather-ds: no BIOS dumps in %s: built-in FreeBIOS, direct boot\n", bios.c_str());
  }
  step("bios");
  nds.reset();
  step("reset");
  nds.io.start_rtc_clock();  // the host's clock, as DSperate does (after reset(), which clears the RTC)
  step("rtc");
  {
    // The ROM's first and last page, timed apart (load_rom reads both; then they are cached).
    const int fd = open(rom_path.c_str(), O_RDONLY | O_CLOEXEC);
    if (fd >= 0) {
      char page[4096];
      if (pread(fd, page, sizeof page, 0) < 0) {}
      step("rom head");
      struct stat st{};
      if (fstat(fd, &st) == 0 && st.st_size > static_cast<off_t>(sizeof page)) {
        if (pread(fd, page, sizeof page, st.st_size - static_cast<off_t>(sizeof page)) < 0) {}
      }
      step("rom tail");
      close(fd);
    }
  }
  // The cart built on the ROM mapped at the start; load_rom itself (zips, the read-into-memory
  // fallback) only when mapping failed.
  const bool rom_ok = g.rom_src ? nds.load_rom_source(std::move(g.rom_src)) : nds.load_rom(rom_path);
  if (!rom_ok) return fail(err, err_len, "cannot read " + rom_path + (nds.rom_error.empty() ? "" : ": " + nds.rom_error));
  step("rom cart");
  nds.gpu3d.renderer().set_aa(false);
  nds.setup_direct_boot();
  step("boot");
  if (save_len && nds.cart) {
    const auto r = nds.cart->load_save(save, save_len);
    std::fprintf(stderr, "feather-ds: save: %zu bytes%s\n", save_len, r.fitted ? "" : " (not the save chip's size)");
  }
  step("save");
  nds.slot2 = std::make_unique<ds::slot2::RumblePak>();
#if DSPERATE_JIT
  if (!ds::jit::attach(nds, true, true)) return fail(err, err_len, "the recompiler could not start");
#endif

  // ROM read-ahead from the last runs' record (rom_ahead.h), kept in the cache folder if there is one.
  if (const char* cache = std::getenv("XDG_CACHE_HOME"); cache && *cache && nds.cart && !nds.cart->source().file_path().empty() && g.realtime) {
    const std::string dir = std::string(cache) + "/rom_reads";
    mkdir(cache, 0755);
    mkdir(dir.c_str(), 0755);
    g.rom_record = dir + "/" + stem_of(rom_path) + ".txt";
    g.rom_ahead.start(nds.cart->source(), ds::sdl::RomReadAhead::load(g.rom_record), kRomAheadCap);
  }
  step("jit");
  char note[48];
  std::snprintf(note, sizeof note, "%.0f ms (first)", map_ms);
  g.map_note = note;
  return 0;
}

void fds_begin(double display_wait_ms, double scaler_ms) {
  char b[48];
  if (display_wait_ms >= 0) {
    std::snprintf(b, sizeof b, ", wait for display %.0f ms", display_wait_ms);
    g.steps += b;
  }
  if (scaler_ms >= 0) {
    std::snprintf(b, sizeof b, ", scaler %.0f ms", scaler_ms);
    g.steps += b;
  }
  std::fprintf(stderr, "feather-ds: start-up rom map %s, %s\n", g.map_note.c_str(), g.steps.c_str());
  g.rt_budget.emplace();
  g.startup_off_rt.reset();  // back to the real-time class, with a nap, where emulation begins
  if (g.realtime) {
    ds::place_current_thread(ds::ThreadRole::Emu);
    ds::place_foreign_threads();
  }
}

void fds_set_input(uint32_t buttons, int touch_x, int touch_y, int touching) {
  g.nds->io.set_buttons(buttons);
  g.nds->io.set_touch(touch_x, touch_y, touching != 0);
}

void fds_set_scale_tables(uint32_t panel_h, const uint16_t* xrun, const uint8_t* seam_w) {
  g.panel_h = panel_h;
  g.xrun.assign(xrun, xrun + ds::SCREEN_W + 1);
  g.seam_w.assign(seam_w, seam_w + ds::SCREEN_W);
}

void fds_set_scale_target(int screen, uint32_t* px, uint32_t pitch_px) {
  ds::gpu::Gpu::ScaleTarget t;
  t.px = px;
  t.pitch = pitch_px;
  t.h = g.panel_h;
  t.xrun = g.xrun.data();
  t.grid = 256;  // no LCD grid
  t.chunky = 0;
  t.blend = 2;  // seams blended in linear light
  t.seam_w = g.seam_w.data();
  g.nds->gpu.set_scale_target(screen, t);
}

void fds_run_frame(void) {
  if (g.frames++ == kReplaceFrame && g.realtime) ds::place_foreign_threads();  // threads started lazily
  g.nds->run_frame();
}

void fds_nap(void) { g.rt_budget->nap(); }

size_t fds_take_audio(int16_t* out, size_t cap_frames) { return g.nds->spu.take(out, cap_frames); }

void fds_drop_audio(void) { g.nds->spu.drain(); }

const uint8_t* fds_sram(size_t* len) {
  *len = 0;
  if (!g.nds->cart || g.nds->cart->sram().empty()) return nullptr;
  *len = g.nds->cart->sram().size();
  return g.nds->cart->sram().data();
}

int fds_sram_dirty(void) { return g.nds->cart && g.nds->cart->sram_dirty(); }

uint32_t fds_sram_writes(void) { return g.nds->cart ? g.nds->cart->sram_writes() : 0; }

void fds_sram_clear(void) {
  if (!g.nds->cart) return;
  g.nds->cart->clear_sram_from_state();
  g.nds->cart->clear_sram_dirty();
}

uint32_t fds_rumble_events(void) {
  return g.nds && g.nds->slot2 ? g.nds->slot2->rumble_events() : 0;
}

uint64_t fds_screens_hash(void) {
  g.nds->gpu.resolve_split3d();
  constexpr size_t n = ds::SCREEN_W * ds::SCREEN_H;
  return fnv(g.nds->gpu.framebuffer(1), n, fnv(g.nds->gpu.framebuffer(0), n, kFnvBasis));
}

uint32_t fds_screens_lit(void) {
  uint32_t lit = 0;
  for (int s = 0; s < 2; ++s)
    for (uint32_t i = 0; i < ds::SCREEN_W * ds::SCREEN_H; ++i) lit += (g.nds->gpu.framebuffer(s)[i] & 0xFFFFFF) != 0;
  return lit;
}

void fds_close(void) {
  g.rom_ahead.stop();
  if (!g.rom_record.empty() && g.nds->cart) ds::sdl::RomReadAhead::save(g.nds->cart->source(), g.rom_record, kRomAheadCap);
}

}  // extern "C"

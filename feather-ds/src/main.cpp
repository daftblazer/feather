// SPDX-License-Identifier: GPL-3.0-or-later
// feather-ds: a .nds file on the cartridge straight into the game, on both panels, with touch,
// sound and battery saves, and nothing else ever on screen. A small frontend over DSperate's core
// library (dsperate_core); the start-up sequence, thread layout, real-time scheduling and ROM
// read-ahead follow DSperate's own SDL frontend (src/frontend/sdl/main.cpp), whose helper headers
// are included from there.
//
//   feather-ds [--frames N] [--no-io] [--bios-dir DIR] ROM.nds
//
// --frames N stops after N frames; --no-io runs without display, sound or input and prints a
// checksum of both screens every 100 frames (for tests).
#include "audio.h"
#include "input.h"
#include "kms.h"
#include "panel_scale.h"
#include "save.h"
#include "timing.h"

#include "core/cpu/jit/jit.h"
#include "core/gpu/gpu_raster.h"
#include "core/host_cores.h"
#include "core/nds.h"
#include "core/safe_file.h"
#include "frontend/sdl/cpu_gov.h"
#include "frontend/sdl/rom_ahead.h"
#include "frontend/sdl/rt_budget.h"

#include <algorithm>
#include <cerrno>
#include <chrono>
#include <cmath>
#include <csignal>
#include <cstdio>
#include <fcntl.h>
#include <cstdlib>
#include <cstring>
#include <future>
#include <memory>
#include <optional>
#include <sched.h>
#include <string>
#include <sys/stat.h>
#include <unistd.h>

namespace {

// Feather's fixed Wi-Fi MAC suffix (the same figure as `net.mac_suffix` in its DSperate
// configuration): a random draw would wait for the kernel's entropy pool at boot (6.4 s once).
constexpr uint32_t kWifiMacSuffix = 4607057 & 0xFFFFFF;
constexpr const char* kBiosDir = "/feather/bios";
// The audio rate trim this device needs, learned by the rate control and kept across runs
// (the same file feather-play keeps): device-specific, not game-specific.
constexpr const char* kTrimFile = "/data/audio-trim";
constexpr double kTrimSettleSecs = 60.0;
constexpr double kTrimKeepDelta = 0.0005;
// What DSperate's frontend sets before any thread exists: real-time round robin, priority 5
// (emu.realtime = rr, emu.rt_priority = 5).
constexpr int kRtPriority = 5;
constexpr uint64_t kRomAheadCap = 96ull << 20;  // DSperate's cap on the read-ahead record
constexpr double kStatsSecs = 10.0;

volatile std::sig_atomic_t g_stop = 0;
void on_signal(int) { g_stop = 1; }

int fail(const std::string& what) {
  std::fprintf(stderr, "feather-ds: %s\n", what.c_str());
  return 1;
}

bool exists(const std::string& p) { return access(p.c_str(), R_OK) == 0; }

double load_trim() {
  if (std::FILE* f = std::fopen(kTrimFile, "r")) {
    double v = 0;
    const int n = std::fscanf(f, "%lf", &v);
    std::fclose(f);
    if (n == 1) return v;
  }
  return 0.0;
}

void keep_trim(double trim) {
  char text[32];
  const int n = std::snprintf(text, sizeof text, "%.6f\n", trim);
  std::string err;
  ds::write_file_atomic(kTrimFile, text, static_cast<size_t>(n), err);
}

uint64_t fnv(const uint32_t* p, size_t n, uint64_t h) {
  for (size_t i = 0; i < n; ++i) h = (h ^ p[i]) * 1099511628211ull;
  return h;
}

struct Args {
  std::string rom, bios_dir = kBiosDir;
  long frames = 0;
  bool no_io = false;
  std::string dump_audio;  // --no-io: the core's sound as raw s16le stereo (for checking it on a PC)
};

bool parse(int argc, char** argv, Args& a) {
  for (int i = 1; i < argc; ++i) {
    const std::string s = argv[i];
    if (s == "--no-io") a.no_io = true;
    else if (s == "--frames" && i + 1 < argc) a.frames = std::atol(argv[++i]);
    else if (s == "--dump-audio" && i + 1 < argc) a.dump_audio = argv[++i];
    else if (s == "--bios-dir" && i + 1 < argc) a.bios_dir = argv[++i];
    else if (!s.empty() && s[0] != '-' && a.rom.empty()) a.rom = s;
    else return false;
  }
  return !a.rom.empty();
}

std::string stem_of(const std::string& path) {
  const size_t slash = path.find_last_of('/');
  std::string base = slash == std::string::npos ? path : path.substr(slash + 1);
  const size_t dot = base.find_last_of('.');
  return dot == std::string::npos ? base : base.substr(0, dot);
}

// The display and input, opened off the main thread while the ROM loads; then the sound, on its
// own thread while the game starts (opening it powers the codec and the speaker amps up, ~0.15 s
// of fixed delays on the RG DS, which the first frame need not wait for).
struct Io {
  feather::Kms kms;
  feather::Audio audio;
  feather::Input input;
  std::string audio_error;
  double audio_rate = 0;
};

std::string open_io(Io& io, feather::FlipReport& flips) {
  if (std::string e = io.kms.open(); !e.empty()) return "display: " + e;
  io.kms.report_flips(&flips);
  io.input.open();
  // The game runs one DS frame per top-panel vblank, so the sound arrives at the DS rate scaled by
  // refresh / 59.8261 Hz; that is the nominal rate and the rate control only learns the clocks' drift.
  const double ds_fps = static_cast<double>(ds::ARM9_CLOCK_HZ) / static_cast<double>(ds::CYCLES_PER_FRAME);
  io.audio_rate = static_cast<double>(ds::ARM9_CLOCK_HZ) / 2048.0 * io.kms.refresh_hz() / ds_fps;
  return {};
}

}  // namespace

int main(int argc, char** argv) {
  Args args;
  if (!parse(argc, argv, args)) return fail("usage: feather-ds [--frames N] [--no-io] [--bios-dir DIR] ROM.nds");
  std::signal(SIGPIPE, SIG_IGN);
  std::signal(SIGTERM, on_signal);
  std::signal(SIGINT, on_signal);
  std::signal(SIGHUP, on_signal);

  // Before any thread exists, so each inherits it (refused quietly without privilege). Not for a
  // test run on a PC.
  if (!args.no_io) {
    sched_param sp{};
    sp.sched_priority = kRtPriority;
    if (sched_setscheduler(0, SCHED_RR, &sp) != 0) std::fprintf(stderr, "feather-ds: real-time scheduling not permitted: %s\n", std::strerror(errno));
    ds::latch_worker_sched();  // what the video workers run at
    ds::set_thread_layout(true);
    std::string gov = ds::sdl::cpu_governor();
    std::fprintf(stderr, "feather-ds: %u cores, cpu governor %s%s\n", ds::host_cores(), gov.empty() ? "?" : gov.c_str(),
                 ds::sdl::host_governor_polls() ? " (polls busy%)" : "");
  }
  // Start-up never sleeps, so under a finite RLIMIT_RTTIME it would be killed: an ordinary task
  // until the first frame (rt_budget.h).
  std::optional<ds::sdl::OffRealtime> startup_off_rt(std::in_place);

  // The ROM mapped page by page as the game reads it. Preload Off (never Auto): Auto asks
  // fstatfs whether the file is on a network filesystem, and on FAT the first statfs after mount
  // counts the free clusters by reading the whole allocation table: 330 ms on a 16 GB card
  // (RG DS, 2026-12-06). A cartridge is a local card.
  ds::cart::RomSource::set_preload(ds::cart::RomSource::Preload::Off);
  const double map_at = feather::since_power_on();
  std::string map_err;
  std::unique_ptr<ds::cart::RomSource> rom_src = ds::cart::RomSource::map_file(args.rom, map_err);
  const double map_ms = (feather::since_power_on() - map_at) * 1000.0;

  feather::FlipReport flips;
  Io io;
  std::future<std::string> io_ready;
  if (!args.no_io) io_ready = std::async(std::launch::async, [&] { return open_io(io, flips); });

  // Each start-up step's cost, for the log (the time to the first frame is the sum).
  double step_at = feather::since_power_on();
  std::string steps;
  auto step = [&](const char* name) {
    const double now = feather::since_power_on();
    char b[48];
    std::snprintf(b, sizeof b, "%s%s %.0f ms", steps.empty() ? "" : ", ", name, (now - step_at) * 1000.0);
    steps += b;
    step_at = now;
  };
  auto nds = std::make_unique<ds::NDS>();
  step("core");
  {
    const std::string b9 = args.bios_dir + "/bios9.bin", b7 = args.bios_dir + "/bios7.bin", fw = args.bios_dir + "/firmware.bin";
    std::string err;
    if (!nds->load_bios(exists(b9) ? b9 : "", exists(b7) ? b7 : "", exists(fw) ? fw : "", {}, &err)) {
      if (io_ready.valid()) io_ready.wait();
      return fail("bios: " + err);
    }
    nds->set_wifi_mac_suffix(kWifiMacSuffix);
    if (!nds->bios_native) std::fprintf(stderr, "feather-ds: no BIOS dumps in %s: built-in FreeBIOS, direct boot\n", args.bios_dir.c_str());
  }
  step("bios");
  nds->reset();
  step("reset");
  nds->io.start_rtc_clock();  // the host's clock, as DSperate does (after reset(), which clears the RTC)
  step("rtc");
  {
    // The ROM's first and last page, timed apart (load_rom reads both; then they are cached).
    const int fd = open(args.rom.c_str(), O_RDONLY | O_CLOEXEC);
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
  const bool rom_ok = rom_src ? nds->load_rom_source(std::move(rom_src)) : nds->load_rom(args.rom);
  if (!rom_ok) {
    if (io_ready.valid()) io_ready.wait();
    return fail("cannot read " + args.rom + (nds->rom_error.empty() ? "" : ": " + nds->rom_error));
  }
  step("rom cart");
  nds->gpu3d.renderer().set_aa(false);
  nds->setup_direct_boot();
  step("boot");

  const std::string sav = feather::sav_path_for(args.rom);
  {
    std::string bytes, err;
    switch (feather::read_save(sav, bytes, err)) {
      case feather::SaveRead::Error: return fail("save: " + err);
      case feather::SaveRead::Missing: break;
      case feather::SaveRead::Ok:
        if (nds->cart) {
          const auto r = nds->cart->load_save(reinterpret_cast<const ds::u8*>(bytes.data()), bytes.size());
          std::fprintf(stderr, "feather-ds: save: %zu bytes from %s%s\n", bytes.size(), sav.c_str(), r.fitted ? "" : " (not the save chip's size)");
        }
        break;
    }
  }
  step("save");
#if DSPERATE_JIT
  if (!ds::jit::attach(*nds, true, true)) return fail("the recompiler could not start");
#endif

  // ROM read-ahead from the last runs' record (rom_ahead.h), kept in the cache folder if there is one.
  ds::sdl::RomReadAhead rom_ahead;
  std::string rom_record;
  if (const char* cache = std::getenv("XDG_CACHE_HOME"); cache && *cache && nds->cart && !nds->cart->source().file_path().empty() && !args.no_io) {
    const std::string dir = std::string(cache) + "/rom_reads";
    mkdir(cache, 0755);
    mkdir(dir.c_str(), 0755);
    rom_record = dir + "/" + stem_of(args.rom) + ".txt";
    rom_ahead.start(nds->cart->source(), ds::sdl::RomReadAhead::load(rom_record), kRomAheadCap);
  }

  step("jit");
  if (io_ready.valid()) {
    const std::string e = io_ready.get();
    step("wait for display");
    if (!e.empty()) { rom_ahead.stop(); return fail(e); }
    if (io.input.devices() == 0) std::fprintf(stderr, "feather-ds: no input devices\n");
  }

  const feather::PanelScale scale;
  step("scaler");
  std::fprintf(stderr, "feather-ds: start-up rom map %.0f ms (first), %s\n", map_ms, steps.c_str());
  ds::sdl::RtBudget rt_budget;
  startup_off_rt.reset();  // back to the real-time class, with a nap, where emulation begins
  if (!args.no_io) {
    ds::place_current_thread(ds::ThreadRole::Emu);
    ds::place_foreign_threads();
  }

  const auto saves_due = [&](feather::SaveTimer& t) { return nds->cart && t.on_frame(nds->cart->sram_dirty(), nds->cart->sram_writes()); };
  const auto write_save = [&]() -> bool {
    if (!nds->cart || nds->cart->sram().empty()) return true;
    std::string err;
    const auto& sram = nds->cart->sram();
    if (!ds::write_file_atomic(sav, sram.data(), sram.size(), err)) {
      std::fprintf(stderr, "feather-ds: save: %s\n", err.c_str());
      return false;
    }
    nds->cart->clear_sram_from_state();
    nds->cart->clear_sram_dirty();
    return true;
  };

  FILE* dump = args.dump_audio.empty() ? nullptr : std::fopen(args.dump_audio.c_str(), "wb");
  feather::SaveTimer save_timer;
  int16_t audio_buf[2048 * 2];
  uint64_t frames = 0, checksum = 1469598103934665603ull, last_shown = 0, distinct = 0;
  double stats_at = feather::since_power_on(), play_start = stats_at, kept_trim = load_trim();
  // The sound, opening on its own thread; the game's sound is dropped until it is open.
  std::future<void> audio_ready;
  if (!args.no_io) audio_ready = std::async(std::launch::async, [&] { io.audio_error = io.audio.open(io.audio_rate, load_trim()); });
  auto audio_on = [&] {
    if (audio_ready.valid()) {
      if (audio_ready.wait_for(std::chrono::seconds(0)) != std::future_status::ready) return false;
      audio_ready.get();
      if (io.audio.is_open()) std::fprintf(stderr, "feather-ds: sound on at %.3fs since power-on\n", feather::since_power_on());
      else std::fprintf(stderr, "feather-ds: no sound: %s\n", io.audio_error.c_str());
    }
    return io.audio.is_open();
  };
  double worst_ms = 0;
  while (!g_stop && (args.frames == 0 || static_cast<long>(frames) < args.frames)) {
    if (frames == 120 && !args.no_io) ds::place_foreign_threads();  // threads started lazily
    const auto t0 = std::chrono::steady_clock::now();
    if (!args.no_io) {
      io.input.poll();
      nds->io.set_buttons(io.input.buttons());
      const feather::TouchPoint tp = io.input.touch();
      nds->io.set_touch(tp.x, tp.y, io.input.touching());
      // Each screen is scaled straight into its panel's buffer while the core renders.
      uint32_t* top = io.kms.top().begin();
      uint32_t* bottom = io.kms.bottom().begin();
      if (!top || !bottom) { std::fprintf(stderr, "feather-ds: the display stopped\n"); break; }
      nds->gpu.set_scale_target(0, scale.target(top, io.kms.top().pitch_px()));
      nds->gpu.set_scale_target(1, scale.target(bottom, io.kms.bottom().pitch_px()));
    }
    nds->run_frame();
    if (!args.no_io) {
      io.kms.top().end();
      io.kms.bottom().end();
    }
    // The sound this frame made.
    size_t n;
    if (audio_on()) {
      while ((n = nds->spu.take(audio_buf, 2048)) != 0) io.audio.push(audio_buf, n);
    } else if (dump) {
      while ((n = nds->spu.take(audio_buf, 2048)) != 0) std::fwrite(audio_buf, 4, n, dump);
    } else {
      nds->spu.drain();
    }
    ++frames;
    if (args.no_io) {
      nds->gpu.resolve_split3d();
      const uint64_t shown = fnv(nds->gpu.framebuffer(1), ds::SCREEN_W * ds::SCREEN_H, fnv(nds->gpu.framebuffer(0), ds::SCREEN_W * ds::SCREEN_H, 1469598103934665603ull));
      checksum = (checksum ^ shown) * 1099511628211ull;
      if (shown != last_shown) ++distinct;
      last_shown = shown;
      if (frames % 100 == 0) {
        uint32_t lit = 0;  // pixels that are not black, both screens
        for (int s = 0; s < 2; ++s)
          for (uint32_t i = 0; i < ds::SCREEN_W * ds::SCREEN_H; ++i) lit += (nds->gpu.framebuffer(s)[i] & 0xFFFFFF) != 0;
        std::printf("frame %llu screens %016llx lit %u\n", static_cast<unsigned long long>(frames), static_cast<unsigned long long>(shown), lit);
      }
    }
    rt_budget.nap();
    if (saves_due(save_timer)) save_timer.written(write_save());
    worst_ms = std::max(worst_ms, std::chrono::duration<double, std::milli>(std::chrono::steady_clock::now() - t0).count());
    if (!args.no_io && feather::since_power_on() - stats_at >= kStatsSecs) {
      const double now = feather::since_power_on();
      stats_at = now;
      std::string audio = "no audio";
      if (audio_on()) {
        const feather::AudioStats s = io.audio.take_stats();
        const double trim = io.audio.trim();
        if (now - play_start >= kTrimSettleSecs && std::abs(trim - kept_trim) > kTrimKeepDelta) {
          keep_trim(trim);
          kept_trim = trim;
        }
        char text[160];
        std::snprintf(text, sizeof text, "underruns %llu, ring %zu..%zu frames, drc %+.3f%% (trim %+.3f%%)", static_cast<unsigned long long>(s.underruns),
                      s.min_fill, s.max_fill, io.audio.drc_offset() * 100.0, trim * 100.0);
        audio = text;
      }
      std::fprintf(stderr, "feather-ds: stats frames %llu, worst frame %.1f ms, %s\n", static_cast<unsigned long long>(frames), worst_ms, audio.c_str());
      worst_ms = 0;
    }
  }

  // The end: the battery save first (it is what must not be lost), then the rest, then out at once.
  if (nds->cart && nds->cart->sram_dirty()) write_save();
  rom_ahead.stop();
  if (!rom_record.empty() && nds->cart) ds::sdl::RomReadAhead::save(nds->cart->source(), rom_record, kRomAheadCap);
  if (audio_ready.valid()) audio_ready.wait();
  io.audio.close();
  if (args.no_io) std::printf("frames %llu checksum %016llx distinct %llu\n", static_cast<unsigned long long>(frames), static_cast<unsigned long long>(checksum), static_cast<unsigned long long>(distinct));
  std::fflush(stdout);
  std::fflush(stderr);
  _exit(0);  // the Kms and NDS destructors have nothing left to save
}

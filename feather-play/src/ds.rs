//! The DS backend: DSperate's core in `libfeather-dscore.so` on two panels, with touch. The
//! start-up sequence, thread layout, real-time scheduling and ROM read-ahead are the core
//! library's (feather-ds/); this is everything on the device side.
//!
//! The game runs one DS frame per top-panel vblank. Each screen is scaled by the core straight
//! into its panel's buffer while it renders.

use crate::dscore::{DsCore, ScaleTables};
use crate::input::{self, Inputs};
use crate::kms::{DS_PANEL, Kms, Layout};
use crate::save::{SaveFile, SaveTimer, save_path};
use crate::stats::FrameStats;
use crate::{Args, sound};
use std::io::Write;
use std::sync::atomic::Ordering;
use std::time::Instant;

/// What DSperate's frontend sets before any thread exists: real-time round robin, priority 5
/// (emu.realtime = rr, emu.rt_priority = 5).
const RT_PRIORITY: i32 = 5;
/// The FNV-1a basis and prime the test checksums use.
const FNV_BASIS: u64 = 1469598103934665603;
const FNV_PRIME: u64 = 1099511628211;
/// Frames between the checksum lines of a headless run.
const LINE_EVERY: u64 = 100;

pub fn run(args: Args) -> Result<(), String> {
    let core = DsCore::load(&args.core)?;
    let device = args.headless.is_none();
    // Before any thread exists, so each inherits it (refused quietly without privilege). Not for
    // a test run on a PC.
    if device {
        let sp = libc::sched_param { sched_priority: RT_PRIORITY };
        // SAFETY: plain scheduler call on this (the only) thread.
        if unsafe { libc::sched_setscheduler(0, libc::SCHED_RR, &sp) } != 0 {
            eprintln!("feather-play: real-time scheduling not permitted: {}", std::io::Error::last_os_error());
        }
    }
    core.init(device);

    let file = SaveFile::at(save_path(&args.rom));
    let save = file.read().map_err(|e| format!("save: cannot read {}: {e}", args.rom.display()))?.unwrap_or_default();

    // The display and input, opened off this thread while the core loads (turning a panel on is
    // mostly waiting for its power-up delays).
    let mut display = None;
    let mut start_display = || {
        if device {
            display = Some(std::thread::spawn(|| Kms::open(Layout::TopBottom).map(|k| (k, Inputs::open()))));
        }
    };
    let opened = core.open(&args.rom, &args.bios_dir, &save, &mut start_display);
    let waited = Instant::now();
    let io = display.map(|d| d.join().map_err(|_| "display thread panicked".to_string()).and_then(|r| r.map_err(|e| format!("display: {e}"))));
    opened?;
    let io = io.transpose()?;
    let display_wait = io.as_ref().map(|_| waited.elapsed().as_secs_f64() * 1000.0);
    let scaled = Instant::now();
    let tables = ScaleTables::new(DS_PANEL.0);
    core.set_scale_tables(DS_PANEL.1, &tables);
    core.begin(display_wait, Some(scaled.elapsed().as_secs_f64() * 1000.0));

    match io {
        Some((kms, pads)) => play(&core, kms, pads, file),
        None => headless(&core, args.headless.unwrap_or(0), args.dump_audio.as_deref()),
    }
}

/// Writes the chip's contents when it is there; true when written (or nothing to write).
fn write_save(core: &DsCore, file: &SaveFile) -> bool {
    let Some(sram) = core.sram() else { return true };
    if let Err(e) = file.write(sram) {
        eprintln!("feather-play: save: {e}");
        return false;
    }
    core.sram_clear();
    true
}

/// The end: the battery save first (it is what must not be lost), then the rest, then out at
/// once: the core's destructors have nothing left to save.
fn finish(core: &DsCore, file: &SaveFile, sound: sound::Sound) -> ! {
    if core.sram_dirty() {
        write_save(core, file);
    }
    core.close();
    drop(sound);
    let _ = std::io::stdout().flush();
    // SAFETY: leaves without running destructors, on purpose (see above).
    unsafe { libc::_exit(0) }
}

fn play(core: &DsCore, mut kms: Kms, mut pads: Inputs, file: SaveFile) -> Result<(), String> {
    let (ds_fps, ds_rate) = core.av_info();
    // The game runs one DS frame per top-panel vblank, so the sound arrives at the DS rate
    // scaled by refresh / 59.8261 Hz; that is the nominal rate and the rate control only learns
    // the clocks' drift.
    let mut sound = sound::Sound::start(ds_rate * kms.refresh_hz() / ds_fps, kms.refresh_hz());
    let mut stats = FrameStats::new();
    let mut timer = SaveTimer::default();
    let mut motor = crate::rumble::Rumble::open();
    let mut pulse = crate::rumble::Pulse::new(core.rumble_events());
    let mut samples = Vec::new();
    while !crate::STOP.load(Ordering::Relaxed) {
        let t0 = Instant::now();
        if pads.poll() {
            break; // power key or lid
        }
        core.set_input(input::ds_buttons(pads.pad()), pads.touch());
        // Each screen is scaled straight into its panel's buffer while the core renders.
        let targets = [0, 1].map(|p| {
            let pitch = kms.pitch_px(p);
            kms.begin(p).map(|b| (b.as_mut_ptr(), pitch))
        });
        let [Some(top), Some(bottom)] = targets else {
            eprintln!("feather-play: the display stopped");
            break;
        };
        // SAFETY: the buffers stay with the core until `end`, below, after the frame ran.
        unsafe {
            core.set_scale_target(0, top.0, top.1);
            core.set_scale_target(1, bottom.0, bottom.1);
        }
        let shown = t0.elapsed();
        core.run_frame();
        let ran = t0.elapsed() - shown;
        let t1 = Instant::now();
        kms.end(0);
        kms.end(1);
        // The sound this frame made.
        match sound.output() {
            Some(out) => {
                core.take_audio(&mut samples);
                out.push(&samples);
                samples.clear();
            }
            None => core.drop_audio(),
        }
        core.nap();
        if let Some(m) = motor.as_mut() {
            m.set(pulse.strength(core.rumble_events(), Instant::now()));
        }
        if timer.on_frame(core.sram_dirty(), core.sram_writes()) {
            timer.written(write_save(core, &file));
        }
        let took = t0.elapsed();
        stats.frame(ran, shown + t1.elapsed(), took, false);
        stats.report(|| sound.stats_line());
    }
    if let Some(m) = motor.as_mut() {
        m.set(0);
    }
    // The panels are left as they are: nothing is shown after the game, and the process ends now.
    std::mem::forget(kms);
    finish(core, &file, sound)
}

/// The test path: no display, sound or input, flat out; prints a checksum of both screens every
/// 100 frames and one for the whole run.
fn headless(core: &DsCore, frames: u64, dump_audio: Option<&std::path::Path>) -> Result<(), String> {
    let mut dump = dump_audio.map(|p| std::fs::File::create(p).map_err(|e| format!("{}: {e}", p.display()))).transpose()?;
    let (mut checksum, mut last, mut distinct) = (FNV_BASIS, 0u64, 0u64);
    let mut samples = Vec::new();
    let mut run = 0;
    while run < frames && !crate::STOP.load(Ordering::Relaxed) {
        core.run_frame();
        match dump.as_mut() {
            Some(f) => {
                core.take_audio(&mut samples);
                let bytes: Vec<u8> = samples.iter().flat_map(|s| s.to_le_bytes()).collect();
                let _ = f.write_all(&bytes);
                samples.clear();
            }
            None => core.drop_audio(),
        }
        run += 1;
        let shown = core.screens_hash();
        checksum = (checksum ^ shown).wrapping_mul(FNV_PRIME);
        if shown != last {
            distinct += 1;
        }
        last = shown;
        if run % LINE_EVERY == 0 {
            println!("frame {run} screens {shown:016x} lit {}", core.screens_lit());
        }
        core.nap();
    }
    println!("frames {run} checksum {checksum:016x} distinct {distinct}");
    core.close();
    let _ = std::io::stdout().flush();
    // SAFETY: leaves without running the core's destructors, as on the device.
    unsafe { libc::_exit(0) }
}

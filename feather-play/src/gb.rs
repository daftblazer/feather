//! The libretro backend (Game Boy, Game Boy Advance): one panel, one retro_run per vblank.

use crate::kms::{Kms, Layout};
use crate::libretro::{self, Core};
use crate::scale::{self, Scaler};
use crate::stats::{CPUFREQ, FrameStats};
use crate::{Args, input, pixfmt, save, since_power_on, sound};
use std::sync::atomic::Ordering;
use std::time::{Duration, Instant};

/// How often the battery RAM is compared with what is on disk.
const SAVE_CHECK_FRAMES: u64 = 60;

pub fn run(args: Args) -> Result<(), String> {
    // Turning the panel on is mostly waiting (its power-up delays), so it overlaps the core load.
    let display = args.headless.is_none().then(|| std::thread::spawn(|| Kms::open(Layout::One)));
    let mut core = Core::load(&args.core)?;
    let av = core.load_game(&args.rom)?;
    let mut save = core.save_ram().map(|ram| save::SaveFile::open(save::save_path(&args.rom), ram));
    match args.headless {
        Some(frames) => headless(&mut core, frames, args.dump.as_deref()),
        None => {
            let t_core = since_power_on();
            let video = display.unwrap().join().map_err(|_| "display thread panicked".to_string())?;
            let video = video.map_err(|e| format!("no display: {e}"))?;
            eprintln!("feather-play: core loaded at {t_core:.2}s, display open at {:.2}s (since power-on)", since_power_on());
            play(&mut core, &av, &mut save, video)
        }
    }
}

/// Writes the battery RAM if it changed.
fn sync_save(core: &mut Core, save: &mut Option<save::SaveFile>) {
    if let (Some(s), Some(ram)) = (save.as_mut(), core.save_ram()) {
        if let Err(e) = s.sync(ram) {
            eprintln!("feather-play: cannot write the save: {e}");
        }
    }
}

/// The lowest CPU clock while a game runs. schedutil alone reads frame-paced work (a few ms,
/// then a wait for vblank) as light load and sat at 600-816 MHz, so mGBA missed frames and the
/// sound ran dry. Measured with mGBA on the device (whole-device draw, 10 s windows): full clock
/// 2.0 W; fixed 1.416 GHz 1.59 W; fixed 1.104 GHz 1.43 W; schedutil with this floor 1.36 W; all
/// with no late frames.
const PLAY_MIN_KHZ: &str = "1104000";

/// The boot runs at the full clock (the kernel's default governor); the game runs on schedutil
/// above PLAY_MIN_KHZ.
fn play_clock() {
    let r = std::fs::write(format!("{CPUFREQ}/scaling_governor"), "schedutil").and_then(|_| std::fs::write(format!("{CPUFREQ}/scaling_min_freq"), PLAY_MIN_KHZ));
    if let Err(e) = r {
        eprintln!("feather-play: clock setting failed: {e}");
    }
}

/// Puts the core's frames on the panel at their final size.
struct Screen {
    scaler: Option<Scaler>,
}

impl Screen {
    /// Shows `frame`, unless the previous flip has not happened yet (then the frame is dropped:
    /// the emulator never waits for video).
    fn present(&mut self, kms: &mut Kms, frame: &libretro::Frame) {
        let game = (frame.w, frame.h);
        if self.scaler.as_ref().is_none_or(|s| s.game() != game) {
            // A new picture size: new tables, and no stale borders from the old picture.
            self.scaler = Some(Scaler::new(game, scale::target_rect(game, kms.size(0))));
            kms.clear(0);
        }
        let pitch = kms.pitch_px(0);
        let Some(buf) = kms.try_begin(0) else { return };
        if let Some(s) = self.scaler.as_mut() {
            s.scale(frame.fmt, &frame.data, buf, pitch);
        }
        kms.end(0);
    }
}

fn play(core: &mut Core, av: &libretro::AvInfo, save: &mut Option<save::SaveFile>, mut video: Kms) -> Result<(), String> {
    let mut pads = input::Inputs::open();
    let mut motor = crate::rumble::Rumble::open();
    let refresh = video.refresh_hz();
    // One retro_run per vblank runs the core at the panel's rate, not its own, so it also makes
    // its audio that much faster (GB: 60.024 / 59.728 = +0.5 %, as much as DRC can move). Feed
    // that rate as nominal and DRC is left with only the clocks' drift.
    let mut sound = sound::Sound::start(av.sample_rate * refresh / av.fps, refresh);
    eprintln!("feather-play: panel {refresh:.3} Hz, core {:.3} fps, audio {:.0} Hz", av.fps, av.sample_rate);
    // The display sets the pace: one retro_run per vblank. Only when no flip is pending (a
    // duplicate frame) does the clock stand in.
    let period = Duration::from_secs_f64(1.0 / refresh);
    let mut next = Instant::now();
    play_clock();
    let mut stats = FrameStats::new();
    let mut screen = Screen { scaler: None };
    let mut samples = Vec::new();
    for n in 1u64.. {
        if !video.wait_flip(0, 100) {
            next += period;
            let now = Instant::now();
            if next < now {
                next = now;
            }
            std::thread::sleep(next - now);
        }
        let t = Instant::now();
        if pads.poll() || crate::STOP.load(Ordering::Relaxed) {
            sync_save(core, save);
            return Ok(()); // the motor stops when `motor` drops
        }
        libretro::set_pad(pads.pad());
        core.run();
        if let Some(m) = motor.as_mut() {
            m.set(libretro::rumble_strength());
        }
        let ran = t.elapsed();
        libretro::take_audio(&mut samples);
        if let Some(out) = sound.output() {
            out.push(&samples);
        }
        samples.clear();
        if libretro::with_frame(|f| std::mem::take(&mut f.fresh)) {
            libretro::with_frame(|f| screen.present(&mut video, f));
        }
        let took = t.elapsed();
        stats.frame(ran, took - ran, took, took > period);
        if n == 1 {
            let up = std::fs::read_to_string("/proc/uptime").ok().and_then(|u| u.split(' ').next()?.parse::<f64>().ok());
            eprintln!("feather-play: first frame {:.2}s after kernel start, {:.2}s after power-on", up.unwrap_or(0.0), since_power_on());
        }
        if n % SAVE_CHECK_FRAMES == 0 {
            sync_save(core, save);
        }
        stats.report(|| sound.stats_line());
    }
    Ok(())
}

fn headless(core: &mut Core, frames: u64, dump: Option<&std::path::Path>) -> Result<(), String> {
    let (mut samples, mut audio_frames) = (Vec::new(), 0u64);
    let start = Instant::now();
    for _ in 0..frames {
        core.run();
        libretro::take_audio(&mut samples);
        audio_frames += samples.len() as u64 / 2;
        samples.clear();
    }
    let secs = start.elapsed().as_secs_f64();
    println!("frames {frames}, audio samples {audio_frames}, {:.1} fps", frames as f64 / secs);
    // What the panel path would spend scaling this game's frame to the 640x480 screen.
    libretro::with_frame(|f| {
        if f.w == 0 {
            return;
        }
        let target = scale::target_rect((f.w, f.h), (640, 480));
        let mut scaler = Scaler::new((f.w, f.h), target);
        let mut screen = vec![0u32; 640 * 480];
        let runs = 200;
        let t = Instant::now();
        for _ in 0..runs {
            scaler.scale(f.fmt, &f.data, &mut screen, 640);
        }
        let ms = t.elapsed().as_secs_f64() * 1000.0 / runs as f64;
        println!("scaler {}x{} -> {}x{}: {ms:.3} ms/frame", f.w, f.h, target.w, target.h);
    });
    if let Some(path) = dump {
        libretro::with_frame(|f| write_ppm(path, f)).map_err(|e| format!("{}: {e}", path.display()))?;
    }
    Ok(())
}

fn write_ppm(path: &std::path::Path, f: &libretro::Frame) -> std::io::Result<()> {
    let bpp = f.fmt.bytes();
    let mut out = format!("P6\n{} {}\n255\n", f.w, f.h).into_bytes();
    for px in f.data.chunks_exact(bpp) {
        out.extend_from_slice(&pixfmt::rgb(f.fmt, px));
    }
    std::fs::write(path, out)
}

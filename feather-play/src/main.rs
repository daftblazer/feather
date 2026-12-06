//! feather-play: a minimal libretro frontend for the Feather handheld.
//!
//!     feather-play <core.so> <rom> [--headless FRAMES --dump out.ppm]
//!
//! On the device: KMS video, ALSA sound, evdev input; the power key saves and exits 0.
//! With --headless nothing but the core runs, flat out (the PC test path).

mod audio;
mod input;
mod kms;
mod libretro;
mod pixfmt;
mod save;
mod scale;

use libretro::Core;
use std::path::PathBuf;
use std::time::{Duration, Instant};

/// How often the battery RAM is compared with what is on disk.
const SAVE_CHECK_FRAMES: u64 = 60;

struct Args {
    core: PathBuf,
    rom: PathBuf,
    headless: Option<u64>,
    dump: Option<PathBuf>,
}

fn parse_args() -> Result<Args, String> {
    let mut pos = Vec::new();
    let (mut headless, mut dump) = (None, None);
    let mut it = std::env::args().skip(1);
    while let Some(a) = it.next() {
        match a.as_str() {
            "--headless" => headless = Some(it.next().and_then(|v| v.parse().ok()).ok_or("--headless needs a frame count")?),
            "--dump" => dump = Some(PathBuf::from(it.next().ok_or("--dump needs a file")?)),
            _ => pos.push(PathBuf::from(a)),
        }
    }
    let [core, rom] = <[PathBuf; 2]>::try_from(pos).map_err(|_| "usage: feather-play <core.so> <rom> [--headless FRAMES --dump out.ppm]")?;
    Ok(Args { core, rom, headless, dump })
}

fn main() {
    eprintln!("feather-play: started at {:.2}s since power-on", since_power_on());
    let args = match parse_args() {
        Ok(a) => a,
        Err(e) => {
            eprintln!("{e}");
            std::process::exit(2);
        }
    };
    if let Err(e) = run(args) {
        eprintln!("feather-play: {e}");
        std::process::exit(1);
    }
}

fn run(args: Args) -> Result<(), String> {
    // Turning the panel on is mostly waiting (its power-up delays), so it overlaps the core load.
    let display = args.headless.is_none().then(|| std::thread::spawn(kms::Kms::open));
    let mut core = Core::load(&args.core)?;
    let av = core.load_game(&args.rom)?;
    let mut save = core
        .save_ram()
        .map(|ram| save::SaveFile::open(save::save_path(&args.rom), ram));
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

/// Seconds since the SoC's generic timer started at power-on (0 off aarch64).
fn since_power_on() -> f64 {
    #[cfg(target_arch = "aarch64")]
    {
        let (cnt, frq): (u64, u64);
        // SAFETY: side-effect-free reads of the virtual counter and its frequency (EL0 access is on).
        unsafe {
            std::arch::asm!("isb", "mrs {0}, cntvct_el0", out(reg) cnt);
            std::arch::asm!("mrs {0}, cntfrq_el0", out(reg) frq);
        }
        if frq > 0 {
            return cnt as f64 / frq as f64;
        }
    }
    0.0
}

/// The CPU's governor, current clock and the time spent at each clock so far, for the log.
fn cpu_state() -> String {
    let rd = |f: &str| std::fs::read_to_string(format!("{CPUFREQ}/{f}")).map(|s| s.trim().replace('\n', " ")).unwrap_or_else(|_| "?".into());
    format!("{} {} kHz, time_in_state [{}]; {}", rd("scaling_governor"), rd("scaling_cur_freq"), rd("stats/time_in_state"), battery())
}

/// Battery draw from the PMIC's fuel gauge (the RK817 reports current_avg/voltage_avg, in uA and
/// uV), for the log.
fn battery() -> String {
    let Ok(dir) = std::fs::read_dir("/sys/class/power_supply") else { return "battery ?".into() };
    for e in dir.flatten() {
        let rd = |f: &str| std::fs::read_to_string(e.path().join(f)).ok().and_then(|s| s.trim().parse::<f64>().ok());
        if let (Some(i), Some(v)) = (rd("current_avg").or(rd("current_now")), rd("voltage_avg").or(rd("voltage_now"))) {
            let status = std::fs::read_to_string(e.path().join("status")).unwrap_or_default();
            return format!("battery {:.0} mA at {:.2} V = {:.2} W ({})", i / 1000.0, v / 1e6, (i / 1e6 * v / 1e6).abs(), status.trim());
        }
    }
    "battery ?".into()
}

const CPUFREQ: &str = "/sys/devices/system/cpu/cpufreq/policy0";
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

/// Seconds between the statistics lines in the log.
const STATS_SECS: f64 = 10.0;
/// The audio rate trim this device's clocks need (learned by DRC), kept on the settings partition
/// so the next game starts without the pops of relearning it. Device-specific, not game-specific.
const TRIM_FILE: &str = "/data/audio-trim";
/// Kept once it has settled (after this long), and again when it moves by more than `TRIM_KEEP_DELTA`.
const TRIM_SETTLE_SECS: f64 = 60.0;
const TRIM_KEEP_DELTA: f64 = 0.0005;

fn load_trim() -> f64 {
    std::fs::read_to_string(TRIM_FILE).ok().and_then(|s| s.trim().parse().ok()).unwrap_or(0.0)
}

fn keep_trim(trim: f64) {
    let tmp = format!("{TRIM_FILE}.tmp");
    if std::fs::write(&tmp, format!("{trim:.6}\n")).is_ok() {
        let _ = std::fs::rename(&tmp, TRIM_FILE);
    }
}

fn play(core: &mut Core, av: &libretro::AvInfo, save: &mut Option<save::SaveFile>, mut video: kms::Kms) -> Result<(), String> {
    let mut pads = input::Inputs::open();
    let refresh = video.refresh_hz();
    // One retro_run per vblank runs the core at the panel's rate, not its own, so it also makes
    // its audio that much faster (GB: 60.024 / 59.728 = +0.5 %, as much as DRC can move). Feed
    // that rate as nominal and DRC is left with only the clocks' drift.
    let audio_rate = av.sample_rate * refresh / av.fps;
    let mut kept_trim = load_trim();
    // Opening the sound powers the codec and the speaker amps up (~0.15 s of fixed delays on the
    // RG DS): on its own thread, so the first frame does not wait. The game's sound is dropped
    // until it is open.
    let mut opening = Some(std::thread::spawn(move || audio::Audio::open(audio_rate, kept_trim)));
    let mut sound: Option<audio::Audio> = None;
    eprintln!("feather-play: panel {refresh:.3} Hz, core {:.3} fps, audio {:.0} Hz", av.fps, av.sample_rate);
    // The display sets the pace: one retro_run per vblank. Only when no flip is pending (a
    // duplicate frame) does the clock stand in.
    let period = Duration::from_secs_f64(1.0 / refresh);
    let mut next = Instant::now();
    let play_started = next;
    let (mut frames, mut worst) = (0u64, Duration::ZERO);
    play_clock();
    // For the log: the core's and the display path's time per frame, frames over budget.
    let (mut run_sum, mut run_max, mut show_max, mut late) = (Duration::ZERO, Duration::ZERO, Duration::ZERO, 0u32);
    let mut stats_at = Instant::now();
    let mut samples = Vec::new();
    for n in 1u64.. {
        if !video.wait_flip(100) {
            next += period;
            let now = Instant::now();
            if next < now {
                next = now;
            }
            std::thread::sleep(next - now);
        }
        let t = Instant::now();
        if pads.poll() {
            sync_save(core, save);
            return Ok(());
        }
        libretro::set_pad(pads.pad());
        core.run();
        let ran = t.elapsed();
        run_sum += ran;
        run_max = run_max.max(ran);
        libretro::take_audio(&mut samples);
        if opening.as_ref().is_some_and(|t| t.is_finished()) {
            match opening.take().unwrap().join() {
                Ok(Ok(a)) => {
                    eprintln!("feather-play: sound on at {:.2}s since power-on", since_power_on());
                    sound = Some(a);
                }
                Ok(Err(e)) => eprintln!("feather-play: no sound: {e}"),
                Err(_) => eprintln!("feather-play: no sound: the opening thread panicked"),
            }
        }
        if let Some(s) = sound.as_mut() {
            s.push(&samples);
        }
        samples.clear();
        if libretro::with_frame(|f| std::mem::take(&mut f.fresh)) {
            if let Err(e) = libretro::with_frame(|f| video.present(f)) {
                return Err(format!("video: {e}"));
            }
        }
        let took = t.elapsed();
        show_max = show_max.max(took - ran);
        if took > period {
            late += 1;
        }
        worst = worst.max(took);
        frames += 1;
        if n == 1 {
            let up = std::fs::read_to_string("/proc/uptime").ok().and_then(|u| u.split(' ').next()?.parse::<f64>().ok());
            eprintln!("feather-play: first frame {:.2}s after kernel start, {:.2}s after power-on", up.unwrap_or(0.0), since_power_on());
            // feather-init keeps the screens at level 0 until there is a game frame to show.
            for (name, level) in std::env::var("FEATHER_BACKLIGHTS").unwrap_or_default().split(',').filter_map(|e| e.split_once('=')) {
                let _ = std::fs::write(format!("/sys/class/backlight/{name}/brightness"), level);
            }
        }
        if n % SAVE_CHECK_FRAMES == 0 {
            sync_save(core, save);
        }
        if stats_at.elapsed().as_secs_f64() >= STATS_SECS {
            stats_at = Instant::now();
            let audio = match sound.as_mut() {
                Some(s) => {
                    let a = s.take_stats();
                    let trim = s.trim();
                    if play_started.elapsed().as_secs_f64() >= TRIM_SETTLE_SECS && (trim - kept_trim).abs() > TRIM_KEEP_DELTA {
                        keep_trim(trim);
                        kept_trim = trim;
                    }
                    format!(
                        "underruns {}, ring {}..{} frames, drc {:+.3}% (trim {:+.3}%)",
                        a.underruns,
                        a.min_fill,
                        a.max_fill,
                        (s.step / (audio_rate / 48_000.0) - 1.0) * 100.0,
                        trim * 100.0
                    )
                }
                None => "no audio".into(),
            };
            eprintln!("feather-play: stats frames {frames}, worst frame {:.1} ms, {audio}", worst.as_secs_f64() * 1000.0);
            eprintln!(
                "feather-play: core avg {:.2} ms, max {:.2} ms; display max {:.2} ms; late {late}; cpu {}",
                run_sum.as_secs_f64() * 1000.0 / frames.max(1) as f64,
                run_max.as_secs_f64() * 1000.0,
                show_max.as_secs_f64() * 1000.0,
                cpu_state()
            );
            frames = 0;
            worst = Duration::ZERO;
            (run_sum, run_max, show_max, late) = (Duration::ZERO, Duration::ZERO, Duration::ZERO, 0);
        }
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
        let mut scaler = scale::Scaler::new((f.w, f.h), target);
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

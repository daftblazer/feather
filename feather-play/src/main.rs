//! feather-play: the game player of the Feather handheld, one program for every game system.
//!
//!     feather-play <core.so> <rom> [--headless FRAMES [--dump out.ppm] [--dump-audio out.raw]] [--bios-dir DIR]
//!
//! The core is a libretro core (Game Boy, Game Boy Advance: one panel) or Feather's DS core,
//! `libfeather-dscore.so` (two panels). On the device: KMS video, ALSA sound, evdev input; the
//! power key, the lid and SIGTERM save and exit 0. With --headless nothing but the core runs,
//! flat out (the PC test path).

mod audio;
mod dscore;
mod ds;
mod gb;
mod input;
mod kms;
mod libretro;
mod pixfmt;
mod rumble;
mod save;
mod scale;
mod sound;
mod stats;

use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};

/// Where the BIOS dumps of a DS game are (the card's own files are the cartridge's business).
const BIOS_DIR: &str = "/feather/bios";

pub struct Args {
    pub core: PathBuf,
    pub rom: PathBuf,
    pub headless: Option<u64>,
    /// --headless, libretro: the last frame as a PPM.
    pub dump: Option<PathBuf>,
    /// --headless, DS: the core's sound as raw s16le stereo.
    pub dump_audio: Option<PathBuf>,
    pub bios_dir: PathBuf,
}

const USAGE: &str = "usage: feather-play <core.so> <rom> [--headless FRAMES [--dump out.ppm] [--dump-audio out.raw]] [--bios-dir DIR]";

fn parse_args() -> Result<Args, String> {
    let mut pos = Vec::new();
    let (mut headless, mut dump, mut dump_audio) = (None, None, None);
    let mut bios_dir = PathBuf::from(BIOS_DIR);
    let mut it = std::env::args().skip(1);
    while let Some(a) = it.next() {
        match a.as_str() {
            "--headless" => headless = Some(it.next().and_then(|v| v.parse().ok()).ok_or("--headless needs a frame count")?),
            "--dump" => dump = Some(PathBuf::from(it.next().ok_or("--dump needs a file")?)),
            "--dump-audio" => dump_audio = Some(PathBuf::from(it.next().ok_or("--dump-audio needs a file")?)),
            "--bios-dir" => bios_dir = PathBuf::from(it.next().ok_or("--bios-dir needs a folder")?),
            _ => pos.push(PathBuf::from(a)),
        }
    }
    let [core, rom] = <[PathBuf; 2]>::try_from(pos).map_err(|_| USAGE)?;
    Ok(Args { core, rom, headless, dump, dump_audio, bios_dir })
}

/// Set by SIGTERM, SIGINT and SIGHUP: the player saves the game and exits 0, like the power key.
pub static STOP: AtomicBool = AtomicBool::new(false);

extern "C" fn on_signal(_: libc::c_int) {
    STOP.store(true, Ordering::Relaxed);
}

fn install_signals() {
    // SAFETY: a handler that only sets an atomic flag.
    unsafe {
        libc::signal(libc::SIGPIPE, libc::SIG_IGN);
        for sig in [libc::SIGTERM, libc::SIGINT, libc::SIGHUP] {
            libc::signal(sig, on_signal as extern "C" fn(libc::c_int) as libc::sighandler_t);
        }
    }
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
    install_signals();
    let result = if dscore::is_ds_core(&args.core) { ds::run(args) } else { gb::run(args) };
    if let Err(e) = result {
        eprintln!("feather-play: {e}");
        std::process::exit(1);
    }
}

/// Seconds since the SoC's generic timer started at power-on (0 off aarch64).
pub fn since_power_on() -> f64 {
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

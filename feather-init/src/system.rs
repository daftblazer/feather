//! System keys and settings that work for any game: the volume keys, MODE (F) + volume for the
//! screen brightness, and a small settings file on the FEATHERDATA partition (/data) that keeps
//! both across power-offs. Without that partition everything works, it is just not remembered.
//! Also the FEATHER partition (FAT, /feather): the one any PC can open, with the bios folder
//! and the boot log.

use crate::input::{Event, Inputs};
use alsa::mixer::Mixer;
use std::ffi::CString;
use std::sync::Mutex;
use std::time::{Duration, Instant};

const DATA_DIR: &str = "/data";
pub const SHARE_DIR: &str = "/feather";
const SETTINGS: &str = "/data/settings";
const KEY_VOL_DOWN: &str = "VOL-";
const KEY_VOL_UP: &str = "VOL+";
const KEY_MODE: &str = "MODE";

pub const VOLUME_STEPS: u32 = 16;
pub const BRIGHTNESS_STEPS: u32 = 10;
/// The screen never goes darker than the first step (10 %).
const BRIGHTNESS_MIN_STEP: u32 = 1;
const DEFAULT_VOLUME: u32 = 13; // about 80 %, what the player used to set
const DEFAULT_BRIGHTNESS: u32 = BRIGHTNESS_STEPS;
/// Holding a key: first repeat after the delay, then at the interval.
const REPEAT_DELAY: Duration = Duration::from_millis(400);
const REPEAT_EVERY: Duration = Duration::from_millis(120);
/// The settings file is written at most this often.
const WRITE_EVERY: Duration = Duration::from_secs(1);

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Settings {
    /// 0..=VOLUME_STEPS
    pub volume: u32,
    /// BRIGHTNESS_MIN_STEP..=BRIGHTNESS_STEPS
    pub brightness: u32,
}

impl Default for Settings {
    fn default() -> Settings {
        Settings { volume: DEFAULT_VOLUME, brightness: DEFAULT_BRIGHTNESS }
    }
}

impl Settings {
    /// `key=value` lines; unknown keys and bad values are ignored, values are clamped.
    pub fn parse(text: &str) -> Settings {
        let mut s = Settings::default();
        for line in text.lines() {
            let Some((k, v)) = line.split_once('=') else { continue };
            let Ok(v) = v.trim().parse::<u32>() else { continue };
            match k.trim() {
                "volume" => s.volume = v.min(VOLUME_STEPS),
                "brightness" => s.brightness = v.clamp(BRIGHTNESS_MIN_STEP, BRIGHTNESS_STEPS),
                _ => {}
            }
        }
        s
    }

    pub fn serialize(&self) -> String {
        format!("volume={}\nbrightness={}\n", self.volume, self.brightness)
    }

    fn step(&mut self, action: Action) {
        let bump = |v: u32, d: i32, lo: u32, hi: u32| (v as i32 + d).clamp(lo as i32, hi as i32) as u32;
        match action {
            Action::Volume(d) => self.volume = bump(self.volume, d, 0, VOLUME_STEPS),
            Action::Brightness(d) => self.brightness = bump(self.brightness, d, BRIGHTNESS_MIN_STEP, BRIGHTNESS_STEPS),
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Action {
    Volume(i32),
    Brightness(i32),
}

/// Turns key events into actions, with repeat while a volume key is held.
#[derive(Default)]
pub struct Keys {
    mode: bool,
    /// The held volume key's direction and when it repeats next.
    held: Option<(i32, Instant)>,
}

impl Keys {
    fn action(&self, dir: i32) -> Action {
        if self.mode { Action::Brightness(dir) } else { Action::Volume(dir) }
    }

    pub fn event(&mut self, name: &str, down: bool, now: Instant) -> Option<Action> {
        let dir = match name {
            KEY_MODE => {
                self.mode = down;
                return None;
            }
            KEY_VOL_UP => 1,
            KEY_VOL_DOWN => -1,
            _ => return None,
        };
        if !down {
            if self.held.is_some_and(|(d, _)| d == dir) {
                self.held = None;
            }
            return None;
        }
        self.held = Some((dir, now + REPEAT_DELAY));
        Some(self.action(dir))
    }

    pub fn repeat(&mut self, now: Instant) -> Option<Action> {
        let (dir, at) = self.held?;
        if now < at {
            return None;
        }
        self.held = Some((dir, now + REPEAT_EVERY));
        Some(self.action(dir))
    }
}

/// The control value of a volume step: `step` of `steps` over the control's range.
pub fn scale_step(step: u32, steps: u32, lo: i64, hi: i64) -> i64 {
    lo + (hi - lo) * step as i64 / steps as i64
}

/// Attenuation of the quietest audible step; the top step is 0 dB.
const VOLUME_FLOOR_MILLIBEL: i64 = -4800;

/// The level of a volume step in millibels: even steps from the floor (step 1) to 0 dB (top).
pub fn volume_millibel(step: u32) -> i64 {
    let s = step.clamp(1, VOLUME_STEPS) as i64;
    VOLUME_FLOOR_MILLIBEL * (VOLUME_STEPS as i64 - s) / (VOLUME_STEPS as i64 - 1)
}

/// The backlight value of a brightness step; never 0.
pub fn backlight_value(step: u32, max: u64) -> u64 {
    (max * step as u64 / BRIGHTNESS_STEPS as u64).max(1)
}

struct Store {
    settings: Settings,
    dirty: bool,
    written: Instant,
    persist: bool,
}

static STORE: Mutex<Option<Store>> = Mutex::new(None);

fn with_store<R>(f: impl FnOnce(&mut Store) -> R) -> Option<R> {
    STORE.lock().unwrap_or_else(|e| e.into_inner()).as_mut().map(f)
}

fn apply_volume(step: u32) {
    let Ok(mixer) = Mixer::new(&crate::sound::Card::detect().hw(), false) else { return };
    let mut any = false;
    for pass in 0..2 {
        for elem in mixer.iter() {
            let Some(se) = alsa::mixer::Selem::new(elem) else { continue };
            let master = se.get_id().get_name().ok() == Some("Master");
            // Master only; when the codec has none, every volume control.
            if !se.has_playback_volume() || (pass == 0 && !master) {
                continue;
            }
            // Even decibel steps over the audible part of the range (the raw range reaches about
            // -95 dB, so raw-linear steps leave the bottom third silent); step 0 is the minimum.
            let (lo, hi) = se.get_playback_volume_range();
            let set_db = step > 0
                && se
                    .set_playback_db_all(alsa::mixer::MilliBel(volume_millibel(step)), alsa::Round::Floor)
                    .is_ok();
            if !set_db {
                let _ = se.set_playback_volume_all(scale_step(step, VOLUME_STEPS, lo, hi));
            }
            any = true;
        }
        if any {
            break;
        }
    }
}

/// The backlights under /sys/class/backlight.
pub fn backlight_names() -> Vec<String> {
    std::fs::read_dir("/sys/class/backlight")
        .into_iter()
        .flatten()
        .flatten()
        .map(|e| e.file_name().to_string_lossy().into_owned())
        .collect()
}

/// Each backlight with its level for a brightness step.
fn backlight_levels(step: u32) -> Vec<(String, u64)> {
    backlight_names()
        .into_iter()
        .filter_map(|n| {
            let max: u64 = std::fs::read_to_string(format!("/sys/class/backlight/{n}/max_brightness")).ok()?.trim().parse().ok()?;
            (max > 0).then(|| (n, backlight_value(step, max)))
        })
        .collect()
}

fn apply_brightness(step: u32) {
    for (n, level) in backlight_levels(step) {
        let _ = std::fs::write(format!("/sys/class/backlight/{n}/brightness"), level.to_string());
    }
}

fn brightness_step() -> u32 {
    with_store(|s| s.settings.brightness).unwrap_or(Settings::default().brightness)
}

/// The screens lit at the set brightness (wake() left them at level 0).
pub fn light_screens() {
    apply_brightness(brightness_step());
}

/// For the player's FEATHER_BACKLIGHTS: "name=level,..." to set with its first frame.
pub fn backlight_env() -> String {
    backlight_levels(brightness_step()).iter().map(|(n, l)| format!("{n}={l}")).collect::<Vec<_>>().join(",")
}

/// Mounts the settings partition (the second partition of the system card) at /data.
fn mount_data() -> bool {
    let disk = crate::cart::root_disk();
    let sep = if disk.ends_with(|c: char| c.is_ascii_digit()) { "p" } else { "" };
    let dev = format!("/dev/{disk}{sep}2");
    if !std::path::Path::new(&dev).exists() {
        return false;
    }
    let (src, dst, ty) = (CString::new(dev).unwrap(), CString::new(DATA_DIR).unwrap(), CString::new("ext4").unwrap());
    unsafe { libc::mount(src.as_ptr(), dst.as_ptr(), ty.as_ptr(), libc::MS_NOATIME, std::ptr::null()) == 0 }
}

/// tmp file, fsync, rename: the settings are either the old or the new ones after a power cut.
fn write_settings(s: &Settings) -> std::io::Result<()> {
    use std::io::Write;
    let tmp = format!("{SETTINGS}.tmp");
    let mut f = std::fs::File::create(&tmp)?;
    f.write_all(s.serialize().as_bytes())?;
    f.sync_all()?;
    std::fs::rename(&tmp, SETTINGS)?;
    if let Ok(d) = std::fs::File::open(DATA_DIR) {
        let _ = d.sync_all();
    }
    Ok(())
}

fn flush(force: bool) {
    with_store(|st| {
        if st.persist && st.dirty && (force || st.written.elapsed() >= WRITE_EVERY) {
            match write_settings(&st.settings) {
                Ok(()) => {
                    st.dirty = false;
                    st.written = Instant::now();
                }
                Err(e) => crate::log(&format!("feather-init: cannot save settings: {e}")),
            }
        }
    });
}

static PERSIST: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

/// Whether /data is mounted (settings and the boot log live there).
pub fn persistent() -> bool {
    PERSIST.load(std::sync::atomic::Ordering::Relaxed)
}

static SHARE: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

/// Whether the FEATHER partition is mounted at /feather.
pub fn share_mounted() -> bool {
    SHARE.load(std::sync::atomic::Ordering::Relaxed)
}

/// Mounts the FEATHER partition (third partition of the system card, FAT) at /feather.
fn mount_share() -> bool {
    let disk = crate::cart::root_disk();
    let sep = if disk.ends_with(|c: char| c.is_ascii_digit()) { "p" } else { "" };
    let dev = format!("/dev/{disk}{sep}3");
    if !std::path::Path::new(&dev).exists() {
        return false;
    }
    let (src, dst) = (CString::new(dev).unwrap(), CString::new(SHARE_DIR).unwrap());
    let (ty, opts) = (CString::new("vfat").unwrap(), CString::new("utf8").unwrap());
    unsafe { libc::mount(src.as_ptr(), dst.as_ptr(), ty.as_ptr(), libc::MS_NOATIME, opts.as_ptr() as *const libc::c_void) == 0 }
}

/// Mounts /data, applies the saved volume and brightness and starts the system-key thread.
pub fn start() {
    let t = crate::uptime();
    let share = mount_share();
    SHARE.store(share, std::sync::atomic::Ordering::Relaxed);
    if !share {
        crate::log("feather-init: no FEATHER partition (bios folder and log unavailable)");
    }
    let t_share = crate::uptime();
    let persist = mount_data();
    crate::log(&format!("feather-init: FEATHER mounted in {:.0} ms, FEATHERDATA in {:.0} ms", (t_share - t) * 1000.0, (crate::uptime() - t_share) * 1000.0));
    PERSIST.store(persist, std::sync::atomic::Ordering::Relaxed);
    let settings = if persist { Settings::parse(&std::fs::read_to_string(SETTINGS).unwrap_or_default()) } else { Settings::default() };
    crate::log(&format!("feather-init: settings {} ({settings:?})", if persist { "from /data" } else { "not persistent" }));
    if let Ok(last) = std::fs::read_to_string(format!("{DATA_DIR}/shutdown.txt")) {
        crate::log(&format!("feather-init: last power-off: {}", last.trim()));
        let _ = std::fs::remove_file(format!("{DATA_DIR}/shutdown.txt"));
    } else if persist {
        crate::log("feather-init: last power-off: no record (power cut or crash)");
    }
    *STORE.lock().unwrap() = Some(Store { settings, dirty: false, written: Instant::now(), persist });
    let _ = std::thread::Builder::new().name("syskeys".into()).spawn(move || {
        // Off the boot path: opening the mixer takes ~40 ms, and the game needs neither yet.
        apply_volume(settings.volume);
        // No brightness here: the screens stay at level 0 until there is a picture (wake()).
        // Own descriptors: the player reads the same devices (not exclusively) at the same time.
        let mut pads = Inputs::open();
        let mut keys = Keys::default();
        loop {
            let mut actions = Vec::new();
            for ev in pads.wait(50) {
                if let Event::Key { name, down } = ev {
                    actions.extend(keys.event(name, down, Instant::now()));
                }
            }
            actions.extend(keys.repeat(Instant::now()));
            for a in actions {
                let new = with_store(|st| {
                    let before = st.settings;
                    st.settings.step(a);
                    st.dirty |= st.settings != before;
                    st.settings
                });
                if let Some(s) = new {
                    match a {
                        Action::Volume(_) => apply_volume(s.volume),
                        Action::Brightness(_) => apply_brightness(s.brightness),
                    }
                }
            }
            flush(false);
        }
    });
}

/// Writes pending changes and unmounts /data; call before powering off.
/// Saves the settings and unmounts /data. `record` (what happened earlier in the shutdown) is
/// written to /data/shutdown.txt first, so the next boot can log how the last power-off went.
pub fn shutdown(record: &str) {
    flush(true);
    if share_mounted() && persistent() {
        // The last session's log, where a PC can read it.
        let _ = std::fs::copy(format!("{DATA_DIR}/feather-log.txt"), format!("{SHARE_DIR}/feather-log.txt"));
    }
    if share_mounted() {
        let dst = CString::new(SHARE_DIR).unwrap();
        let rc = unsafe {
            libc::sync();
            libc::umount2(dst.as_ptr(), 0)
        };
        if rc != 0 {
            crate::log(&format!("feather-init: {SHARE_DIR} unmount failed: {} (open: {})", std::io::Error::last_os_error(), crate::cart::open_under(SHARE_DIR)));
        }
    }
    if persistent() {
        let _ = std::fs::write(format!("{DATA_DIR}/shutdown.txt"), format!("{record}\n"));
    }
    let dst = CString::new(DATA_DIR).unwrap();
    let rc = unsafe {
        libc::sync();
        libc::umount2(dst.as_ptr(), 0)
    };
    if rc != 0 {
        // Still mounted read-write: note why in the record, then at least leave the journal clean.
        let why = format!("/data unmount failed: {} (open: {})", std::io::Error::last_os_error(), crate::cart::open_under(DATA_DIR));
        crate::log(&format!("feather-init: {why}"));
        if persistent() {
            let _ = std::fs::write(format!("{DATA_DIR}/shutdown.txt"), format!("{record}; {why}\n"));
        }
        let none = CString::new("none").unwrap();
        unsafe {
            libc::sync();
            libc::mount(none.as_ptr(), dst.as_ptr(), std::ptr::null(), libc::MS_REMOUNT | libc::MS_RDONLY, std::ptr::null());
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn settings_round_trip_and_clamp() {
        let s = Settings { volume: 5, brightness: 3 };
        assert_eq!(Settings::parse(&s.serialize()), s);
        let s = Settings::parse("volume=99\nbrightness=0\nfoo=1\nnonsense\nvolume=x\n");
        assert_eq!(s, Settings { volume: VOLUME_STEPS, brightness: BRIGHTNESS_MIN_STEP });
        assert_eq!(Settings::parse(""), Settings::default());
    }

    #[test]
    fn steps_stay_in_range() {
        let mut s = Settings { volume: 15, brightness: 2 };
        for _ in 0..5 {
            s.step(Action::Volume(1));
            s.step(Action::Brightness(-1));
        }
        assert_eq!((s.volume, s.brightness), (VOLUME_STEPS, BRIGHTNESS_MIN_STEP));
        for _ in 0..40 {
            s.step(Action::Volume(-1));
        }
        assert_eq!(s.volume, 0);
    }

    #[test]
    fn scales() {
        assert_eq!(scale_step(0, 16, 0, 255), 0);
        assert_eq!(scale_step(16, 16, 0, 255), 255);
        assert_eq!(scale_step(8, 16, 10, 110), 60);
        assert_eq!(backlight_value(BRIGHTNESS_MIN_STEP, 255), 25);
        assert_eq!(backlight_value(BRIGHTNESS_STEPS, 255), 255);
        assert!(backlight_value(1, 3) >= 1);
    }

    #[test]
    fn keys_mode_switches_target_and_repeats() {
        let t = Instant::now();
        let mut k = Keys::default();
        assert_eq!(k.event(KEY_VOL_UP, true, t), Some(Action::Volume(1)));
        assert_eq!(k.repeat(t + Duration::from_millis(100)), None);
        assert_eq!(k.repeat(t + REPEAT_DELAY), Some(Action::Volume(1)));
        assert_eq!(k.repeat(t + REPEAT_DELAY + Duration::from_millis(50)), None);
        assert_eq!(k.repeat(t + REPEAT_DELAY + REPEAT_EVERY), Some(Action::Volume(1)));
        k.event(KEY_VOL_UP, false, t);
        assert_eq!(k.repeat(t + Duration::from_secs(5)), None);
        k.event(KEY_MODE, true, t);
        assert_eq!(k.event(KEY_VOL_DOWN, true, t), Some(Action::Brightness(-1)));
        k.event(KEY_MODE, false, t);
        assert_eq!(k.event(KEY_VOL_DOWN, true, t), Some(Action::Volume(-1)));
    }
}

#[cfg(test)]
mod volume_db_tests {
    use super::*;

    #[test]
    fn volume_steps_are_even_decibels() {
        assert_eq!(volume_millibel(VOLUME_STEPS), 0);
        assert_eq!(volume_millibel(1), VOLUME_FLOOR_MILLIBEL);
        let a = volume_millibel(5) - volume_millibel(4);
        let b = volume_millibel(12) - volume_millibel(11);
        assert!((a - b).abs() <= 1);
    }
}

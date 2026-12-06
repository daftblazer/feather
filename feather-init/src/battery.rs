//! The battery: a red LED warns (solid at 15 %, blinking faster and faster from 5 %), and a
//! cut-off saves the game and powers off before the cell is run flat. No icon, no sound.
//!
//! The decisions are pure functions and a small state machine (tested below); the sysfs reads, the
//! LED writes and the polling thread are at the bottom.

use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};
use std::time::Duration;

/// Red LED solid at or below this charge (percent).
pub const LOW_PERCENT: u8 = 15;
/// Red LED blinking at or below this charge.
pub const CRITICAL_PERCENT: u8 = 5;
/// Cut-off charge. The gauge drifts until a full cycle, so the voltage cuts off too.
pub const CUTOFF_PERCENT: u8 = 2;
pub const CUTOFF_MICROVOLTS: u32 = 3_450_000;
/// Booting from a cut-off needs this much more (percent and volts) before the game starts.
const RESUME_PERCENT: u8 = CUTOFF_PERCENT + 2;
const RESUME_MICROVOLTS: u32 = 3_550_000;
/// The cut-off condition must hold for this many reads in a row: one bad read or a load sag
/// never shuts the device down.
const CUTOFF_READS: u32 = 3;
/// Time between reads.
const POLL: Duration = Duration::from_secs(2);
/// Blink period (ms) at `CRITICAL_PERCENT` and at the cut-off.
const SLOW_BLINK_MS: u32 = 1000;
const FAST_BLINK_MS: u32 = 250;
/// A voltage below this is a failed read, not a battery.
const MIN_PLAUSIBLE_MICROVOLTS: u32 = 2_000_000;

/// One look at the battery.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Reading {
    pub percent: Option<u8>,
    pub microvolts: Option<u32>,
    /// A charger is online, or the battery says it is charging or full.
    pub charging: bool,
    /// The battery is taking charge right now (status Charging, not Full): the amber LED.
    pub filling: bool,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Led {
    Off,
    Solid,
    /// On and off over this many milliseconds.
    Blink(u32),
}

impl Reading {
    fn volts_ok(&self) -> Option<u32> {
        self.microvolts.filter(|&v| v >= MIN_PLAUSIBLE_MICROVOLTS)
    }

    /// The battery is at or below the cut-off, whatever the charger does.
    pub fn empty(&self) -> bool {
        self.percent.is_some_and(|p| p <= CUTOFF_PERCENT) || self.volts_ok().is_some_and(|v| v <= CUTOFF_MICROVOLTS)
    }

    /// Enough charge to start a game after a cut-off.
    pub fn recovered(&self) -> bool {
        self.percent.is_none_or(|p| p >= RESUME_PERCENT) && self.volts_ok().is_none_or(|v| v > RESUME_MICROVOLTS)
    }
}

/// The red LED for a reading: off when charging, solid at `LOW_PERCENT`, blinking from
/// `CRITICAL_PERCENT` with a period that shrinks to `FAST_BLINK_MS` at the cut-off.
pub fn led_for(r: &Reading) -> Led {
    if r.charging {
        return Led::Off;
    }
    let p = if r.empty() { 0 } else { r.percent.unwrap_or(100) };
    if p > LOW_PERCENT {
        Led::Off
    } else if p > CRITICAL_PERCENT {
        Led::Solid
    } else {
        let steps = u32::from(CRITICAL_PERCENT - CUTOFF_PERCENT);
        let at = u32::from(p.max(CUTOFF_PERCENT) - CUTOFF_PERCENT);
        Led::Blink(FAST_BLINK_MS + (SLOW_BLINK_MS - FAST_BLINK_MS) * at / steps)
    }
}

/// The warning level, for the log: changes are logged once.
pub fn level(led: Led) -> &'static str {
    match led {
        Led::Off => "ok",
        Led::Solid => "low",
        Led::Blink(_) => "critical",
    }
}

/// Counts consecutive cut-off reads.
#[derive(Default)]
pub struct Cutoff {
    seen: u32,
}

impl Cutoff {
    /// Feeds one reading; true when the cut-off has held for `CUTOFF_READS` reads in a row.
    pub fn update(&mut self, r: &Reading) -> bool {
        if r.empty() && !r.charging {
            self.seen += 1;
        } else {
            self.seen = 0;
        }
        self.seen >= CUTOFF_READS
    }
}

// ---- sysfs ----

const SUPPLIES: &str = "/sys/class/power_supply";
const LEDS: &str = "/sys/class/leds";

fn read_trimmed(path: &str) -> Option<String> {
    std::fs::read_to_string(path).ok().map(|s| s.trim().to_string())
}

/// Reads the battery (the supply of type Battery: `rk817-battery`) and any charger (another
/// supply that is online: `rk817-charger`).
pub fn read() -> Reading {
    let mut r = Reading { percent: None, microvolts: None, charging: false, filling: false };
    let Ok(dir) = std::fs::read_dir(SUPPLIES) else { return r };
    for e in dir.flatten() {
        let p = e.path();
        let get = |f: &str| read_trimmed(&format!("{}/{f}", p.display()));
        if get("type").as_deref() == Some("Battery") {
            r.percent = get("capacity").and_then(|s| s.parse::<u8>().ok());
            r.microvolts = get("voltage_now").and_then(|s| s.parse().ok());
            let status = get("status");
            r.charging |= matches!(status.as_deref(), Some("Charging" | "Full"));
            r.filling = status.as_deref() == Some("Charging");
        } else if get("online").as_deref() == Some("1") {
            r.charging = true;
        }
    }
    r
}

/// The green power, amber charging and red status LEDs share one lamp on the RG353VS; on the RG DS
/// green and red share the power lamp and amber is a lamp of its own. Only one colour of a lamp is
/// lit at a time, so the colours read clearly instead of mixing.
fn amber_shares_the_power_lamp() -> bool {
    std::fs::read("/proc/device-tree/compatible").is_ok_and(|c| c.windows(6).any(|w| w == b"rg353v"))
}

/// Green (power) and amber (charging) for a reading and the red warning LED's state.
pub fn lamp(r: &Reading, red: Led, amber_shared: bool) -> (bool, bool) {
    let amber = r.filling;
    let green = red == Led::Off && !(amber_shared && amber);
    (green, amber)
}

/// The directory of the LED whose name holds `colour`, and its full brightness.
fn led(colour: &str) -> Option<(String, u32)> {
    let name = std::fs::read_dir(LEDS).ok()?.flatten().map(|e| e.file_name().to_string_lossy().into_owned()).find(|n| n.contains(colour))?;
    let dir = format!("{LEDS}/{name}");
    let max = read_trimmed(&format!("{dir}/max_brightness")).and_then(|s| s.parse().ok()).unwrap_or(255);
    Some((dir, max))
}

/// What the blink thread shows: 0 = off, 1 = solid, else the blink period in ms.
static LED_MODE: AtomicU32 = AtomicU32::new(0);
static CUTOFF: AtomicBool = AtomicBool::new(false);

fn set_led(led: Led) {
    LED_MODE.store(
        match led {
            Led::Off => 0,
            Led::Solid => 1,
            Led::Blink(ms) => ms.max(2),
        },
        Ordering::Relaxed,
    );
}

/// The cut-off has fired: the game must be stopped and the device powered off.
pub fn cutoff_fired() -> bool {
    CUTOFF.load(Ordering::Relaxed)
}

/// Starts the LED thread and the polling thread (a read every 2 s).
pub fn start() {
    if let Some((dir, max)) = led("red") {
        let path = format!("{dir}/brightness");
        let _ = std::thread::Builder::new().name("redled".into()).spawn(move || {
            let mut on = false;
            loop {
                let mode = LED_MODE.load(Ordering::Relaxed);
                let (want, sleep) = match mode {
                    0 => (false, 200),
                    1 => (true, 200),
                    ms => (!on, ms / 2),
                };
                if want != on {
                    on = want;
                    let _ = std::fs::write(&path, if on { max.to_string() } else { "0".into() });
                }
                std::thread::sleep(Duration::from_millis(sleep.into()));
            }
        });
    } else {
        crate::log("feather-init: no red LED");
    }
    let _ = std::thread::Builder::new().name("battery".into()).spawn(|| {
        let mut cutoff = Cutoff::default();
        let mut last = "ok";
        let shared = amber_shares_the_power_lamp();
        let (green, amber) = (led("green"), led("amber"));
        let mut shown = None;
        loop {
            let r = read();
            let led = led_for(&r);
            set_led(led);
            let want = lamp(&r, led, shared);
            if shown != Some(want) {
                shown = Some(want);
                for (l, on) in [(&green, want.0), (&amber, want.1)] {
                    if let Some((dir, max)) = l {
                        let _ = std::fs::write(format!("{dir}/brightness"), if on { max.to_string() } else { "0".into() });
                    }
                }
            }
            if level(led) != last {
                last = level(led);
                crate::log(&format!("feather-init: battery warning {last} ({:?} %, {:?} uV, charging {})", r.percent, r.microvolts, r.charging));
            }
            if cutoff.update(&r) {
                crate::log(&format!("feather-init: battery cut-off ({:?} %, {:?} uV)", r.percent, r.microvolts));
                CUTOFF.store(true, Ordering::Relaxed);
                return;
            }
            std::thread::sleep(POLL);
        }
    });
}

/// Boot below the cut-off: without a charger a one-second "battery empty" screen and power off;
/// with one, a charge screen until the battery has recovered, then the boot goes on. Unplugging
/// the charger or the power key powers off.
/// `first` is a reading taken alongside the cartridge mount (the gauge's I2C reads are not free).
pub fn boot_gate(pads: &mut crate::input::Inputs, first: Reading) {
    // A few reads, so one bad read at boot does not stop a good battery.
    let mut r = first;
    for _ in 1..CUTOFF_READS {
        if !r.empty() {
            return;
        }
        std::thread::sleep(Duration::from_millis(300));
        r = read();
    }
    if !r.empty() {
        return;
    }
    crate::log(&format!("feather-init: booting below the cut-off ({:?} %, {:?} uV, charging {})", r.percent, r.microvolts, r.charging));
    let Ok(mut screen) = crate::display::Screen::open_shared() else {
        if !r.charging {
            crate::power_down();
        }
        return;
    };
    if !r.charging {
        screen.message("BATTERY EMPTY", &["Charge the battery to play.".to_string()]);
        std::thread::sleep(Duration::from_secs(1));
        crate::power_down();
    }
    let mut unplugged = 0;
    loop {
        r = read();
        let pct = r.percent.map_or("?".to_string(), |p| format!("{p} %"));
        screen.message("CHARGING", &[pct, "The game starts when there is enough charge.".to_string()]);
        if r.recovered() {
            crate::log("feather-init: battery recovered, continuing");
            return;
        }
        unplugged = if r.charging { 0 } else { unplugged + 1 };
        if unplugged >= 2 {
            crate::power_down();
        }
        // The power key and the lid power off; the display refreshes every few seconds.
        for _ in 0..3 {
            for ev in pads.wait(1000) {
                if let crate::input::Event::Key { name: "POWER", down: true } = ev {
                    crate::power_down();
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn r(percent: u8, mv: u32, charging: bool) -> Reading {
        Reading { percent: Some(percent), microvolts: Some(mv * 1000), charging, filling: charging }
    }

    #[test]
    fn led_levels() {
        assert_eq!(led_for(&r(50, 3900, false)), Led::Off);
        assert_eq!(led_for(&r(16, 3700, false)), Led::Off);
        assert_eq!(led_for(&r(15, 3700, false)), Led::Solid);
        assert_eq!(led_for(&r(6, 3600, false)), Led::Solid);
        assert_eq!(led_for(&r(5, 3600, false)), Led::Blink(1000));
        assert_eq!(led_for(&r(4, 3600, false)), Led::Blink(750));
        assert_eq!(led_for(&r(3, 3600, false)), Led::Blink(500));
        assert_eq!(led_for(&r(2, 3600, false)), Led::Blink(250));
        assert_eq!(led_for(&r(1, 3600, false)), Led::Blink(250));
        // The voltage can put a drifting gauge into the fast blink.
        assert_eq!(led_for(&r(30, 3400, false)), Led::Blink(250));
    }

    #[test]
    fn charging_clears_the_warning() {
        assert_eq!(led_for(&r(3, 3500, true)), Led::Off);
        assert_eq!(led_for(&r(10, 3500, true)), Led::Off);
    }

    #[test]
    fn a_failed_read_is_not_a_battery() {
        let bad = Reading { percent: None, microvolts: Some(0), charging: false, filling: false };
        assert!(!bad.empty());
        assert_eq!(led_for(&bad), Led::Off);
        let none = Reading { percent: None, microvolts: None, charging: false, filling: false };
        assert!(!none.empty());
    }

    #[test]
    fn cutoff_needs_consecutive_reads() {
        let mut c = Cutoff::default();
        assert!(!c.update(&r(2, 3500, false)));
        assert!(!c.update(&r(2, 3500, false)));
        // A load sag recovering resets it.
        assert!(!c.update(&r(8, 3700, false)));
        assert!(!c.update(&r(2, 3500, false)));
        assert!(!c.update(&r(40, 3800, false)));
        assert!(!c.update(&r(30, 3440, false)));
        assert!(!c.update(&r(30, 3440, false)));
        assert!(c.update(&r(30, 3440, false)));
    }

    #[test]
    fn cutoff_never_with_the_charger() {
        let mut c = Cutoff::default();
        for _ in 0..10 {
            assert!(!c.update(&r(1, 3300, true)));
        }
    }

    #[test]
    fn recovery_needs_a_margin() {
        assert!(!r(3, 3600, true).recovered());
        assert!(!r(5, 3550, true).recovered());
        assert!(r(4, 3560, true).recovered());
    }

    #[test]
    fn one_colour_per_lamp() {
        let charging = r(50, 3900, true);
        let full = Reading { filling: false, ..charging };
        let low = r(10, 3600, false);
        // RG DS: amber is its own lamp, green stays with it.
        assert_eq!(lamp(&charging, Led::Off, false), (true, true));
        // RG353VS: one lamp, amber alone while charging, green again when full.
        assert_eq!(lamp(&charging, Led::Off, true), (false, true));
        assert_eq!(lamp(&full, Led::Off, true), (true, false));
        // The red warning puts green out (red and green share the power lamp on both).
        assert_eq!(lamp(&low, led_for(&low), true), (false, false));
        assert_eq!(lamp(&low, led_for(&low), false), (false, false));
    }
}

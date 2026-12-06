//! The vibration motor: the `pwm-vibrator` input device, driven as one force-feedback rumble
//! effect that is uploaded once and re-uploaded only when the strength changes.

use std::fs::{File, OpenOptions};
use std::io::Write;
use std::os::fd::AsRawFd;
use std::time::{Duration, Instant};

const EV_FF: u16 = 0x15;
const FF_RUMBLE: u16 = 0x50;
const DEVICE_NAME: &str = "pwm-vibrator";

/// struct ff_effect with its rumble member (64-bit layout: the union is padded to 48 bytes).
#[repr(C)]
struct FfEffect {
    kind: u16,
    id: i16,
    direction: u16,
    trigger_button: u16,
    trigger_interval: u16,
    replay_length: u16,
    replay_delay: u16,
    _pad: u16,
    strong: u16,
    weak: u16,
    _rest: [u8; 28],
}

/// EVIOCSFF: _IOW('E', 0x80, struct ff_effect).
const EVIOCSFF: libc::c_ulong = (1 << 30) | ((std::mem::size_of::<FfEffect>() as libc::c_ulong) << 16) | ((b'E' as libc::c_ulong) << 8) | 0x80;

/// Combines libretro's weak and strong motor strengths: the one motor runs at the larger.
pub fn combine(weak: u16, strong: u16) -> u16 {
    weak.max(strong)
}

/// Reports a strength only when it differs from the last one.
#[derive(Default)]
pub struct Changes(u16);

impl Changes {
    pub fn update(&mut self, strength: u16) -> Option<u16> {
        (strength != std::mem::replace(&mut self.0, strength)).then_some(strength)
    }
}

/// How long one change of the DS Rumble Pak's motor line shakes the motor (DSperate's own
/// frontend pulses 40 ms per change).
const PULSE: Duration = Duration::from_millis(40);

/// Turns the DS Rumble Pak's change counter into a short full-strength pulse per change.
pub struct Pulse {
    seen: u32,
    until: Option<Instant>,
}

impl Pulse {
    pub fn new(events: u32) -> Pulse {
        Pulse { seen: events, until: None }
    }

    /// The strength the motor should have at `now`, given the counter's value.
    pub fn strength(&mut self, events: u32, now: Instant) -> u16 {
        if events != self.seen {
            self.seen = events;
            self.until = Some(now + PULSE);
        }
        match self.until {
            Some(t) if now < t => u16::MAX,
            _ => 0,
        }
    }
}

pub struct Rumble {
    dev: File,
    /// The uploaded effect's id, once there is one.
    id: Option<i16>,
    changes: Changes,
}

fn has_rumble(f: &File) -> bool {
    // EVIOCGBIT(EV_FF, 16): the force-feedback effects the device supports.
    let mut bits = [0u8; 16];
    let req = (2u64 << 30) | ((bits.len() as u64) << 16) | ((b'E' as u64) << 8) | (0x20 + EV_FF as u64);
    let r = unsafe { libc::ioctl(f.as_raw_fd(), req as libc::c_ulong, bits.as_mut_ptr()) };
    r >= 0 && bits[FF_RUMBLE as usize / 8] >> (FF_RUMBLE % 8) & 1 == 1
}

impl Rumble {
    /// The motor, if the device has one (logged once when not: no motor is not an error).
    pub fn open() -> Option<Rumble> {
        let mut found = None;
        for i in 0..32 {
            let name = std::fs::read_to_string(format!("/sys/class/input/event{i}/device/name")).unwrap_or_default();
            let Ok(dev) = OpenOptions::new().read(true).write(true).open(format!("/dev/input/event{i}")) else { continue };
            if name.trim() == DEVICE_NAME || (found.is_none() && has_rumble(&dev)) {
                found = Some(dev);
                if name.trim() == DEVICE_NAME {
                    break;
                }
            }
        }
        match found {
            Some(dev) => Some(Rumble { dev, id: None, changes: Changes::default() }),
            None => {
                eprintln!("feather-play: no vibration motor");
                None
            }
        }
    }

    /// Sets the motor's strength (0 = off). Nothing happens when it is the same as before.
    pub fn set(&mut self, strength: u16) {
        let Some(strength) = self.changes.update(strength) else { return };
        if strength == 0 {
            self.play(false);
            return;
        }
        let mut fx = FfEffect {
            kind: FF_RUMBLE,
            id: self.id.unwrap_or(-1),
            direction: 0,
            trigger_button: 0,
            trigger_interval: 0,
            replay_length: 0, // until stopped
            replay_delay: 0,
            _pad: 0,
            strong: strength,
            weak: strength,
            _rest: [0; 28],
        };
        // SAFETY: EVIOCSFF reads one ff_effect and writes the assigned id back into it.
        if unsafe { libc::ioctl(self.dev.as_raw_fd(), EVIOCSFF, &mut fx as *mut FfEffect) } < 0 {
            return;
        }
        self.id = Some(fx.id);
        self.play(true);
    }

    fn play(&mut self, on: bool) {
        let Some(id) = self.id else { return };
        // struct input_event on 64-bit: timeval (16), type u16, code u16, value i32.
        let mut ev = [0u8; 24];
        ev[16..18].copy_from_slice(&EV_FF.to_ne_bytes());
        ev[18..20].copy_from_slice(&(id as u16).to_ne_bytes());
        ev[20..24].copy_from_slice(&i32::from(on).to_ne_bytes());
        let _ = self.dev.write_all(&ev);
    }
}

impl Drop for Rumble {
    fn drop(&mut self) {
        self.play(false);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn strengths_combine_as_max() {
        assert_eq!(combine(0, 0), 0);
        assert_eq!(combine(100, 0xffff), 0xffff);
        assert_eq!(combine(500, 300), 500);
    }

    #[test]
    fn a_change_pulses_briefly() {
        let t0 = Instant::now();
        let mut p = Pulse::new(0);
        assert_eq!(p.strength(0, t0), 0);
        assert_eq!(p.strength(1, t0), u16::MAX);
        assert_eq!(p.strength(1, t0 + Duration::from_millis(39)), u16::MAX);
        assert_eq!(p.strength(1, t0 + Duration::from_millis(41)), 0);
        assert_eq!(p.strength(3, t0 + Duration::from_millis(50)), u16::MAX);
    }

    #[test]
    fn only_changes_pass() {
        let mut c = Changes::default();
        assert_eq!(c.update(0), None);
        assert_eq!(c.update(100), Some(100));
        assert_eq!(c.update(100), None);
        assert_eq!(c.update(0), Some(0));
    }

    #[test]
    fn effect_layout_matches_the_kernel() {
        assert_eq!(std::mem::size_of::<FfEffect>(), 48);
        assert_eq!(EVIOCSFF, 0x40304580);
    }
}

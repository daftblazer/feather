//! Buttons and the left stick from evdev, as a libretro joypad bit mask; for the DS also the
//! bottom panel's touch controller, mapped onto the bottom DS screen.

use std::fs::File;
use std::io::Read;
use std::os::fd::AsRawFd;
use std::os::unix::fs::OpenOptionsExt;

const EV_KEY: u16 = 1;
const EV_ABS: u16 = 3;
const KEY_POWER: u16 = 116;
const EV_SW: u16 = 5;
/// The RG DS lid: closing it ends the game like the power key.
const SW_LID: u16 = 0;
const ABS_X: u16 = 0;
const ABS_Y: u16 = 1;
const ABS_MT_POSITION_X: u16 = 0x35;
const ABS_MT_POSITION_Y: u16 = 0x36;
const ABS_MT_TRACKING_ID: u16 = 0x39;
const BTN_TOUCH: u16 = 0x14a;
/// The bottom panel's touch controller on the RG DS.
const TOUCH_DEVICE: &str = "Goodix Capacitive TouchScreen";
/// The bottom DS screen, in its own pixels.
pub const DS_SCREEN: (i32, i32) = (256, 192);

// libretro joypad ids
const B: u32 = 0;
const Y: u32 = 1;
const SELECT: u32 = 2;
const START: u32 = 3;
const UP: u32 = 4;
const DOWN: u32 = 5;
const LEFT: u32 = 6;
const RIGHT: u32 = 7;
const A: u32 = 8;
const X: u32 = 9;
const L: u32 = 10;
const R: u32 = 11;
const L2: u32 = 12;
const R2: u32 = 13;

/// The joypad bit a key drives, Nintendo layout (east is A). BTN_MODE and the volume keys are
/// reserved and map to nothing.
pub fn key_bit(code: u16) -> Option<u32> {
    Some(1 << match code {
        0x131 => A,     // BTN_EAST
        0x130 => B,     // BTN_SOUTH
        0x133 => X,     // BTN_NORTH
        0x134 => Y,     // BTN_WEST
        0x136 => L,     // BTN_TL
        0x137 => R,     // BTN_TR
        0x138 => L2,    // BTN_TL2
        0x139 => R2,    // BTN_TR2
        0x13a => SELECT,
        0x13b => START,
        0x220 => UP,    // BTN_DPAD_UP
        0x221 => DOWN,
        0x222 => LEFT,
        0x223 => RIGHT,
        _ => return None,
    })
}

/// D-pad bits for a stick position: a direction counts once the stick is past half of its travel.
pub fn stick_dirs(x: i32, y: i32, xr: (i32, i32), yr: (i32, i32)) -> u32 {
    let axis = |v: i32, (lo, hi): (i32, i32)| {
        let (centre, half) = ((lo + hi) / 2, (hi - lo) / 2);
        if half <= 0 {
            0
        } else if (v - centre) * 2 < -half {
            -1
        } else if (v - centre) * 2 > half {
            1
        } else {
            0
        }
    };
    let (dx, dy) = (axis(x, xr), axis(y, yr));
    (if dx < 0 { 1 << LEFT } else { 0 })
        | (if dx > 0 { 1 << RIGHT } else { 0 })
        | (if dy < 0 { 1 << UP } else { 0 })
        | (if dy > 0 { 1 << DOWN } else { 0 })
}

/// What the touch controller has reported (single-touch or multi-touch protocol).
struct Touch {
    /// Ranges of x and y.
    ranges: [(i32, i32); 2],
    pos: [i32; 2],
    down: bool,
}

impl Touch {
    fn feed(&mut self, ty: u16, code: u16, value: i32) {
        match (ty, code) {
            (EV_ABS, ABS_X | ABS_MT_POSITION_X) => self.pos[0] = value,
            (EV_ABS, ABS_Y | ABS_MT_POSITION_Y) => self.pos[1] = value,
            (EV_ABS, ABS_MT_TRACKING_ID) => self.down = value >= 0,
            (EV_KEY, BTN_TOUCH) => self.down = value != 0,
            _ => {}
        }
    }
}

/// A touch position from the controller's axis ranges onto the 256x192 bottom DS screen.
fn touch_to_ds(pos: [i32; 2], ranges: [(i32, i32); 2]) -> (i32, i32) {
    let axis = |v: i32, (lo, hi): (i32, i32), size: i32| {
        let span = (hi as i64 - lo as i64 + 1).max(1);
        ((v as i64 - lo as i64) * size as i64 / span).clamp(0, size as i64 - 1) as i32
    };
    (axis(pos[0], ranges[0], DS_SCREEN.0), axis(pos[1], ranges[1], DS_SCREEN.1))
}

struct Dev {
    file: File,
    /// Ranges of ABS_X and ABS_Y when the device has them.
    ranges: Option<[(i32, i32); 2]>,
    pos: [i32; 2],
    /// Set on the touch controller, whose axes are not a stick.
    touch: Option<Touch>,
}

pub struct Inputs {
    devs: Vec<Dev>,
    keys: u32,
}

/// EVIOCGNAME: the device's name.
fn device_name(fd: i32) -> String {
    let req = (2u32 << 30) | (255 << 16) | ((b'E' as u32) << 8) | 0x06;
    let mut name = [0u8; 256];
    let r = unsafe { libc::ioctl(fd, req as _, name.as_mut_ptr()) };
    if r < 0 {
        return String::new();
    }
    String::from_utf8_lossy(&name[..name.iter().position(|&b| b == 0).unwrap_or(0)]).into_owned()
}

/// EVIOCGABS(abs): read a `struct input_absinfo` (six i32: value, min, max, fuzz, flat, res).
fn abs_range(fd: i32, abs: u16) -> Option<(i32, i32)> {
    let req = (2u32 << 30) | (24 << 16) | ((b'E' as u32) << 8) | (0x40 + abs as u32);
    let mut info = [0i32; 6];
    let r = unsafe { libc::ioctl(fd, req as _, info.as_mut_ptr()) };
    (r == 0 && info[2] > info[1]).then_some((info[1], info[2]))
}

impl Inputs {
    pub fn open() -> Inputs {
        let mut devs = Vec::new();
        for i in 0..16 {
            let path = format!("/dev/input/event{i}");
            let Ok(file) = std::fs::OpenOptions::new().read(true).custom_flags(libc::O_NONBLOCK).open(&path) else { continue };
            let fd = file.as_raw_fd();
            if device_name(fd) == TOUCH_DEVICE {
                // Multi-touch axes when it has them, else single-touch, else the panel's size.
                let range = |mt, st, fallback| abs_range(fd, mt).or(abs_range(fd, st)).unwrap_or(fallback);
                let ranges = [range(ABS_MT_POSITION_X, ABS_X, (0, 639)), range(ABS_MT_POSITION_Y, ABS_Y, (0, 479))];
                devs.push(Dev { file, ranges: None, pos: [0; 2], touch: Some(Touch { ranges, pos: [0; 2], down: false }) });
                continue;
            }
            let ranges = abs_range(fd, ABS_X).zip(abs_range(fd, ABS_Y)).map(|(x, y)| [x, y]);
            let pos = ranges.map_or([0; 2], |r| [(r[0].0 + r[0].1) / 2, (r[1].0 + r[1].1) / 2]);
            devs.push(Dev { file, ranges, pos, touch: None });
        }
        Inputs { devs, keys: 0 }
    }

    /// Reads everything pending. Returns true when the power key went down or the lid closed.
    pub fn poll(&mut self) -> bool {
        let mut power = false;
        for dev in &mut self.devs {
            let mut raw = [0u8; 24 * 64];
            while let Ok(n) = dev.file.read(&mut raw) {
                if n == 0 {
                    break;
                }
                for ev in raw[..n].chunks_exact(24) {
                    // struct input_event on 64-bit: timeval (16), type u16, code u16, value i32
                    let ty = u16::from_ne_bytes([ev[16], ev[17]]);
                    let code = u16::from_ne_bytes([ev[18], ev[19]]);
                    let value = i32::from_ne_bytes([ev[20], ev[21], ev[22], ev[23]]);
                    if let Some(touch) = dev.touch.as_mut() {
                        touch.feed(ty, code, value);
                        continue;
                    }
                    match ty {
                        EV_KEY if value != 2 => {
                            if code == KEY_POWER && value == 1 {
                                power = true;
                            }
                            if let Some(bit) = key_bit(code) {
                                if value == 1 { self.keys |= bit } else { self.keys &= !bit }
                            }
                        }
                        EV_SW if code == SW_LID && value == 1 => power = true,
                        EV_ABS if dev.ranges.is_some() && (code == ABS_X || code == ABS_Y) => {
                            dev.pos[code as usize] = value;
                        }
                        _ => {}
                    }
                }
            }
        }
        power
    }

    /// The touch point on the 256x192 bottom screen while a finger is down.
    pub fn touch(&self) -> Option<(i32, i32)> {
        self.devs.iter().filter_map(|d| d.touch.as_ref()).find(|t| t.down).map(|t| touch_to_ds(t.pos, t.ranges))
    }

    /// Held buttons plus the stick's direction, as libretro joypad bits.
    pub fn pad(&self) -> u32 {
        let stick = self
            .devs
            .iter()
            .filter_map(|d| d.ranges.map(|r| stick_dirs(d.pos[0], d.pos[1], r[0], r[1])))
            .fold(0, |a, b| a | b);
        self.keys | stick
    }
}

/// The DS button bits (the core's order: A B SELECT START RIGHT LEFT UP DOWN R L X Y) for a
/// libretro joypad mask. The shoulder buttons a DS lacks (L2, R2) drive nothing.
pub fn ds_buttons(pad: u32) -> u32 {
    const MAP: [(u32, u32); 12] = [(A, 0), (B, 1), (SELECT, 2), (START, 3), (RIGHT, 4), (LEFT, 5), (UP, 6), (DOWN, 7), (R, 8), (L, 9), (X, 10), (Y, 11)];
    MAP.iter().filter(|&&(from, _)| pad >> from & 1 != 0).fold(0, |m, &(_, to)| m | 1 << to)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn nintendo_layout() {
        assert_eq!(key_bit(0x131), Some(1 << 8)); // east = A
        assert_eq!(key_bit(0x130), Some(1 << 0)); // south = B
        assert_eq!(key_bit(0x13c), None); // MODE is reserved
        assert_eq!(key_bit(115), None); // volume
        assert_eq!(key_bit(102), None); // RG DS MENU (KEY_HOME): feather-init's modifier
        assert_eq!(key_bit(164), None); // RG DS PLAY (KEY_PLAYPAUSE): unused
    }

    #[test]
    fn stick_threshold() {
        let r = (0, 1023);
        assert_eq!(stick_dirs(512, 512, r, r), 0);
        assert_eq!(stick_dirs(700, 512, r, r), 0); // 37 % of travel
        assert_eq!(stick_dirs(900, 512, r, r), 1 << RIGHT);
        assert_eq!(stick_dirs(100, 1000, r, r), (1 << LEFT) | (1 << DOWN));
        assert_eq!(stick_dirs(512, 50, r, r), 1 << UP);
    }

    #[test]
    fn ds_button_bits() {
        let bit = |code| ds_buttons(key_bit(code).unwrap());
        assert_eq!(bit(0x131), 1 << 0); // east = A
        assert_eq!(bit(0x130), 1 << 1); // south = B
        assert_eq!(bit(0x133), 1 << 10); // north = X
        assert_eq!(bit(0x134), 1 << 11); // west = Y
        assert_eq!(bit(0x136), 1 << 9); // L
        assert_eq!(bit(0x137), 1 << 8); // R
        assert_eq!(bit(0x13a), 1 << 2);
        assert_eq!(bit(0x13b), 1 << 3);
        assert_eq!(bit(0x220), 1 << 6); // up
        assert_eq!(bit(0x223), 1 << 4); // right
        assert_eq!(bit(0x138), 0); // L2: nothing on a DS
        assert_eq!(ds_buttons((1 << LEFT) | (1 << DOWN)), (1 << 5) | (1 << 7));
    }

    #[test]
    fn touch_maps_the_panel_onto_the_ds_screen() {
        let r = [(0, 639), (0, 479)]; // 2.5 panel pixels per DS pixel
        assert_eq!(touch_to_ds([0, 0], r), (0, 0));
        assert_eq!(touch_to_ds([639, 479], r), (255, 191));
        assert_eq!(touch_to_ds([320, 240], r), (128, 96));
        assert_eq!(touch_to_ds([2, 2], r), (0, 0));
        assert_eq!(touch_to_ds([3, 3], r), (1, 1));
        assert_eq!(touch_to_ds([5000, -20], r), (255, 0)); // out of range clamps
    }

    #[test]
    fn touch_events_single_and_multi_touch() {
        let mut t = Touch { ranges: [(0, 639), (0, 479)], pos: [0; 2], down: false };
        assert!(!t.down);
        t.feed(EV_ABS, ABS_X, 320);
        t.feed(EV_ABS, ABS_Y, 240);
        t.feed(EV_KEY, BTN_TOUCH, 1);
        assert!(t.down && touch_to_ds(t.pos, t.ranges) == (128, 96));
        t.feed(EV_KEY, BTN_TOUCH, 0);
        assert!(!t.down);
        // Multi-touch protocol: the tracking id carries contact.
        t.feed(EV_ABS, ABS_MT_TRACKING_ID, 7);
        t.feed(EV_ABS, ABS_MT_POSITION_X, 639);
        t.feed(EV_ABS, ABS_MT_POSITION_Y, 479);
        assert!(t.down && touch_to_ds(t.pos, t.ranges) == (255, 191));
        t.feed(EV_ABS, ABS_MT_TRACKING_ID, -1);
        assert!(!t.down);
    }
}

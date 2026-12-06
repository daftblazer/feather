//! Buttons and the left stick from evdev, as a libretro joypad bit mask.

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

struct Dev {
    file: File,
    /// Ranges of ABS_X and ABS_Y when the device has them.
    ranges: Option<[(i32, i32); 2]>,
    pos: [i32; 2],
}

pub struct Inputs {
    devs: Vec<Dev>,
    keys: u32,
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
            let ranges = abs_range(fd, ABS_X).zip(abs_range(fd, ABS_Y)).map(|(x, y)| [x, y]);
            let pos = ranges.map_or([0; 2], |r| [(r[0].0 + r[0].1) / 2, (r[1].0 + r[1].1) / 2]);
            devs.push(Dev { file, ranges, pos });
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
}

//! Buttons and sticks straight from evdev.

use std::fs::File;
use std::io::Read;
use std::os::fd::AsRawFd;
use std::os::unix::fs::OpenOptionsExt;

pub enum Event {
    Key { name: &'static str, down: bool },
    Axis { name: &'static str, value: i32 },
    /// A switch (EV_SW); the RG DS lid is "LID", on = closed.
    Switch { name: &'static str, on: bool },
}

pub struct Inputs {
    devs: Vec<File>,
}

const EV_KEY: u16 = 1;
const EV_ABS: u16 = 3;
const EV_SW: u16 = 5;

impl Inputs {
    pub fn open() -> Inputs {
        let mut devs = Vec::new();
        for i in 0..16 {
            let path = format!("/dev/input/event{i}");
            if let Ok(f) = std::fs::OpenOptions::new().read(true).custom_flags(libc::O_NONBLOCK).open(&path) {
                devs.push(f);
            }
        }
        Inputs { devs }
    }

    /// Whether the key `code` is held right now on any device (EVIOCGKEY), for keys that were
    /// pressed before this program started.
    pub fn key_held(&self, code: u16) -> bool {
        // EVIOCGKEY(len): _IOC(read, 'E', 0x18, len); a bitmap of KEY_MAX+1 bits.
        const LEN: usize = 96;
        let req = (2u32 << 30) | ((LEN as u32) << 16) | ((b'E' as u32) << 8) | 0x18;
        self.devs.iter().any(|f| {
            let mut bits = [0u8; LEN];
            let r = unsafe { libc::ioctl(f.as_raw_fd(), req as _, bits.as_mut_ptr()) };
            r >= 0 && bits[code as usize / 8] >> (code % 8) & 1 == 1
        })
    }

    /// Events that arrive within `timeout_ms`.
    pub fn wait(&mut self, timeout_ms: i32) -> Vec<Event> {
        let mut fds: Vec<libc::pollfd> =
            self.devs.iter().map(|f| libc::pollfd { fd: f.as_raw_fd(), events: libc::POLLIN, revents: 0 }).collect();
        unsafe { libc::poll(fds.as_mut_ptr(), fds.len() as libc::nfds_t, timeout_ms) };
        let mut out = Vec::new();
        for (dev, pfd) in self.devs.iter_mut().zip(&fds) {
            if pfd.revents & libc::POLLIN == 0 {
                continue;
            }
            let mut raw = [0u8; 24 * 32];
            let Ok(n) = dev.read(&mut raw) else { continue };
            for ev in raw[..n].chunks_exact(24) {
                // struct input_event on 64-bit: timeval (16), type u16, code u16, value i32
                let ty = u16::from_ne_bytes([ev[16], ev[17]]);
                let code = u16::from_ne_bytes([ev[18], ev[19]]);
                let value = i32::from_ne_bytes([ev[20], ev[21], ev[22], ev[23]]);
                match ty {
                    EV_KEY if value != 2 => out.push(Event::Key { name: key_name(code), down: value == 1 }),
                    EV_ABS => out.push(Event::Axis { name: abs_name(code), value }),
                    EV_SW => out.push(Event::Switch { name: if code == 0 { "LID" } else { "?" }, on: value != 0 }),
                    _ => {}
                }
            }
        }
        out
    }
}

fn key_name(code: u16) -> &'static str {
    match code {
        114 => "VOL-",
        115 => "VOL+",
        116 => "POWER",
        0x130 => "SOUTH",
        0x131 => "EAST",
        0x133 => "NORTH",
        0x134 => "WEST",
        0x136 => "TL",
        0x137 => "TR",
        0x138 => "TL2",
        0x139 => "TR2",
        0x13a => "SELECT",
        0x13b => "START",
        0x13c => "MODE",
        // RG DS: its MENU key is KEY_HOME and its HOME key (on the ADC) is BTN_MODE; both are the
        // system modifier like the RG353VS's F key. Its PLAY key (KEY_PLAYPAUSE) is left unused.
        102 => "MODE",
        0x13d => "THUMBL",
        0x13e => "THUMBR",
        0x220 => "UP",
        0x221 => "DOWN",
        0x222 => "LEFT",
        0x223 => "RIGHT",
        _ => "KEY?",
    }
}

fn abs_name(code: u16) -> &'static str {
    match code {
        0 => "X",
        1 => "Y",
        3 => "RX",
        4 => "RY",
        2 => "Z",
        5 => "RZ",
        _ => "ABS?",
    }
}

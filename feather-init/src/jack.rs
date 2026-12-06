//! The headphone jack: the kernel's headphone-detect input device (a switch, SW_HEADPHONE_INSERT)
//! decides whether the sound goes to the speaker or the headphones (`sound::Card::routing`).

use std::fs::File;
use std::io::Read;
use std::os::fd::AsRawFd;

const EV_SW: u16 = 5;
const SW_HEADPHONE_INSERT: usize = 2;

/// ioctl request number for a read of `len` bytes: _IOC(_IOC_READ, 'E', nr, len).
fn evioc_read(nr: u32, len: usize) -> libc::c_ulong {
    ((2u32 << 30) | ((len as u32) << 16) | ((b'E' as u32) << 8) | nr) as libc::c_ulong
}

/// Whether bit `n` is set in a kernel bitmap.
pub fn bit(bits: &[u8], n: usize) -> bool {
    bits.get(n / 8).is_some_and(|b| b >> (n % 8) & 1 == 1)
}

/// The jack's input device: the one that can report SW_HEADPHONE_INSERT.
fn open_jack() -> Option<File> {
    for i in 0..32 {
        let Ok(f) = File::open(format!("/dev/input/event{i}")) else { continue };
        // EVIOCGBIT(EV_SW): the switches this device has.
        let mut bits = [0u8; 8];
        let r = unsafe { libc::ioctl(f.as_raw_fd(), evioc_read(0x20 + EV_SW as u32, bits.len()), bits.as_mut_ptr()) };
        if r >= 0 && bit(&bits, SW_HEADPHONE_INSERT) {
            return Some(f);
        }
    }
    None
}

/// The switch states of an open device (EVIOCGSW).
fn switch_state(f: &File) -> bool {
    let mut bits = [0u8; 8];
    let r = unsafe { libc::ioctl(f.as_raw_fd(), evioc_read(0x1b, bits.len()), bits.as_mut_ptr()) };
    r >= 0 && bit(&bits, SW_HEADPHONE_INSERT)
}

/// Whether headphones are plugged in right now; false without a jack device.
pub fn headphones_in() -> bool {
    open_jack().is_some_and(|f| switch_state(&f))
}

/// Applies the routing for the current jack state now, then follows the jack for the whole
/// session on a thread of its own. Call before the player starts: it returns once the initial
/// routing is set.
pub fn start() {
    let Some(mut dev) = open_jack() else {
        crate::log("feather-init: no headphone jack device");
        let _ = crate::sound::prepare(false);
        return;
    };
    let card = crate::sound::Card::detect();
    let mut inserted = switch_state(&dev);
    match crate::sound::prepare(inserted) {
        Ok(()) => crate::log(&format!("feather-init: headphones {}", if inserted { "in" } else { "out" })),
        Err(e) => crate::log(&format!("feather-init: sound routing: {e}")),
    }
    let _ = std::thread::Builder::new().name("jack".into()).spawn(move || {
        let mut raw = [0u8; 24 * 8];
        loop {
            // Blocking read: wakes only when the jack changes.
            let Ok(n) = dev.read(&mut raw) else { return };
            // struct input_event on 64-bit: timeval (16), type u16, code u16, value i32.
            for ev in raw[..n].chunks_exact(24) {
                let ty = u16::from_ne_bytes([ev[16], ev[17]]);
                let code = u16::from_ne_bytes([ev[18], ev[19]]);
                let value = i32::from_ne_bytes([ev[20], ev[21], ev[22], ev[23]]);
                if ty == EV_SW && code as usize == SW_HEADPHONE_INSERT && (value != 0) != inserted {
                    inserted = value != 0;
                    match card.route(inserted) {
                        Ok(()) => crate::log(&format!("feather-init: headphones {}", if inserted { "in" } else { "out" })),
                        Err(e) => crate::log(&format!("feather-init: sound routing: {e}")),
                    }
                }
            }
        }
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_bits() {
        assert!(bit(&[0b100], 2));
        assert!(!bit(&[0b100], 1));
        assert!(!bit(&[], 0));
        assert!(bit(&[0, 1], 8));
    }

    #[test]
    fn ioctl_numbers() {
        // EVIOCGSW(8) and EVIOCGBIT(EV_SW, 8) as the kernel headers define them.
        assert_eq!(evioc_read(0x1b, 8), 0x8008451b);
        assert_eq!(evioc_read(0x25, 8), 0x80084525);
    }
}

static EARLY: std::sync::Mutex<Option<std::thread::JoinHandle<()>>> = std::sync::Mutex::new(None);

/// `start` on a thread of its own from the beginning of the boot, so the mixer work overlaps the
/// cartridge mount instead of delaying the game; the sound card may still be probing, so it is
/// waited for (at most 2 s). `wait_ready` joins it before the player starts.
pub fn start_early() {
    let h = std::thread::spawn(|| {
        for _ in 0..200 {
            if !crate::sound::card_ids().is_empty() {
                break;
            }
            std::thread::sleep(std::time::Duration::from_millis(10));
        }
        start();
    });
    *EARLY.lock().unwrap_or_else(|e| e.into_inner()) = Some(h);
}

/// Waits until the first routing is set (once; later calls return at once).
pub fn wait_ready() {
    let h = EARLY.lock().unwrap_or_else(|e| e.into_inner()).take();
    if let Some(h) = h {
        let _ = h.join();
    }
}

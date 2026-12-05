//! feather-init: PID 1 of Feather.
//!
//! Stage 1 (first boot): bring up the panel, draw a test pattern, play a tone
//! on the speaker and show every button and stick event, so the hardware can
//! be checked by eye and ear. SELECT + START powers the device off.

mod display;
mod input;
mod sound;

use std::time::Instant;

fn main() {
    // /proc must be mounted before the kernel's uptime can be read.
    if std::process::id() == 1 {
        mount_basics();
    }
    let boot = uptime();
    let started = Instant::now();
    log(&format!("feather-init: started {boot:.2}s after kernel start"));

    let mut screen = match display::Screen::open() {
        Ok(s) => s,
        Err(e) => halt(&format!("feather-init: no display: {e}")),
    };
    let mut status = Status { boot, first_frame: 0.0, sound: String::new(), last: Vec::new(), axes: Vec::new() };
    status.first_frame = boot + started.elapsed().as_secs_f64();
    screen.draw(&status);

    status.sound = match sound::Speaker::open() {
        Ok(spk) => {
            let summary = spk.summary();
            if let Err(e) = spk.tone(440.0, 0.6) {
                format!("tone failed: {e}")
            } else {
                summary
            }
        }
        Err(e) => format!("no sound: {e}"),
    };
    screen.draw(&status);
    save_log(&status);

    let mut pads = input::Inputs::open();
    let mut select = false;
    let mut start = false;
    loop {
        for ev in pads.wait(250) {
            match ev {
                input::Event::Key { name, down } => {
                    if name == "SELECT" { select = down; }
                    if name == "START" { start = down; }
                    if down {
                        status.last.insert(0, name.to_string());
                        status.last.truncate(8);
                        if name == "SOUTH" {
                            if let Ok(spk) = sound::Speaker::open() {
                                let _ = spk.tone(660.0, 0.2);
                            }
                        }
                    }
                }
                input::Event::Axis { name, value } => {
                    match status.axes.iter_mut().find(|(n, _)| *n == name) {
                        Some(slot) => slot.1 = value,
                        None => status.axes.push((name, value)),
                    }
                }
            }
        }
        screen.draw(&status);
        if select && start {
            save_log(&status);
            power_off();
        }
    }
}

/// What the stage-1 screen shows.
pub struct Status {
    pub boot: f64,
    pub first_frame: f64,
    pub sound: String,
    pub last: Vec<String>,
    pub axes: Vec<(&'static str, i32)>,
}

fn uptime() -> f64 {
    std::fs::read_to_string("/proc/uptime")
        .ok()
        .and_then(|s| s.split_whitespace().next()?.parse().ok())
        .unwrap_or(0.0)
}

fn mount_basics() {
    for (src, dst, fs) in [("proc", "/proc", "proc"), ("sysfs", "/sys", "sysfs"), ("devtmpfs", "/dev", "devtmpfs"), ("tmpfs", "/run", "tmpfs")] {
        let _ = std::fs::create_dir_all(dst);
        let c = |s: &str| std::ffi::CString::new(s).unwrap();
        // /dev is usually mounted by the kernel already (DEVTMPFS_MOUNT); EBUSY is fine.
        unsafe {
            libc::mount(c(src).as_ptr(), c(dst).as_ptr(), c(fs).as_ptr(), 0, std::ptr::null());
        }
    }
}

/// Kernel log, so messages show up in dmesg and on the console before the panel is ours.
pub fn log(msg: &str) {
    use std::io::Write;
    match std::fs::OpenOptions::new().write(true).open("/dev/kmsg") {
        Ok(mut k) => { let _ = writeln!(k, "{msg}"); }
        Err(_) => eprintln!("{msg}"),
    }
}

/// PID 1 must never exit: log and wait for the power button to be held.
fn halt(msg: &str) -> ! {
    log(msg);
    loop {
        std::thread::sleep(std::time::Duration::from_secs(3600));
    }
}

/// Bring-up aid: copies the kernel log and the sound state to /log on the system card,
/// readable on a PC. The root filesystem is read-only, so it is remounted for the write.
fn save_log(st: &Status) {
    let c = |s: &str| std::ffi::CString::new(s).unwrap();
    let remount = |flags: libc::c_ulong| unsafe {
        libc::mount(std::ptr::null(), c("/").as_ptr(), std::ptr::null(), libc::MS_REMOUNT | flags, std::ptr::null())
    };
    if remount(0) != 0 {
        log("feather-init: cannot remount / read-write for the log");
        return;
    }
    let mut out = format!("init {:.3}s  first frame {:.3}s\nsound: {}\n\n", st.boot, st.first_frame, st.sound);
    for f in ["/proc/asound/cards", "/proc/asound/pcm"] {
        out += &format!("== {f}\n{}\n", std::fs::read_to_string(f).unwrap_or_default());
    }
    out += "== kernel log\n";
    out += &kmsg_dump();
    let _ = std::fs::create_dir_all("/log");
    let _ = std::fs::write("/log/boot.txt", out);
    unsafe { libc::sync() };
    remount(libc::MS_RDONLY);
}

/// Everything currently in the kernel's ring buffer, one message per line.
fn kmsg_dump() -> String {
    use std::io::Read;
    use std::os::unix::fs::OpenOptionsExt;
    let Ok(mut k) = std::fs::OpenOptions::new().read(true).custom_flags(libc::O_NONBLOCK).open("/dev/kmsg") else {
        return String::new();
    };
    let mut out = String::new();
    let mut rec = vec![0u8; 8192];
    // Each read returns one record "prio,seq,usec,flags;text"; EAGAIN means the end.
    while let Ok(n) = k.read(&mut rec) {
        let line = String::from_utf8_lossy(&rec[..n]);
        let (head, text) = line.split_once(';').unwrap_or(("", &line));
        let usec: f64 = head.split(',').nth(2).and_then(|u| u.parse().ok()).unwrap_or(0.0);
        out += &format!("[{:10.6}] {}", usec / 1e6, text.lines().next().unwrap_or(""));
        out.push('\n');
    }
    out
}

fn power_off() -> ! {
    log("feather-init: powering off");
    unsafe {
        libc::sync();
        libc::reboot(libc::RB_POWER_OFF);
    }
    halt("feather-init: power off failed");
}

//! feather-init: PID 1 of Feather.
//!
//! Boot: mount the cartridge (the card in slot 2), find its one ROM and run feather-play on it.
//! Exit 0 from the player means power off; a crash restarts it a few times, then a message
//! screen says what went wrong. Problems with the card (none, no ROM, several ROMs) also get a
//! message screen. Holding SELECT while booting shows the hardware test screen instead
//! (buttons, sticks, sound). SELECT + START or POWER powers off from every screen.

mod cart;
mod display;
mod input;
mod sound;
mod system;

use std::process::{Command, Stdio};
use std::time::Instant;

const PLAYER: &str = "/usr/bin/feather-play";
const CORE_DIR: &str = "/usr/lib/libretro";
const DS_EMULATOR_BIN: &str = "/usr/bin/dsperate";
const DS_CONFIG: &str = "/etc/dsperate/dsperate.ini";
/// The boot log: on the system card's data partition, so a development cycle (flash, boot,
/// read the log) needs only that card; on the cartridge when /data is missing.
/// The boot log while running: the settings partition (ext4, cheap to write during boot), copied
/// to the FEATHER partition at power-off so any PC can read it. Without the settings partition it
/// goes straight to FEATHER, else to the cartridge.
fn log_file() -> &'static str {
    if system::persistent() {
        "/data/feather-log.txt"
    } else if system::share_mounted() {
        "/feather/feather-log.txt"
    } else {
        "/cart/feather-log.txt"
    }
}
const KEY_SELECT: u16 = 0x13a;
/// At most this many restarts of a crashing game within `RESTART_WINDOW` seconds.
const MAX_RESTARTS: usize = 3;
const RESTART_WINDOW: f64 = 60.0;

fn main() {
    // /proc must be mounted before the kernel's uptime can be read.
    if std::process::id() == 1 {
        mount_basics();
    }
    display::wake();
    // The settings partition mounts while the cartridge is still being detected.
    let system = std::thread::spawn(system::start);
    let boot = uptime();
    let started = Instant::now();
    log(&format!("feather-init: started {boot:.2}s after kernel start, {:.2}s after power-on", since_power_on()));
    let pads = input::Inputs::open();
    if pads.key_held(KEY_SELECT) {
        let _ = system.join();
        hardware_test(boot, started, pads);
    }
    cartridge(boot, pads, system);
}

/// Runs the game on the card; never returns.
fn cartridge(boot: f64, pads: input::Inputs, system: std::thread::JoinHandle<()>) -> ! {
    let mounted = cart::mount();
    // Settings, the log's place and the power-off path all need /data from here on.
    let _ = system.join();
    let (title, lines) = match mounted {
        Err(e) => {
            write_log(boot, "-", &format!("no cartridge: {e}"));
            ("NO CARTRIDGE".to_string(), vec![e, "Put a game card in and restart.".into()])
        }
        Ok(dev) => {
            write_log(boot, "-", &format!("cartridge {dev}"));
            match cart::pick_rom(cart::top_folder()) {
                cart::Pick::Nothing => (
                    "NO GAME ON THE CARD".to_string(),
                    vec!["Put one .gb, .gbc, .gba or .nds file in the top folder of the card.".into()],
                ),
                cart::Pick::Several(v) => {
                    let mut lines = vec!["Keep only one of these on the card:".to_string()];
                    lines.extend(v);
                    ("MORE THAN ONE GAME".to_string(), lines)
                }
                cart::Pick::One { rom, core } => {
                    let reason = play(&rom, core);
                    ("THE GAME KEEPS CRASHING".to_string(), vec![reason])
                }
            }
        }
    };
    message_screen(&title, &lines, pads)
}

/// Runs feather-play until it exits cleanly (then powers off) or crashes too often.
/// Returns why it gave up.
fn play(rom: &str, core: &str) -> String {
    let started = Instant::now();
    let mut budget = cart::RestartBudget::new(MAX_RESTARTS, RESTART_WINDOW);
    loop {
        // The player must be the only DRM master, so feather-init holds no display here.
        let log_file = std::fs::OpenOptions::new().create(true).append(true).open(log_file());
        let ds = core == cart::DS_EMULATOR;
        let mut cmd = if ds { ds_command(rom) } else { Command::new(PLAYER) };
        if !ds {
            cmd.arg(format!("{CORE_DIR}/{core}")).arg(format!("/cart/{rom}"));
        }
        cmd.stdin(Stdio::null()).stdout(Stdio::null());
        // DSperate's lines get their arrival time (seconds since power-on) on the way to the log:
        // its own messages carry none, and they are the start-up timeline.
        let mut ds_log = None;
        if let Ok(f) = log_file {
            if ds {
                cmd.stderr(Stdio::piped());
                ds_log = Some(f);
            } else {
                cmd.stderr(f);
            }
        }
        // The panel init already switched on goes to the player as an inherited descriptor (the
        // same DRM file, so the player is master and its first commit needs no mode-set).
        // DSperate opens the display through SDL, so it gets none.
        let panel = display::take_woken();
        if let Some(f) = panel.as_ref().filter(|_| !ds) {
            use std::os::fd::AsRawFd;
            let fd = f.as_raw_fd();
            cmd.env("FEATHER_DRM_FD", fd.to_string());
            // Inheritable for this one spawn (init's copy closes right after). Not pre_exec: that
            // makes std fork through an AF_UNIX socketpair, and this kernel has no networking.
            unsafe {
                libc::fcntl(fd, libc::F_SETFD, 0);
            }
        }
        if ds {
            // DSperate leaves the mixer alone; feather-play sets the same routing itself.
            if let Err(e) = sound::route_to_speaker() {
                log(&format!("feather-init: sound routing: {e}"));
            }
            log(&format!("feather-init: starting DSperate at {:.2}s since power-on", since_power_on()));
        }
        // init must not keep the DRM file open: once the player exits, a fresh open (the
        // message screen) has to be able to become master. Closed before the spawn for DSperate,
        // which becomes master itself.
        if ds {
            drop(panel);
            let child = cmd.spawn();
            drop(cmd);
            match child {
                Ok(mut c) => {
                    if let (Some(err), Some(f)) = (c.stderr.take(), ds_log.take()) {
                        stamp_lines(err, f);
                    }
                    if let Some(reason) = run_ds(c) {
                        log(&format!("feather-init: game stopped: {reason}"));
                        append_log(&format!("feather-init: game stopped: {reason}\n"));
                        if !budget.allow(started.elapsed().as_secs_f64()) {
                            return reason;
                        }
                    }
                    continue;
                }
                Err(e) => return format!("cannot start DSperate: {e}"),
            }
        }
        let child = cmd.spawn();
        drop(panel);
        let status = child.and_then(|mut c| c.wait());
        // The Command still holds the log file (its stderr); close it before anything unmounts.
        drop(cmd);
        let reason = match status {
            Ok(st) if st.success() => power_down(),
            Ok(st) => describe_exit(&st),
            Err(e) => format!("cannot start {PLAYER}: {e}"),
        };
        log(&format!("feather-init: game stopped: {reason}"));
        append_log(&format!("feather-init: game stopped: {reason}\n"));
        if !budget.allow(started.elapsed().as_secs_f64()) {
            return reason;
        }
    }
}

/// DSperate's command line and environment. Its configuration is the read-only file in the image;
/// what it writes for itself (caches) goes to the settings partition.
fn ds_command(rom: &str) -> Command {
    let mut cmd = Command::new(DS_EMULATOR_BIN);
    cmd.arg("--config").arg(DS_CONFIG).arg(format!("/cart/{rom}"));
    let home = if system::persistent() { "/data/dsperate" } else { "/tmp" };
    let _ = std::fs::create_dir_all(home);
    let card = sound::Card::detect();
    cmd.env("HOME", home)
        .env("XDG_CONFIG_HOME", format!("{home}/config"))
        .env("XDG_CACHE_HOME", format!("{home}/cache"))
        .env("SDL_VIDEODRIVER", "kmsdrm")
        .env("SDL_AUDIODRIVER", "alsa")
        .env("AUDIODEV", format!("plughw:CARD={}", card.id))
        // KMS numbers the panels by DSI host: display 0 is the bottom panel (dsi0), 1 the top.
        // The bottom panel's gt911 is the DS touchscreen (the top one is off in the device tree).
        .env("DS_DUAL_SCREENS", "upper=1,lower=0:goodix")
        // Stage 5 baseline: DSperate's step-by-step messages, for the start-up timeline.
        .env("DS_VERBOSE", "1");
    cmd
}

/// Copies a child's output to the log, each line prefixed with when it arrived.
fn stamp_lines(from: std::process::ChildStderr, mut to: std::fs::File) {
    use std::io::{BufRead, Write};
    let _ = std::thread::Builder::new().name("dslog".into()).spawn(move || {
        for line in std::io::BufReader::new(from).split(b'\n').map_while(Result::ok) {
            let _ = writeln!(to, "[{:8.3}] {}", since_power_on(), String::from_utf8_lossy(&line));
        }
    });
}

/// Waits for DSperate. The power key (or closing the lid) asks it to stop (SIGTERM: it writes the battery save and
/// exits), then the handheld powers off. Returns why it stopped when that was not the power key.
fn run_ds(mut child: std::process::Child) -> Option<String> {
    use std::sync::atomic::{AtomicBool, Ordering};
    use std::sync::Arc;
    let pid = child.id() as libc::pid_t;
    let asked = Arc::new(AtomicBool::new(false));
    let done = Arc::new(AtomicBool::new(false));
    {
        let (asked, done) = (asked.clone(), done.clone());
        let _ = std::thread::Builder::new().name("dspower".into()).spawn(move || {
            let mut pads = input::Inputs::open();
            while !done.load(Ordering::Relaxed) {
                let power = pads.wait(100).into_iter().any(|e| {
                    matches!(e, input::Event::Key { name: "POWER", down: true } | input::Event::Switch { name: "LID", on: true })
                });
                if power && !asked.swap(true, Ordering::Relaxed) {
                    log("feather-init: power key or lid: stopping DSperate");
                    unsafe { libc::kill(pid, libc::SIGTERM) };
                    // A stuck emulator must not keep the handheld on.
                    for _ in 0..100 {
                        std::thread::sleep(std::time::Duration::from_millis(100));
                        if done.load(Ordering::Relaxed) {
                            return;
                        }
                    }
                    log("feather-init: DSperate did not stop in 10 s, killing it");
                    unsafe { libc::kill(pid, libc::SIGKILL) };
                    return;
                }
            }
        });
    }
    let status = child.wait();
    done.store(true, Ordering::Relaxed);
    if asked.load(Ordering::Relaxed) {
        if let Ok(st) = &status {
            log(&format!("feather-init: DSperate stopped ({})", describe_exit(st)));
        }
        power_down();
    }
    Some(match status {
        Ok(st) => describe_exit(&st),
        Err(e) => format!("cannot wait for DSperate: {e}"),
    })
}

fn describe_exit(st: &std::process::ExitStatus) -> String {
    use std::os::unix::process::ExitStatusExt;
    match (st.code(), st.signal()) {
        (Some(c), _) => format!("the player exited with code {c}"),
        (_, Some(s)) => format!("the player was killed by signal {s}"),
        _ => "the player stopped".into(),
    }
}

/// Shows a message until the power key or SELECT + START is pressed, then powers off.
fn message_screen(title: &str, lines: &[String], mut pads: input::Inputs) -> ! {
    log(&format!("feather-init: {title}: {}", lines.join(" | ")));
    append_log(&format!("feather-init: {title}: {}\n", lines.join(" | ")));
    let mut screen = match display::Screen::open() {
        Ok(s) => s,
        Err(e) => halt(&format!("feather-init: no display: {e}")),
    };
    screen.message(title, lines);
    let (mut select, mut start) = (false, false);
    loop {
        for ev in pads.wait(500) {
            if let input::Event::Key { name, down } = ev {
                match name {
                    "SELECT" => select = down,
                    "START" => start = down,
                    "POWER" if down => power_down(),
                    _ => {}
                }
            }
            if let input::Event::Switch { name: "LID", on: true } = ev {
                power_down();
            }
        }
        if select && start {
            power_down();
        }
    }
}

/// The stage-1 bring-up screen: test pattern, a tone, every button and stick event.
fn hardware_test(boot: f64, started: Instant, mut pads: input::Inputs) -> ! {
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
    if cart::mount().is_ok() {
        write_log(status.boot, &format!("{:.3}s", status.first_frame), &format!("hardware test, sound: {}", status.sound));
    }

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
                // Listed like a key, so the lid can be checked here (no power-off on this screen).
                input::Event::Switch { name, on } => {
                    status.last.insert(0, format!("{name} {}", if on { "CLOSED" } else { "OPEN" }));
                    status.last.truncate(8);
                }
            }
        }
        screen.draw(&status);
        if select && start {
            power_down();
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
    // Without a console the kernel starts init with descriptors 0-2 closed, and the next files
    // opened would take those numbers, where a child's stdin/stdout/stderr later land on them.
    let null = std::ffi::CString::new("/dev/null").unwrap();
    for fd in 0..3 {
        unsafe {
            if libc::fcntl(fd, libc::F_GETFD) == -1 {
                let n = libc::open(null.as_ptr(), libc::O_RDWR);
                if n >= 0 && n != fd {
                    libc::dup2(n, fd);
                    libc::close(n);
                }
            }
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

/// Boot log on the cartridge card (the system card stays read-only): timings, the sound cards
/// and the kernel log. feather-play appends its messages to the same file.
fn write_log(boot: f64, first_frame: &str, what: &str) {
    let mut out = format!("init {boot:.3}s  first frame {first_frame}\n{what}\n\n");
    out += &format!("== sound cards\n{}\n\n", sound::card_ids().join(" "));
    out += "== u-boot bootstage (ms since power-on; accum = duration)\n";
    out += &bootstage();
    out += "== spl bootstage (ms on SPL's timer; TF-A restarts the counter Linux sees)\n";
    out += &spl_bootstage();
    out += "== bound drivers (bus device driver)\n";
    out += &bound_drivers();
    out += "== kernel log\n";
    out += &kmsg_dump();
    out += "== feather\n";
    let _ = std::fs::write(log_file(), out);
}

fn append_log(line: &str) {
    use std::io::Write;
    if let Ok(mut f) = std::fs::OpenOptions::new().append(true).open(log_file()) {
        let _ = f.write_all(line.as_bytes());
    }
}

/// U-Boot's boot timings from the device tree (/bootstage, CONFIG_BOOTSTAGE_FDT), in boot order.
fn bootstage() -> String {
    let dir = std::path::Path::new("/proc/device-tree/bootstage");
    let mut recs = Vec::new();
    for e in std::fs::read_dir(dir).into_iter().flatten().flatten() {
        let p = e.path();
        let name = std::fs::read(p.join("name")).map(|n| String::from_utf8_lossy(&n).trim_end_matches('\0').to_string()).unwrap_or_default();
        for kind in ["mark", "accum"] {
            if let Ok(b) = std::fs::read(p.join(kind)) {
                if b.len() == 4 {
                    let us = u32::from_be_bytes([b[0], b[1], b[2], b[3]]);
                    recs.push((kind == "accum", us, format!("{:9.1} {kind} {name}\n", us as f64 / 1000.0)));
                }
            }
        }
    }
    // Marks in time order, then the durations.
    recs.sort_by_key(|r| (r.0, r.1));
    recs.into_iter().map(|r| r.2).collect()
}

/// SPL's boot timings, stashed in RAM before it jumps to TF-A (U-Boot's bootstage_stash():
/// a 20-byte header, 32-byte records, then the names). TF-A restarts the system counter, so
/// these are the only times from before it.
fn spl_bootstage() -> String {
    const ADDR: u64 = 0x0f00_0000;
    const MAGIC: u32 = 0xb007_57a3;
    let mut buf = vec![0u8; 4096];
    let Ok(f) = std::fs::File::open("/dev/mem") else { return "no /dev/mem\n".into() };
    use std::os::unix::fs::FileExt;
    if f.read_exact_at(&mut buf, ADDR).is_err() {
        return "cannot read the stash\n".into();
    }
    parse_bootstage_stash(&buf).unwrap_or_else(|| {
        let magic = u32::from_le_bytes(buf[12..16].try_into().unwrap());
        format!("no stash (magic {magic:#x}, want {MAGIC:#x})\n")
    })
}

/// Decodes a bootstage stash; None if it is not one.
pub fn parse_bootstage_stash(buf: &[u8]) -> Option<String> {
    let u32_at = |o: usize| buf.get(o..o + 4).map(|b| u32::from_le_bytes(b.try_into().unwrap()));
    let u64_at = |o: usize| buf.get(o..o + 8).map(|b| u64::from_le_bytes(b.try_into().unwrap()));
    if u32_at(12)? != 0xb007_57a3 {
        return None;
    }
    let count = u32_at(4)? as usize;
    if count > 64 {
        return None;
    }
    let mut names = buf.get(20 + count * 32..)?.split(|&b| b == 0);
    let mut out = String::new();
    for i in 0..count {
        let r = 20 + i * 32;
        let (time, start) = (u64_at(r)?, u32_at(r + 8)?);
        let name = String::from_utf8_lossy(names.next()?).into_owned();
        let kind = if start != 0 { "accum" } else { "mark" };
        out += &format!("{:9.1} {kind} {name}\n", time as f64 / 1000.0);
    }
    Some(out)
}

/// Every device that has a driver, as "bus device driver" lines: what the kernel config must keep.
fn bound_drivers() -> String {
    let mut lines = Vec::new();
    for bus in std::fs::read_dir("/sys/bus").into_iter().flatten().flatten() {
        let bus_name = bus.file_name().to_string_lossy().into_owned();
        for dev in std::fs::read_dir(bus.path().join("devices")).into_iter().flatten().flatten() {
            if let Ok(drv) = std::fs::read_link(dev.path().join("driver")) {
                let drv = drv.file_name().map(|d| d.to_string_lossy().into_owned()).unwrap_or_default();
                lines.push(format!("{bus_name} {} {drv}\n", dev.file_name().to_string_lossy()));
            }
        }
    }
    lines.sort();
    lines.concat()
}

/// Seconds since the SoC's generic timer started, which is at power-on: covers the boot ROM,
/// TPL/SPL, TF-A and U-Boot as well as the kernel.
pub fn since_power_on() -> f64 {
    #[cfg(target_arch = "aarch64")]
    {
        let (cnt, frq): (u64, u64);
        // SAFETY: reading the virtual counter and its frequency has no side effects; Linux
        // enables EL0 access for the vDSO.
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

/// Unmounts the cartridge cleanly and powers off.
fn power_down() -> ! {
    // A card that has a feather-log.txt in its top folder gets this session's log at power-off
    // (opt-in per card, for development: the log is read on a PC with no other system booted).
    let cart_log = "/cart/feather-log.txt";
    if log_file() != cart_log && std::path::Path::new(cart_log).exists() {
        let _ = std::fs::copy(log_file(), cart_log);
    }
    let cart = cart::unmount();
    system::shutdown(&cart);
    power_off()
}

fn power_off() -> ! {
    log("feather-init: powering off");
    unsafe {
        libc::sync();
        libc::reboot(libc::RB_POWER_OFF);
    }
    halt("feather-init: power off failed");
}

#[cfg(test)]
mod stash_tests {
    #[test]
    fn decodes_a_bootstage_stash() {
        let mut b = vec![0u8; 20];
        b[4..8].copy_from_slice(&2u32.to_le_bytes());
        b[12..16].copy_from_slice(&0xb007_57a3u32.to_le_bytes());
        for (t, s) in [(105_200u64, 0u32), (18_300, 1)] {
            let mut r = [0u8; 32];
            r[0..8].copy_from_slice(&t.to_le_bytes());
            r[8..12].copy_from_slice(&s.to_le_bytes());
            b.extend_from_slice(&r);
        }
        b.extend_from_slice(b"SPL\0dm_spl\0");
        let out = super::parse_bootstage_stash(&b).unwrap();
        assert_eq!(out, "    105.2 mark SPL\n     18.3 accum dm_spl\n");
        b[12] = 0;
        assert!(super::parse_bootstage_stash(&b).is_none());
    }
}

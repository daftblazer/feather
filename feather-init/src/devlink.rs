//! The log, live over USB: the kernel's messages (feather-init's own included) and the players'
//! lines, streamed to /dev/ttyGS0, the serial gadget on the RG DS's USB-C port. A PC with the cable
//! in reads it as /dev/ttyACM*, so testing needs no trip of the cartridge to the PC. Without the
//! gadget (the RG353VS kernel has no USB) this gives up after a few seconds and costs nothing.
//! A development aid: stage 8 decides whether release builds keep it.

use std::collections::VecDeque;
use std::io::{Read, Write};
use std::sync::{Condvar, Mutex};
use std::time::{Duration, Instant};

const PORT: &str = "/dev/ttyGS0";
/// Lines held while no PC reads; the oldest go first past this.
const MAX_QUEUED_BYTES: usize = 1 << 20;

struct Queue {
    lines: VecDeque<String>,
    bytes: usize,
    off: bool,
}

static QUEUE: Mutex<Queue> = Mutex::new(Queue { lines: VecDeque::new(), bytes: 0, off: false });
static READY: Condvar = Condvar::new();

/// One line (without its newline) for the PC.
pub fn send(line: String) {
    let mut q = QUEUE.lock().unwrap_or_else(|e| e.into_inner());
    if q.off {
        return;
    }
    q.bytes += line.len() + 1;
    q.lines.push_back(line);
    while q.bytes > MAX_QUEUED_BYTES {
        let Some(old) = q.lines.pop_front() else { break };
        q.bytes -= old.len() + 1;
    }
    READY.notify_one();
}

/// Starts the kernel-log reader and the writer to the USB port.
pub fn start() {
    let _ = std::thread::Builder::new().name("devlink-kmsg".into()).spawn(read_kmsg);
    let _ = std::thread::Builder::new().name("devlink".into()).spawn(write_port);
}

/// Every kernel record from boot on, then each new one, as `[seconds] message`.
fn read_kmsg() {
    let Ok(mut k) = std::fs::File::open("/dev/kmsg") else { return };
    let mut rec = vec![0u8; 8192];
    loop {
        match k.read(&mut rec) {
            Ok(0) => return,
            Ok(n) => {
                if let Some(line) = format_record(&rec[..n]) {
                    send(line);
                }
            }
            // EPIPE: records were overwritten before they were read; carry on from the next.
            Err(e) if e.raw_os_error() == Some(libc_epipe()) => continue,
            Err(_) => return,
        }
    }
}

const fn libc_epipe() -> i32 {
    32
}

/// A /dev/kmsg record ("prio,seq,usec,flags;text\n" plus " KEY=value" lines) as dmesg shows it.
fn format_record(rec: &[u8]) -> Option<String> {
    let rec = String::from_utf8_lossy(rec);
    let (head, rest) = rec.split_once(';')?;
    let usec: u64 = head.split(',').nth(2)?.parse().ok()?;
    let text = rest.lines().next().unwrap_or("").trim_end();
    if text.is_empty() {
        return None;
    }
    Some(format!("[{:5}.{:06}] {}", usec / 1_000_000, usec % 1_000_000, text))
}

/// How long a line may wait for the port to take it before the port is closed and opened again.
/// After quick unplug/replug cycles the gadget's port can stop taking data for good while the PC
/// still reads (seen on the RG353VS); a fresh open recovers it.
const STUCK: Duration = Duration::from_secs(3);

fn open_port() -> std::io::Result<std::fs::File> {
    use std::os::unix::fs::OpenOptionsExt;
    std::fs::OpenOptions::new().write(true).custom_flags(libc::O_NONBLOCK | libc::O_NOCTTY).open(PORT)
}

/// Writes all of `data`, waiting for room at most `STUCK` in all.
fn write_line(port: &mut std::fs::File, data: &[u8]) -> Result<(), ()> {
    use std::os::fd::AsRawFd;
    let start = Instant::now();
    let mut rest = data;
    while !rest.is_empty() {
        match port.write(rest) {
            Ok(n) => rest = &rest[n..],
            Err(e) if e.kind() == std::io::ErrorKind::WouldBlock => {
                let left = STUCK.saturating_sub(start.elapsed());
                if left.is_zero() {
                    return Err(());
                }
                let mut pfd = libc::pollfd { fd: port.as_raw_fd(), events: libc::POLLOUT, revents: 0 };
                // SAFETY: one valid pollfd for the duration of the call.
                unsafe { libc::poll(&mut pfd, 1, left.as_millis().min(1000) as i32) };
            }
            Err(e) if e.kind() == std::io::ErrorKind::Interrupted => {}
            Err(_) => return Err(()),
        }
    }
    Ok(())
}

fn write_port() {
    // The gadget's port exists from early boot when the kernel has it.
    let since = Instant::now();
    let mut port = loop {
        match open_port() {
            Ok(p) => break p,
            Err(_) if since.elapsed() < Duration::from_secs(5) => std::thread::sleep(Duration::from_millis(100)),
            Err(_) => {
                let mut q = QUEUE.lock().unwrap_or_else(|e| e.into_inner());
                q.off = true;
                q.lines.clear();
                q.bytes = 0;
                return;
            }
        }
    };
    loop {
        let mut line = {
            let mut q = QUEUE.lock().unwrap_or_else(|e| e.into_inner());
            while q.lines.is_empty() {
                q = READY.wait(q).unwrap_or_else(|e| e.into_inner());
            }
            let l = q.lines.pop_front().unwrap_or_default();
            q.bytes -= l.len() + 1;
            l
        };
        line.push('\n');
        // No PC reading, or a port that stopped taking data: start over with a fresh open, and
        // keep the line for the next try (the queue still drops the oldest past its cap).
        if write_line(&mut port, line.as_bytes()).is_err() {
            line.pop();
            {
                let mut q = QUEUE.lock().unwrap_or_else(|e| e.into_inner());
                q.bytes += line.len() + 1;
                q.lines.push_front(line);
            }
            std::thread::sleep(Duration::from_millis(200));
            if let Ok(p) = open_port() {
                port = p;
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn kmsg_record_reads_like_dmesg() {
        assert_eq!(
            format_record(b"6,339,5140900,-;feather-init: started 0.48s after kernel start\n SUBSYSTEM=x\n").as_deref(),
            Some("[    5.140900] feather-init: started 0.48s after kernel start")
        );
        assert_eq!(format_record(b"6,1,0,-;\n"), None);
        assert_eq!(format_record(b"garbage"), None);
    }
}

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

fn write_port() {
    // The gadget's port exists from early boot when the kernel has it.
    let since = Instant::now();
    let mut port = loop {
        match std::fs::OpenOptions::new().write(true).open(PORT) {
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
        let line = {
            let mut q = QUEUE.lock().unwrap_or_else(|e| e.into_inner());
            while q.lines.is_empty() {
                q = READY.wait(q).unwrap_or_else(|e| e.into_inner());
            }
            let l = q.lines.pop_front().unwrap_or_default();
            q.bytes -= l.len() + 1;
            l
        };
        // Blocks while no PC reads (only this thread waits).
        if port.write_all(line.as_bytes()).and_then(|_| port.write_all(b"\n")).is_err() {
            std::thread::sleep(Duration::from_millis(200));
            if let Ok(p) = std::fs::OpenOptions::new().write(true).open(PORT) {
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

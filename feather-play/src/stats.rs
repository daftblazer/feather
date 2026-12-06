//! The statistics lines in the log: every `STATS_SECS` the frame times, the audio ring, and the
//! CPU and battery state.

use std::time::{Duration, Instant};

/// Seconds between the statistics lines in the log.
const STATS_SECS: f64 = 10.0;
pub const CPUFREQ: &str = "/sys/devices/system/cpu/cpufreq/policy0";

/// What the frames did since the last line.
pub struct FrameStats {
    since: Instant,
    frames: u64,
    worst: Duration,
    run_sum: Duration,
    run_max: Duration,
    show_max: Duration,
    late: u32,
}

impl FrameStats {
    pub fn new() -> FrameStats {
        FrameStats { since: Instant::now(), frames: 0, worst: Duration::ZERO, run_sum: Duration::ZERO, run_max: Duration::ZERO, show_max: Duration::ZERO, late: 0 }
    }

    /// One frame: `ran` in the core, `show` getting it to the display, `took` in all; `late` when
    /// it went over its budget.
    pub fn frame(&mut self, ran: Duration, show: Duration, took: Duration, late: bool) {
        self.frames += 1;
        self.run_sum += ran;
        self.run_max = self.run_max.max(ran);
        self.show_max = self.show_max.max(show);
        self.worst = self.worst.max(took);
        self.late += late as u32;
    }

    /// Prints the two lines when due, with the audio part from `audio`, and starts over.
    pub fn report(&mut self, audio: impl FnOnce() -> String) {
        if self.since.elapsed().as_secs_f64() < STATS_SECS {
            return;
        }
        eprintln!("feather-play: stats frames {}, worst frame {:.1} ms, {}", self.frames, self.worst.as_secs_f64() * 1000.0, audio());
        eprintln!(
            "feather-play: core avg {:.2} ms, max {:.2} ms; display max {:.2} ms; late {}; cpu {}",
            self.run_sum.as_secs_f64() * 1000.0 / self.frames.max(1) as f64,
            self.run_max.as_secs_f64() * 1000.0,
            self.show_max.as_secs_f64() * 1000.0,
            self.late,
            cpu_state()
        );
        *self = FrameStats::new();
    }
}

/// The CPU's governor, current clock and the time spent at each clock so far, for the log.
fn cpu_state() -> String {
    let rd = |f: &str| std::fs::read_to_string(format!("{CPUFREQ}/{f}")).map(|s| s.trim().replace('\n', " ")).unwrap_or_else(|_| "?".into());
    format!("{} {} kHz, time_in_state [{}]; {}", rd("scaling_governor"), rd("scaling_cur_freq"), rd("stats/time_in_state"), battery())
}

/// Battery draw from the PMIC's fuel gauge (the RK817 reports current_avg/voltage_avg, in uA and
/// uV), for the log.
fn battery() -> String {
    let Ok(dir) = std::fs::read_dir("/sys/class/power_supply") else { return "battery ?".into() };
    for e in dir.flatten() {
        let rd = |f: &str| std::fs::read_to_string(e.path().join(f)).ok().and_then(|s| s.trim().parse::<f64>().ok());
        if let (Some(i), Some(v)) = (rd("current_avg").or(rd("current_now")), rd("voltage_avg").or(rd("voltage_now"))) {
            let status = std::fs::read_to_string(e.path().join("status")).unwrap_or_default();
            return format!("battery {:.0} mA at {:.2} V = {:.2} W ({})", i / 1000.0, v / 1e6, (i / 1e6 * v / 1e6).abs(), status.trim());
        }
    }
    "battery ?".into()
}

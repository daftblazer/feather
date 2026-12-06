//! The speaker for both backends: the ALSA output (`audio`) opened on a thread of its own while
//! the game starts, the rate trim kept across runs, and the audio part of the statistics line.

use crate::audio::{Audio, AudioStats};
use std::thread::JoinHandle;
use std::time::Instant;

/// The audio rate trim this device's clocks need (learned by DRC), kept on the settings partition
/// so the next game starts without the pops of relearning it. Device-specific, not game-specific,
/// but tied to the panel refresh it was learned at: most of it is the panel's real rate against the
/// one the player was told, so a trim from another refresh (a retuned panel mode) starts over at 0.
const TRIM_FILE: &str = "/data/audio-trim";
/// Kept once it has settled (after this long), and again when it moves by more than `TRIM_KEEP_DELTA`.
const TRIM_SETTLE_SECS: f64 = 60.0;
const TRIM_KEEP_DELTA: f64 = 0.0005;
/// How close (Hz) the refresh must be to the one a kept trim was learned at.
const TRIM_SAME_REFRESH: f64 = 0.005;
/// The output's rate, for the log's DRC percentage.
const OUT_RATE: f64 = 48_000.0;

/// The kept trim from `text` ("trim refresh_hz"), if it was learned at `refresh_hz`.
fn parse_trim(text: &str, refresh_hz: f64) -> f64 {
    let mut it = text.split_whitespace().map(|v| v.parse::<f64>().ok());
    match (it.next().flatten(), it.next().flatten()) {
        (Some(trim), Some(at)) if (at - refresh_hz).abs() < TRIM_SAME_REFRESH => trim,
        _ => 0.0,
    }
}

fn load_trim(refresh_hz: f64) -> f64 {
    std::fs::read_to_string(TRIM_FILE).map(|s| parse_trim(&s, refresh_hz)).unwrap_or(0.0)
}

fn keep_trim(trim: f64, refresh_hz: f64) {
    let tmp = format!("{TRIM_FILE}.tmp");
    if std::fs::write(&tmp, format!("{trim:.6} {refresh_hz:.6}\n")).is_ok() {
        let _ = std::fs::rename(&tmp, TRIM_FILE);
    }
}

pub struct Sound {
    /// `rate`, the samples' rate per second of wall time.
    rate: f64,
    opening: Option<JoinHandle<Result<Audio, String>>>,
    audio: Option<Audio>,
    kept_trim: f64,
    refresh_hz: f64,
    started: Instant,
}

impl Sound {
    /// Opening the sound powers the codec and the speaker amps up (~0.15 s of fixed delays on the
    /// RG DS): on its own thread, so the first frame does not wait. `rate` is the rate the game's
    /// samples arrive at, per second of wall time; `refresh_hz` the panel's.
    pub fn start(rate: f64, refresh_hz: f64) -> Sound {
        let kept_trim = load_trim(refresh_hz);
        let opening = Some(std::thread::spawn(move || Audio::open(rate, kept_trim)));
        Sound { rate, opening, audio: None, kept_trim, refresh_hz, started: Instant::now() }
    }

    /// The output once it is open (None until then: the game's sound is dropped meanwhile).
    pub fn output(&mut self) -> Option<&mut Audio> {
        if self.opening.as_ref().is_some_and(|t| t.is_finished()) {
            match self.opening.take().unwrap().join() {
                Ok(Ok(a)) => {
                    eprintln!("feather-play: sound on at {:.2}s since power-on", crate::since_power_on());
                    self.audio = Some(a);
                }
                Ok(Err(e)) => eprintln!("feather-play: no sound: {e}"),
                Err(_) => eprintln!("feather-play: no sound: the opening thread panicked"),
            }
        }
        self.audio.as_mut()
    }

    /// The audio part of the statistics line; also keeps the trim once it has settled.
    pub fn stats_line(&mut self) -> String {
        let Some(s) = self.audio.as_mut() else { return "no audio".into() };
        let AudioStats { underruns, min_fill, max_fill } = s.take_stats();
        let trim = s.trim();
        if self.started.elapsed().as_secs_f64() >= TRIM_SETTLE_SECS && (trim - self.kept_trim).abs() > TRIM_KEEP_DELTA {
            keep_trim(trim, self.refresh_hz);
            self.kept_trim = trim;
        }
        format!(
            "underruns {underruns}, ring {min_fill}..{max_fill} frames, drc {:+.3}% (trim {:+.3}%)",
            (s.step / (self.rate / OUT_RATE) - 1.0) * 100.0,
            trim * 100.0
        )
    }
}

#[cfg(test)]
mod tests {
    use super::parse_trim;

    #[test]
    fn a_trim_holds_only_at_its_refresh() {
        assert_eq!(parse_trim("-0.007470 59.826772\n", 59.826772), -0.00747);
        assert_eq!(parse_trim("-0.007470 60.000000\n", 59.826772), 0.0);
        assert_eq!(parse_trim("-0.007470\n", 60.0), 0.0); // from before the refresh was kept
        assert_eq!(parse_trim("", 60.0), 0.0);
    }
}

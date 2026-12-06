//! The RK817 speaker through ALSA.
//!
//! The emulator thread resamples the core's audio to the codec's rate and pushes it into a ring
//! buffer; a thread of its own owns the PCM and drains the ring in small periods. The resampling
//! ratio follows the ring's fill level (dynamic rate control), so the audio neither drains nor
//! overflows while the display sets the pace. A ring that runs dry plays silence for that period;
//! the stream itself is never restarted.

use alsa::mixer::{Mixer, SelemChannelId};
use alsa::pcm::{Access, Format, HwParams, PCM};
use alsa::Direction;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, MutexGuard};
use std::thread::JoinHandle;

/// A sound card Feather knows: the RK817 codec, wired differently on each board.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Card {
    /// ALSA card id (the card name without punctuation).
    pub id: &'static str,
    /// The codec's "Playback Mux" item that reaches the speaker: the RG353VS drives its speaker
    /// from the codec's class-D output ("SPK"); the RG DS feeds its amplifiers from the
    /// headphone outputs ("HP", the codec's default).
    pub mux_item: &'static str,
}

const KNOWN_CARDS: [Card; 2] = [Card { id: "rk817int", mux_item: "SPK" }, Card { id: "rk817ext", mux_item: "HP" }];

/// The ids of the sound cards the kernel registered (/sys/class/sound/cardN/id, e.g. `rk817ext`;
/// sysfs, because the kernel is built without ALSA's /proc files).
pub fn card_ids() -> Vec<String> {
    let mut ids: Vec<String> = std::fs::read_dir("/sys/class/sound")
        .map(|d| {
            d.flatten()
                .filter(|e| e.file_name().to_string_lossy().starts_with("card"))
                .filter_map(|e| std::fs::read_to_string(e.path().join("id")).ok())
                .map(|s| s.trim().to_string())
                .collect()
        })
        .unwrap_or_default();
    ids.sort();
    ids
}

/// The known card among `ids`; the RG353VS one when none is.
pub fn pick_card(ids: &[String]) -> Card {
    KNOWN_CARDS.into_iter().find(|c| ids.iter().any(|i| i == c.id)).unwrap_or(KNOWN_CARDS[0])
}

fn detect_card() -> Card {
    pick_card(&card_ids())
}
/// The codec's rate; the core's audio is resampled to it in `Audio::push`.
const OUT_RATE: u32 = 48_000;
/// ALSA's own buffer: the ring's content is what is left of the latency budget.
const BUFFER_US: u32 = 60_000;
const PERIOD_US: u32 = 10_000;
/// Ring size in stereo frames (80 ms) and the fill level DRC steers towards (half).
const RING_FRAMES: usize = 3840;
const TARGET_FRAMES: usize = RING_FRAMES / 2;
/// The largest deviation of the resampling ratio from nominal for the fill error alone.
const MAX_DRC: f64 = 0.005;
/// The largest learned trim on top: the device's steady rate mismatch (codec clock vs 48 kHz,
/// real refresh vs the core's frame rate). The RG DS needs about 0.5-1%, more than `MAX_DRC`
/// alone covers, so without the trim its ring ran dry ~2 times a second (audible pops).
const MAX_TRIM: f64 = 0.015;
/// Per push, the fill error's share added to the trim. With the proportional part, the ring
/// (800 output frames per push at 60 Hz, error 1.0 = 1920 frames) is a second-order loop:
/// this gain makes it damped (~0.7) and settled in ~20 s.
const TRIM_GAIN: f64 = 5e-6;

/// Fixed-size ring of interleaved S16 stereo samples, with the statistics of a reporting interval.
pub struct Ring {
    buf: Vec<i16>,
    read: usize,
    len: usize,
    /// Set once the first samples arrived, so the start-up silence is not counted as underruns.
    primed: bool,
    pub underruns: u64,
    pub min_fill: usize,
    pub max_fill: usize,
}

impl Ring {
    pub fn new(frames: usize) -> Ring {
        Ring { buf: vec![0; frames * 2], read: 0, len: 0, primed: false, underruns: 0, min_fill: frames, max_fill: 0 }
    }

    pub fn frames(&self) -> usize {
        self.len / 2
    }

    /// Appends what fits; returns the number of frames dropped because the ring was full.
    pub fn push(&mut self, samples: &[i16]) -> usize {
        let room = self.buf.len() - self.len;
        let take = room.min(samples.len()) & !1;
        let start = (self.read + self.len) % self.buf.len();
        let first = take.min(self.buf.len() - start);
        self.buf[start..start + first].copy_from_slice(&samples[..first]);
        self.buf[..take - first].copy_from_slice(&samples[first..take]);
        self.len += take;
        self.note_fill();
        (samples.len() - take) / 2
    }

    /// Fills `out` with the oldest samples and the rest with silence. Returns how many frames were
    /// real; a short count after start-up is an underrun.
    pub fn pop(&mut self, out: &mut [i16]) -> usize {
        // Silence until the ring first reaches half its size (the fill DRC aims for): the game's
        // first frames come slowly (the recompiler warms up), and playing the first samples at
        // once ran dry in the first second of every game.
        if !self.primed {
            if self.frames() * 2 < self.buf.len() / 2 {
                out.fill(0);
                return 0;
            }
            self.primed = true;
        }
        let take = self.len.min(out.len()) & !1;
        let first = take.min(self.buf.len() - self.read);
        out[..first].copy_from_slice(&self.buf[self.read..self.read + first]);
        out[first..take].copy_from_slice(&self.buf[..take - first]);
        out[take..].fill(0);
        self.read = (self.read + take) % self.buf.len();
        self.len -= take;
        if take < out.len() && self.primed {
            self.underruns += 1;
        }
        self.note_fill();
        take / 2
    }

    fn note_fill(&mut self) {
        let f = self.frames();
        self.min_fill = self.min_fill.min(f);
        self.max_fill = self.max_fill.max(f);
    }

    /// Statistics since the last call.
    fn take_stats(&mut self) -> AudioStats {
        let s = AudioStats { underruns: self.underruns, min_fill: self.min_fill, max_fill: self.max_fill };
        self.underruns = 0;
        self.min_fill = self.frames();
        self.max_fill = self.frames();
        s
    }
}

#[derive(Debug, Clone, Copy)]
pub struct AudioStats {
    pub underruns: u64,
    pub min_fill: usize,
    pub max_fill: usize,
}

/// Dynamic rate control: input frames consumed per output frame, from the nominal ratio
/// `in_rate / out_rate`. A proportional part (at most ±`MAX_DRC`) follows how far the ring is
/// from its target; a slowly learned trim (at most ±`MAX_TRIM`) takes the steady mismatch, so
/// the proportional part keeps its range for jitter. A fuller ring consumes input faster
/// (fewer output frames per input frame), draining it; an emptier one the opposite.
#[derive(Default)]
pub struct Drc {
    pub trim: f64,
}

impl Drc {
    pub fn with_trim(trim: f64) -> Drc {
        Drc { trim: if trim.is_finite() { trim.clamp(-MAX_TRIM, MAX_TRIM) } else { 0.0 } }
    }

    pub fn step(&mut self, nominal: f64, fill: usize, target: usize, capacity: usize) -> f64 {
        let err = ((fill as f64 - target as f64) / (capacity as f64 / 2.0)).clamp(-1.0, 1.0);
        self.trim = (self.trim + err * TRIM_GAIN).clamp(-MAX_TRIM, MAX_TRIM);
        nominal * (1.0 + err * MAX_DRC + self.trim)
    }
}

/// Linear-interpolating stereo resampler that keeps its position between calls.
pub struct Resampler {
    /// Position of the next output sample, in input frames after `last`.
    pos: f64,
    last: [i16; 2],
}

impl Resampler {
    pub fn new() -> Resampler {
        Resampler { pos: 0.0, last: [0, 0] }
    }

    /// Resamples `input` (interleaved stereo) with `step` input frames per output frame.
    pub fn process(&mut self, input: &[i16], step: f64, out: &mut Vec<i16>) {
        let n = input.len() / 2;
        if n == 0 {
            return;
        }
        // Frame 0 of the virtual signal is the last frame of the previous call, 1..=n the input.
        let at = |i: usize, c: usize| -> f64 { if i == 0 { self.last[c] as f64 } else { input[(i - 1) * 2 + c] as f64 } };
        while self.pos < n as f64 {
            let i = self.pos as usize;
            let f = self.pos - i as f64;
            for c in 0..2 {
                out.push((at(i, c) * (1.0 - f) + at(i + 1, c) * f) as i16);
            }
            self.pos += step;
        }
        self.pos -= n as f64;
        self.last = [input[(n - 1) * 2], input[(n - 1) * 2 + 1]];
    }
}

fn lock(m: &Mutex<Ring>) -> MutexGuard<'_, Ring> {
    m.lock().unwrap_or_else(|e| e.into_inner())
}

pub struct Audio {
    ring: Arc<Mutex<Ring>>,
    stop: Arc<AtomicBool>,
    thread: Option<JoinHandle<()>>,
    resampler: Resampler,
    nominal: f64,
    drc: Drc,
    scratch: Vec<i16>,
    /// The step of the latest push, for the statistics line.
    pub step: f64,
}

/// Unmutes the playback controls and points the DAC at what feeds the speaker (the RK817 defaults
/// to the headphone outputs). The volume is feather-init's business.
fn set_mixer() -> Result<(), String> {
    let card = detect_card();
    let mixer = Mixer::new(&format!("hw:CARD={}", card.id), false).map_err(|e| format!("mixer: {e}"))?;
    for elem in mixer.iter() {
        let Some(se) = alsa::mixer::Selem::new(elem) else { continue };
        if se.has_playback_switch() {
            let _ = se.set_playback_switch_all(1);
        }
        if se.is_enumerated() && se.get_id().get_name().ok() == Some("Playback Mux") {
            let item = se.iter_enum().ok().and_then(|items| items.flatten().position(|i| i == card.mux_item));
            if let Some(idx) = item {
                let _ = se.set_enum_item(SelemChannelId::mono(), idx as u32);
            }
        }
    }
    Ok(())
}

/// Opens the codec for 48 kHz S16 stereo; returns the PCM and its period size in frames.
fn open_pcm() -> Result<(PCM, usize), String> {
    let mut last = String::new();
    let id = detect_card().id;
    // Raw hardware first, the converting plug layer if the codec refuses the parameters.
    for name in [format!("hw:CARD={id}"), format!("plughw:CARD={id}")] {
        match try_open(&name) {
            Ok(r) => return Ok(r),
            Err(e) => last = format!("{name}: {e}"),
        }
    }
    Err(last)
}

fn try_open(name: &str) -> Result<(PCM, usize), String> {
    let pcm = PCM::new(name, Direction::Playback, false).map_err(|e| format!("pcm: {e}"))?;
    let period;
    {
        let hw = HwParams::any(&pcm).map_err(|e| e.to_string())?;
        hw.set_channels(2).map_err(|e| format!("channels: {e}"))?;
        hw.set_rate(OUT_RATE, alsa::ValueOr::Nearest).map_err(|e| format!("rate: {e}"))?;
        hw.set_format(Format::s16()).map_err(|e| format!("format: {e}"))?;
        hw.set_access(Access::RWInterleaved).map_err(|e| e.to_string())?;
        hw.set_buffer_time_near(BUFFER_US, alsa::ValueOr::Nearest).map_err(|e| format!("buffer: {e}"))?;
        hw.set_period_time_near(PERIOD_US, alsa::ValueOr::Nearest).map_err(|e| format!("period: {e}"))?;
        pcm.hw_params(&hw).map_err(|e| format!("hw params: {e}"))?;
        let rate = hw.get_rate().map_err(|e| e.to_string())?;
        if rate != OUT_RATE {
            return Err(format!("the codec runs at {rate} Hz"));
        }
        let buffer = hw.get_buffer_size().map_err(|e| e.to_string())?;
        period = hw.get_period_size().map_err(|e| e.to_string())? as usize;
        let sw = pcm.sw_params_current().map_err(|e| e.to_string())?;
        // Start once the buffer is full of the silence written below.
        sw.set_start_threshold(buffer).map_err(|e| e.to_string())?;
        pcm.sw_params(&sw).map_err(|e| format!("sw params: {e}"))?;
    }
    Ok((pcm, period))
}

fn drain_loop(pcm: PCM, period: usize, ring: Arc<Mutex<Ring>>, stop: Arc<AtomicBool>) {
    let Ok(io) = pcm.io_i16() else { return };
    let mut chunk = vec![0i16; period * 2];
    while !stop.load(Ordering::Relaxed) {
        lock(&ring).pop(&mut chunk);
        let mut rest = &chunk[..];
        while !rest.is_empty() {
            match io.writei(rest) {
                Ok(frames) => rest = &rest[frames * 2..],
                Err(e) => {
                    // The kernel side ran dry (this thread was starved): restart and carry on.
                    lock(&ring).underruns += 1;
                    if pcm.try_recover(e, true).is_err() {
                        return;
                    }
                }
            }
        }
    }
}

impl Audio {
    /// `rate` is the core's sample rate.
    /// `trim`: the rate trim learned on an earlier run (see `Drc`), so the start has no pops.
    pub fn open(rate: f64, trim: f64) -> Result<Audio, String> {
        set_mixer()?;
        let (pcm, period) = open_pcm()?;
        let ring = Arc::new(Mutex::new(Ring::new(RING_FRAMES)));
        let stop = Arc::new(AtomicBool::new(false));
        let thread = {
            let (ring, stop) = (ring.clone(), stop.clone());
            std::thread::Builder::new()
                .name("audio".into())
                .spawn(move || drain_loop(pcm, period, ring, stop))
                .map_err(|e| e.to_string())?
        };
        let nominal = rate / OUT_RATE as f64;
        Ok(Audio { ring, stop, thread: Some(thread), resampler: Resampler::new(), nominal, drc: Drc::with_trim(trim), scratch: Vec::new(), step: nominal })
    }

    /// The learned rate trim, to keep for the next run.
    pub fn trim(&self) -> f64 {
        self.drc.trim
    }

    /// Resamples interleaved stereo samples from the core and queues them. Never blocks; what
    /// does not fit is dropped.
    pub fn push(&mut self, samples: &[i16]) {
        let fill = lock(&self.ring).frames();
        self.step = self.drc.step(self.nominal, fill, TARGET_FRAMES, RING_FRAMES);
        self.scratch.clear();
        self.resampler.process(samples, self.step, &mut self.scratch);
        lock(&self.ring).push(&self.scratch);
    }

    pub fn take_stats(&mut self) -> AudioStats {
        lock(&self.ring).take_stats()
    }
}

impl Drop for Audio {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Relaxed);
        if let Some(t) = self.thread.take() {
            let _ = t.join();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn picks_the_card_by_id() {
        assert_eq!(pick_card(&["rk817ext".to_string()]).mux_item, "HP");
        assert_eq!(pick_card(&["rk817int".to_string()]).mux_item, "SPK");
        assert_eq!(pick_card(&[]).id, "rk817int");
    }

    #[test]
    fn drc_is_nominal_at_target_and_clamped() {
        let n = 32_040.0 / 48_000.0;
        let fresh = |fill| Drc::default().step(n, fill, 1920, 3840);
        assert_eq!(fresh(1920), n);
        assert!((fresh(3840) / n - 1.005 - TRIM_GAIN).abs() < 1e-12);
        assert!((fresh(0) / n - 0.995 + TRIM_GAIN).abs() < 1e-12);
        // Beyond the ring's bounds nothing changes.
        assert_eq!(fresh(100_000), fresh(3840));
        assert!(fresh(2500) > n);
        // A ring that stays empty walks the trim to its bound and no further.
        let mut d = Drc::default();
        for _ in 0..100_000 {
            d.step(n, 0, 1920, 3840);
        }
        assert_eq!(d.trim, -MAX_TRIM);
        assert_eq!(Drc::with_trim(1.0).trim, MAX_TRIM);
        assert_eq!(Drc::with_trim(f64::NAN).trim, 0.0);
    }

    /// The RG DS case: the codec drains ~0.85% faster than the nominal ratio feeds it. The
    /// proportional part alone cannot cover that; with the trim the ring settles near its target
    /// and stops running dry.
    #[test]
    fn drc_learns_a_mismatch_beyond_its_proportional_range() {
        let (n, target, cap) = (65_536.0 / 48_000.0, 1920usize, 3840usize);
        let in_per_push = 65_536.0 / 59.728;
        let drain_per_push = 48_000.0 / 60.0 * 1.012;
        let (mut d, mut fill, mut dry_late) = (Drc::default(), target as f64, 0);
        for push in 0..60 * 120 {
            let step = d.step(n, fill.max(0.0) as usize, target, cap);
            fill = (fill + in_per_push / step).min(cap as f64) - drain_per_push;
            if fill < 0.0 {
                fill = 0.0;
                if push > 60 * 60 {
                    dry_late += 1;
                }
            }
        }
        assert_eq!(dry_late, 0, "no underruns after the first minute");
        assert!((fill - target as f64).abs() < 400.0, "fill {fill} near the target");
        assert!(d.trim < -0.003 && d.trim > -MAX_TRIM, "trim {}", d.trim);
    }

    #[test]
    fn ring_keeps_order_across_the_wrap() {
        let mut r = Ring::new(4);
        assert_eq!(r.push(&[1, 1, 2, 2, 3, 3]), 0);
        let mut out = [0i16; 4];
        assert_eq!(r.pop(&mut out), 2);
        assert_eq!(out, [1, 1, 2, 2]);
        // This push wraps around the end of the storage.
        assert_eq!(r.push(&[4, 4, 5, 5, 6, 6, 7, 7]), 1, "one frame does not fit");
        let mut out = [0i16; 8];
        assert_eq!(r.pop(&mut out), 4);
        assert_eq!(out, [3, 3, 4, 4, 5, 5, 6, 6]);
    }

    #[test]
    fn ring_underrun_plays_silence_after_start_only() {
        let mut r = Ring::new(8);
        let mut out = [9i16; 4];
        assert_eq!(r.pop(&mut out), 0);
        assert_eq!(out, [0; 4]);
        assert_eq!(r.underruns, 0, "nothing was played yet");
        r.push(&[7, 7]);
        r.pop(&mut out);
        assert_eq!(out, [0; 4], "held back until half full");
        r.push(&[8, 8, 9, 9, 6, 6]); // 4 frames: half of 8
        r.pop(&mut out);
        assert_eq!(out, [7, 7, 8, 8]);
        r.pop(&mut out);
        assert_eq!(out, [9, 9, 6, 6]);
        assert_eq!(r.underruns, 0);
        r.push(&[5, 5]);
        r.pop(&mut out);
        assert_eq!(out, [5, 5, 0, 0]);
        assert_eq!(r.underruns, 1);
        let s = r.take_stats();
        assert_eq!((s.underruns, r.underruns), (1, 0));
    }

    #[test]
    fn resampler_follows_the_ratio_and_is_seamless() {
        // A ramp stays a ramp through two calls; 2:1 gives half the frames.
        let input: Vec<i16> = (0..200).flat_map(|i| [i * 10, -i * 10]).collect();
        let mut rs = Resampler::new();
        let mut out = Vec::new();
        rs.process(&input[..200], 2.0, &mut out);
        rs.process(&input[200..], 2.0, &mut out);
        assert!((out.len() as i64 / 2 - 100).abs() <= 1);
        for w in out.chunks_exact(2).skip(1).collect::<Vec<_>>().windows(2) {
            assert_eq!(w[1][0] - w[0][0], 20);
        }
    }
}

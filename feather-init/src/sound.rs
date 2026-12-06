//! The RK817 codec's speaker through ALSA.

use alsa::mixer::{Mixer, SelemChannelId};
use alsa::pcm::{Access, Format, HwParams, PCM};
use alsa::Direction;

const RATE: u32 = 48_000;

/// A sound card Feather knows: the RK817 codec, wired differently on each board.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Card {
    /// ALSA card id (the card name without punctuation).
    pub id: &'static str,
    /// The codec's "Playback Mux" item that reaches the speaker: the RG353VS drives its speaker
    /// from the codec's class-D output ("SPK"); the RG DS feeds its amplifiers from the
    /// headphone outputs ("HP", the codec's default).
    pub mux_item: &'static str,
    /// The mux item for headphones: the headphone outputs on both boards.
    pub headphone_mux_item: &'static str,
    /// A DAPM pin switch that powers the speaker amplifiers, where the board has one (the RG DS):
    /// on with the speaker, off with headphones, since its amplifiers hang on the headphone outputs.
    pub speaker_switch: Option<&'static str>,
}

/// One control a routing sets.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Setting {
    /// An enumerated control's item by name (the "Playback Mux").
    Mux(&'static str),
    /// A boolean control by its full name.
    Switch(&'static str, bool),
}

const KNOWN_CARDS: [Card; 2] = [
    Card { id: "rk817int", mux_item: "SPK", headphone_mux_item: "HP", speaker_switch: None },
    Card { id: "rk817ext", mux_item: "HP", headphone_mux_item: "HP", speaker_switch: Some("Internal Speakers Switch") },
];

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

impl Card {
    /// The card of this device.
    pub fn detect() -> Card {
        pick_card(&card_ids())
    }

    /// The controls that send the sound to the speaker, or to the headphones when they are plugged in.
    pub fn routing(&self, headphones: bool) -> Vec<Setting> {
        let item = if headphones { self.headphone_mux_item } else { self.mux_item };
        let mut v = vec![Setting::Mux(item)];
        v.extend(self.speaker_switch.map(|name| Setting::Switch(name, !headphones)));
        v
    }

    /// Applies `routing` to the mixer. The mixer is independent of a player's PCM, so this works
    /// while the game plays.
    pub fn route(&self, headphones: bool) -> Result<(), String> {
        let routing = self.routing(headphones);
        let mixer = Mixer::new(&self.hw(), false).map_err(|e| format!("mixer: {e}"))?;
        for elem in mixer.iter() {
            let Some(se) = alsa::mixer::Selem::new(elem) else { continue };
            for s in &routing {
                if let Setting::Mux(item) = s {
                    set_mux(&se, item);
                }
            }
        }
        drop(mixer);
        let hctl = alsa::hctl::HCtl::new(&self.hw(), false).map_err(|e| format!("hctl: {e}"))?;
        hctl.load().map_err(|e| format!("hctl: {e}"))?;
        for s in &routing {
            if let Setting::Switch(name, on) = *s {
                let found = hctl.elem_iter().find(|e| e.get_id().ok().and_then(|id| id.get_name().ok().map(|n| n == name)) == Some(true));
                let Some(elem) = found else { return Err(format!("no control {name}")) };
                let mut val = elem.read().map_err(|e| format!("{name}: {e}"))?;
                val.set_boolean(0, on);
                elem.write(&val).map_err(|e| format!("{name}: {e}"))?;
            }
        }
        Ok(())
    }

    /// Its ALSA device name.
    pub fn hw(&self) -> String {
        format!("hw:CARD={}", self.id)
    }
}

/// The RK817 routes its DAC to the headphone outputs by default; `Card::routing` says where to
/// point it.
fn set_mux(se: &alsa::mixer::Selem, item: &str) {
    if se.is_enumerated() && se.get_id().get_name().ok() == Some("Playback Mux") {
        let idx = se.iter_enum().ok().and_then(|items| items.flatten().position(|i| i == item));
        if let Some(idx) = idx {
            let _ = se.set_enum_item(SelemChannelId::mono(), idx as u32);
        }
    }
}

/// Unmutes the playback controls and sets the routing for the jack's state, before the player
/// starts (so headphones never get a speaker blip). Leaves the volume to the system keys.
pub fn prepare(headphones: bool) -> Result<(), String> {
    let card = Card::detect();
    let mixer = Mixer::new(&card.hw(), false).map_err(|e| format!("mixer: {e}"))?;
    for elem in mixer.iter() {
        let Some(se) = alsa::mixer::Selem::new(elem) else { continue };
        if se.has_playback_switch() {
            let _ = se.set_playback_switch_all(1);
        }
    }
    drop(mixer);
    card.route(headphones)
}

pub struct Speaker {
    controls: Vec<String>,
}

impl Speaker {
    /// Unmutes every playback control and sets them to 80 %; remembers their names for the screen.
    pub fn open() -> Result<Speaker, String> {
        let card = Card::detect();
        let mixer = Mixer::new(&card.hw(), false).map_err(|e| format!("mixer: {e}"))?;
        let mut controls = Vec::new();
        for elem in mixer.iter() {
            let Some(se) = alsa::mixer::Selem::new(elem) else { continue };
            let name = se.get_id().get_name().unwrap_or("?").to_string();
            if se.has_playback_switch() {
                let _ = se.set_playback_switch_all(1);
            }
            if se.has_playback_volume() {
                let (lo, hi) = se.get_playback_volume_range();
                let _ = se.set_playback_volume_all(lo + (hi - lo) * 8 / 10);
            }
            controls.push(name);
        }
        drop(mixer);
        let _ = card.route(crate::jack::headphones_in());
        Ok(Speaker { controls })
    }

    pub fn summary(&self) -> String {
        format!("ok ({} controls: {})", self.controls.len(), self.controls.join(","))
    }

    /// A sine tone with a short fade in and out, blocking until it has played.
    pub fn tone(&self, freq: f64, secs: f64) -> Result<(), String> {
        let pcm = PCM::new(&Card::detect().hw(), Direction::Playback, false).map_err(|e| format!("pcm: {e}"))?;
        {
            let hw = HwParams::any(&pcm).map_err(|e| e.to_string())?;
            hw.set_channels(2).map_err(|e| format!("channels: {e}"))?;
            hw.set_rate(RATE, alsa::ValueOr::Nearest).map_err(|e| format!("rate: {e}"))?;
            hw.set_format(Format::s16()).map_err(|e| format!("format: {e}"))?;
            hw.set_access(Access::RWInterleaved).map_err(|e| e.to_string())?;
            pcm.hw_params(&hw).map_err(|e| format!("hw params: {e}"))?;
        }
        let io = pcm.io_i16().map_err(|e| e.to_string())?;
        let n = (RATE as f64 * secs) as usize;
        let fade = RATE as usize / 50;
        let mut buf = Vec::with_capacity(n * 2);
        for i in 0..n {
            let env = (i.min(n - i) as f64 / fade as f64).min(1.0);
            let s = (env * 0.4 * (std::f64::consts::TAU * freq * i as f64 / RATE as f64).sin() * i16::MAX as f64) as i16;
            buf.push(s);
            buf.push(s);
        }
        io.writei(&buf).map_err(|e| format!("write: {e}"))?;
        pcm.drain().map_err(|e| format!("drain: {e}"))?;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn picks_the_card_by_id() {
        let ext = ["rk817ext".to_string()];
        assert_eq!(pick_card(&ext).id, "rk817ext");
        assert_eq!(pick_card(&ext).mux_item, "HP");
        assert_eq!(pick_card(&ext).hw(), "hw:CARD=rk817ext");
        assert_eq!(pick_card(&["rk817int".to_string()]).mux_item, "SPK");
        assert_eq!(pick_card(&[]).id, "rk817int");
    }

    #[test]
    fn routing_follows_the_jack() {
        let int = pick_card(&["rk817int".to_string()]);
        assert_eq!(int.routing(false), [Setting::Mux("SPK")]);
        assert_eq!(int.routing(true), [Setting::Mux("HP")]);
        let ext = pick_card(&["rk817ext".to_string()]);
        assert_eq!(ext.routing(false), [Setting::Mux("HP"), Setting::Switch("Internal Speakers Switch", true)]);
        assert_eq!(ext.routing(true), [Setting::Mux("HP"), Setting::Switch("Internal Speakers Switch", false)]);
    }
}

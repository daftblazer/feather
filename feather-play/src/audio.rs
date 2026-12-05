//! The RK817 speaker through ALSA. Blocking writes into a small buffer pace the emulator.

use alsa::mixer::{Mixer, SelemChannelId};
use alsa::pcm::{Access, Format, HwParams, PCM};
use alsa::Direction;

const MIXER_CARD: &str = "hw:CARD=rk817int";
/// `plug` converts the core's sample rate to what the codec takes.
const PCM_NAME: &str = "plughw:CARD=rk817int";
/// About 70 ms of buffer: little delay, room for a slow frame.
const BUFFER_US: u32 = 70_000;
const PERIOD_US: u32 = 17_500;

pub struct Audio {
    pcm: PCM,
}

/// Unmutes the playback controls, sets them to 80 % and sends the DAC to the speaker (the RK817
/// defaults to the headphone jack).
fn set_mixer() -> Result<(), String> {
    let mixer = Mixer::new(MIXER_CARD, false).map_err(|e| format!("mixer: {e}"))?;
    for elem in mixer.iter() {
        let Some(se) = alsa::mixer::Selem::new(elem) else { continue };
        if se.has_playback_switch() {
            let _ = se.set_playback_switch_all(1);
        }
        if se.has_playback_volume() {
            let (lo, hi) = se.get_playback_volume_range();
            let _ = se.set_playback_volume_all(lo + (hi - lo) * 8 / 10);
        }
        if se.is_enumerated() && se.get_id().get_name().ok() == Some("Playback Mux") {
            let spk = se.iter_enum().ok().and_then(|items| items.flatten().position(|i| i == "SPK"));
            if let Some(idx) = spk {
                let _ = se.set_enum_item(SelemChannelId::mono(), idx as u32);
            }
        }
    }
    Ok(())
}

impl Audio {
    pub fn open(rate: u32) -> Result<Audio, String> {
        set_mixer()?;
        let pcm = PCM::new(PCM_NAME, Direction::Playback, false).map_err(|e| format!("pcm: {e}"))?;
        {
            let hw = HwParams::any(&pcm).map_err(|e| e.to_string())?;
            hw.set_channels(2).map_err(|e| format!("channels: {e}"))?;
            hw.set_rate(rate, alsa::ValueOr::Nearest).map_err(|e| format!("rate: {e}"))?;
            hw.set_format(Format::s16()).map_err(|e| format!("format: {e}"))?;
            hw.set_access(Access::RWInterleaved).map_err(|e| e.to_string())?;
            hw.set_buffer_time_near(BUFFER_US, alsa::ValueOr::Nearest).map_err(|e| format!("buffer: {e}"))?;
            hw.set_period_time_near(PERIOD_US, alsa::ValueOr::Nearest).map_err(|e| format!("period: {e}"))?;
            pcm.hw_params(&hw).map_err(|e| format!("hw params: {e}"))?;
            let sw = pcm.sw_params_current().map_err(|e| e.to_string())?;
            let buffer = hw.get_buffer_size().map_err(|e| e.to_string())?;
            sw.set_start_threshold(buffer / 2).map_err(|e| e.to_string())?;
            pcm.sw_params(&sw).map_err(|e| format!("sw params: {e}"))?;
        }
        Ok(Audio { pcm })
    }

    /// Plays interleaved stereo samples, blocking while the buffer is full.
    pub fn write(&mut self, samples: &[i16]) {
        let Ok(io) = self.pcm.io_i16() else { return };
        let mut rest = samples;
        while !rest.is_empty() {
            match io.writei(rest) {
                Ok(frames) => rest = &rest[frames * 2..],
                Err(e) => {
                    // An underrun (the emulator was late) restarts the stream; give up on anything else.
                    if self.pcm.try_recover(e, true).is_err() {
                        return;
                    }
                }
            }
        }
    }
}

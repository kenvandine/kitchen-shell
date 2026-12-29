//! The microphone and the speaker, through ALSA.
//!
//! Straight to ALSA because Ubuntu Core has no sound server, and an
//! appliance with one microphone and one speaker has no need of one.

use crate::SAMPLE_RATE;
use alsa::mixer::{Mixer, Selem, SelemChannelId};
use alsa::pcm::{Access, Format, HwParams, PCM};
use alsa::{Card, Direction, ValueOr};
use sherpa_onnx::LinearResampler;

pub struct Sound {
    pub samples: Vec<f32>,
    pub rate: u32,
}

impl Sound {
    /// Louder or quieter: `volume` is a percentage. Ears work in decibels,
    /// so each 10% is 3 dB.
    pub fn at_volume(mut self, volume: u8) -> Sound {
        let gain = 10f32.powf((f32::from(volume) - 100.0) * 0.3 / 20.0);
        self.samples.iter_mut().for_each(|s| *s *= gain);
        self
    }

    /// As loud as speech can be without sounding squashed. Voices are
    /// recorded with room to spare, which small speakers can't afford.
    pub fn loud(mut self) -> Sound {
        const LOUDNESS: f32 = 0.22;
        const KNEE: f32 = 0.7;
        let (mut sum, mut n) = (0.0, 0);
        for s in self.samples.iter().filter(|s| s.abs() > 0.01) {
            sum += s * s;
            n += 1;
        }
        if n == 0 {
            return self;
        }
        let gain = (LOUDNESS / (sum / n as f32).sqrt()).min(8.0);
        for s in &mut self.samples {
            let louder = *s * gain;
            let over = louder.abs() - KNEE;
            *s = match over > 0.0 {
                true => (KNEE + (1.0 - KNEE) * (over / (1.0 - KNEE)).tanh()).copysign(louder),
                false => louder,
            };
        }
        self
    }
}

pub struct Microphone {
    pcm: PCM,
    channels: usize,
    buffer: Vec<i16>,
    /// From the microphone's own rate to [`SAMPLE_RATE`], if they differ.
    resampler: Option<LinearResampler>,
}

impl Microphone {
    /// `volume` is the percentage to set the microphone's own volume to.
    pub fn open(device: &str, volume: Option<u8>) -> Result<Self, String> {
        let name = resolve(device, Direction::Capture)?;
        let explain = |e: alsa::Error| format!("can't record from {name}: {e}");

        // What the hardware can do has to be asked before opening it to
        // record: it's busy after that.
        let hardware = Hardware::of(&name);
        // Arrays with their own processing put the cleaned-up voice in the
        // first channel, so take that one. Left to itself ALSA would mix
        // the raw microphones in.
        let channels = hardware.channels.unwrap_or(1);
        // Cheap USB microphones only do 48 kHz. ALSA would convert that, but
        // without filtering, so hiss above what 16 kHz can hold ends up
        // on top of the speech.
        let rate = hardware.rate.unwrap_or(SAMPLE_RATE as u32);
        let pcm = PCM::new(&name, Direction::Capture, false).map_err(explain)?;
        configure(&pcm, rate, channels).map_err(explain)?;
        let resampler = match rate == SAMPLE_RATE as u32 {
            true => None,
            false => Some(
                LinearResampler::create(rate as i32, SAMPLE_RATE)
                    .ok_or_else(|| format!("can't record from {name} at {rate} Hz"))?,
            ),
        };
        pcm.start().map_err(explain)?;
        eprintln!("kitchen-voice: listening on {name} ({channels} channel(s), {rate} Hz)");
        set_capture_volume(&name, volume);
        Ok(Microphone {
            pcm,
            channels: channels as usize,
            // 100 ms at a time.
            buffer: vec![0; rate as usize / 10 * channels as usize],
            resampler,
        })
    }

    /// Wait for the next 100 ms or so of audio.
    pub fn read(&mut self) -> Result<Vec<f32>, String> {
        let io = self.pcm.io_i16().map_err(|e| e.to_string())?;
        loop {
            match io.readi(&mut self.buffer) {
                Ok(frames) => {
                    let samples: Vec<f32> = self.buffer[..frames * self.channels]
                        .iter()
                        .step_by(self.channels)
                        .map(|s| f32::from(*s) / 32768.0)
                        .collect();
                    return Ok(match &self.resampler {
                        Some(resampler) => resampler.resample(&samples, false),
                        None => samples,
                    });
                }
                // An overrun is recoverable; being unplugged isn't.
                Err(e) => {
                    self.pcm
                        .try_recover(e, true)
                        .and_then(|()| self.pcm.start())
                        .map_err(|e| format!("lost the microphone: {e}"))?;
                }
            }
        }
    }
}

/// Play a sound, returning when it's done.
pub fn play(device: &str, sound: &Sound) -> Result<(), String> {
    let name = resolve(device, Direction::Playback)?;
    let explain = |e: alsa::Error| format!("{name}: {e}");
    let pcm = PCM::new(&name, Direction::Playback, false).map_err(explain)?;
    // Stereo: HDMI outputs often refuse anything less.
    configure(&pcm, sound.rate, 2).map_err(explain)?;
    let buffer = pcm.get_params().map_err(explain)?.0 as usize;
    let samples: Vec<i16> = sound
        .samples
        .iter()
        .map(|s| (s.clamp(-1.0, 1.0) * 32767.0) as i16)
        .flat_map(|s| [s, s])
        // Once this silence has gone into the buffer, the sound itself has
        // come out of it. Draining would be the usual way to wait for that,
        // but on the Pi's HDMI outputs it fails and cuts short sounds off.
        .chain(std::iter::repeat_n(0, buffer * 2))
        .collect();
    let io = pcm.io_i16().map_err(explain)?;
    let mut rest = &samples[..];
    while !rest.is_empty() {
        match io.writei(rest) {
            Ok(frames) => rest = &rest[frames * 2..],
            Err(e) => pcm.try_recover(e, true).map_err(explain)?,
        }
    }
    pcm.drop().map_err(explain)
}

fn configure(pcm: &PCM, rate: u32, channels: u32) -> alsa::Result<()> {
    let params = HwParams::any(pcm)?;
    params.set_access(Access::RWInterleaved)?;
    params.set_format(Format::s16())?;
    params.set_channels(channels)?;
    params.set_rate(rate, ValueOr::Nearest)?;
    // Half a second, so a burst of CPU use elsewhere doesn't lose audio.
    params.set_buffer_time_near(500_000, ValueOr::Nearest)?;
    pcm.hw_params(&params)
}

/// The device behind a `plughw:` one, which converts nothing.
fn hardware_name(name: &str) -> Option<&str> {
    name.strip_prefix("plug").filter(|n| n.starts_with("hw:"))
}

/// What a `plughw:` microphone does by itself, as far as that's known.
#[derive(Default)]
struct Hardware {
    /// The fewest it records.
    channels: Option<u32>,
    /// Our rate if it can do that, or else one it can do.
    rate: Option<u32>,
}

impl Hardware {
    fn of(name: &str) -> Hardware {
        let Some(name) = hardware_name(name) else {
            return Hardware::default();
        };
        let pcm = match PCM::new(name, Direction::Capture, true) {
            Ok(pcm) => pcm,
            Err(e) => {
                eprintln!("kitchen-voice: can't tell what {name} can do: {e}");
                return Hardware::default();
            }
        };
        let Ok(params) = HwParams::any(&pcm) else {
            return Hardware::default();
        };
        Hardware {
            channels: params.get_channels_min().ok(),
            rate: [SAMPLE_RATE as u32, 48_000, 44_100]
                .into_iter()
                .find(|rate| params.test_rate(*rate).is_ok()),
        }
    }
}

/// Many USB microphones start out at their lowest volume, and Core has
/// nothing else to change that with.
const LOWEST_VOLUME: u8 = 70;

/// Set the microphone's own volume to a percentage. Without one, only raise
/// it if it's low: an array may come with a carefully chosen one.
fn set_capture_volume(name: &str, percentage: Option<u8>) {
    let card = hardware_name(name).and_then(|n| n.split(',').next());
    let Some(mixer) = card.and_then(|card| Mixer::new(card, true).ok()) else {
        return;
    };
    for control in mixer.iter().filter_map(Selem::new) {
        if !control.has_capture_volume() {
            continue;
        }
        let id = control.get_id();
        let name = id.get_name().unwrap_or("microphone");
        let channel = SelemChannelId::mono();
        let range = control.get_capture_volume_range();
        let Ok(before) = control.get_capture_volume(channel) else {
            continue;
        };
        let wanted = wanted_volume(before, range, percentage);
        if wanted != before {
            if let Err(e) = control.set_capture_volume_all(wanted) {
                eprintln!("kitchen-voice: can't change the volume of {name}: {e}");
            }
        }
        // It may have rounded.
        let now = control.get_capture_volume(channel).unwrap_or(before);
        let db = match control.get_capture_vol_db(channel) {
            Ok(db) => format!(", {:.1} dB", db.to_db()),
            Err(_) => String::new(),
        };
        eprintln!(
            "kitchen-voice: volume of {name}: {now} of {}{db} (was {before})",
            range.1
        );
    }
}

fn wanted_volume(now: i64, (least, most): (i64, i64), percentage: Option<u8>) -> i64 {
    let at = |percentage: u8| least + (most - least) * i64::from(percentage) / 100;
    match percentage {
        Some(percentage) => at(percentage),
        None => now.max(at(LOWEST_VOLUME)),
    }
}

pub struct Device {
    pub name: String,
    pub description: String,
    pub direction: Direction,
}

/// Every microphone and speaker, best guess first.
pub fn devices() -> Vec<Device> {
    let mut devices = Vec::new();
    for card in alsa::card::Iter::new().flatten() {
        // Partly broken hardware shouldn't hide the rest.
        let _ = add_devices(&card, &mut devices);
    }
    // HDMI is there whether or not the screen has speakers, so anything
    // else is a better guess.
    devices.sort_by_key(|d| d.name.contains("hdmi"));
    devices
}

fn add_devices(card: &Card, devices: &mut Vec<Device>) -> alsa::Result<()> {
    let ctl = alsa::Ctl::from_card(card, true)?;
    let info = ctl.card_info()?;
    let id = info.get_id()?;
    for device in alsa::ctl::PcmDeviceIter::new(&ctl) {
        let device = device?;
        for direction in [Direction::Capture, Direction::Playback] {
            if ctl.pcm_info(device, 0, direction).is_err() {
                continue;
            }
            devices.push(Device {
                // The Pi's HDMI outputs only take a digital framing that
                // ALSA's "hdmi" device knows how to add.
                name: if id.starts_with("vc4hdmi") {
                    format!("plug:'hdmi:CARD={id},DEV={device}'")
                } else {
                    format!("plughw:CARD={id},DEV={device}")
                },
                description: card.get_name()?,
                direction,
            });
        }
    }
    Ok(())
}

fn resolve(device: &str, direction: Direction) -> Result<String, String> {
    if device != "auto" {
        return Ok(device.to_string());
    }
    devices()
        .into_iter()
        .find(|d| d.direction == direction)
        .map(|d| d.name)
        .ok_or_else(|| match direction {
            Direction::Capture => "no microphone found".into(),
            Direction::Playback => "no speaker found".into(),
        })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sound(samples: Vec<f32>) -> Sound {
        Sound {
            samples,
            rate: 22_050,
        }
    }

    fn peak(sound: &Sound) -> f32 {
        sound.samples.iter().fold(0.0, |max, s| s.abs().max(max))
    }

    #[test]
    fn volume() {
        assert_eq!(peak(&sound(vec![0.5]).at_volume(100)), 0.5);
        let quieter = peak(&sound(vec![0.5]).at_volume(80));
        assert!((quieter - 0.25).abs() < 0.01, "{quieter}");
    }

    #[test]
    fn microphone_volume() {
        assert_eq!(wanted_volume(0, (0, 16), None), 11);
        assert_eq!(wanted_volume(14, (0, 16), None), 14);
        assert_eq!(wanted_volume(14, (0, 16), Some(50)), 8);
        assert_eq!(wanted_volume(0, (0, 16), Some(100)), 16);
        assert_eq!(wanted_volume(-10, (-20, 0), Some(0)), -20);
        // Nothing to choose from.
        assert_eq!(wanted_volume(0, (0, 0), None), 0);
    }

    #[test]
    fn loud_but_never_clipped() {
        let wave = |peak: f32| (0..2205).map(|i| peak * (i as f32 * 0.1).sin()).collect();
        assert!(peak(&sound(wave(0.05)).loud()) > 0.25);
        let mut spiky: Vec<f32> = wave(0.05);
        spiky[100] = 0.9;
        assert!(peak(&sound(spiky).loud()) <= 1.0);
        assert_eq!(peak(&sound(vec![0.0; 10]).loud()), 0.0);
    }
}

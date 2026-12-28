//! The microphone and the speaker, through ALSA.
//!
//! Straight to ALSA because Ubuntu Core has no sound server, and an
//! appliance with one microphone and one speaker has no need of one.

use crate::SAMPLE_RATE;
use alsa::pcm::{Access, Format, HwParams, PCM};
use alsa::{Card, Direction, ValueOr};

pub struct Sound {
    pub samples: Vec<f32>,
    pub rate: u32,
}

/// Samples per read: 100 ms.
const CHUNK: usize = SAMPLE_RATE as usize / 10;

pub struct Microphone {
    pcm: PCM,
    channels: usize,
    buffer: Vec<i16>,
}

impl Microphone {
    pub fn open(device: &str) -> Result<Self, String> {
        let name = resolve(device, Direction::Capture)?;
        let explain = |e: alsa::Error| format!("can't record from {name}: {e}");
        let pcm = PCM::new(&name, Direction::Capture, false).map_err(explain)?;

        // Arrays with their own processing put the cleaned-up voice in the
        // first channel, so take that one. Left to itself ALSA would mix
        // the raw microphones in.
        let channels = native_channels(&name).unwrap_or(1);
        configure(&pcm, SAMPLE_RATE as u32, channels).map_err(explain)?;
        pcm.start().map_err(explain)?;
        eprintln!("kitchen-voice: listening on {name} ({channels} channel(s))");
        Ok(Microphone {
            pcm,
            channels: channels as usize,
            buffer: vec![0; CHUNK * channels as usize],
        })
    }

    /// Wait for the next 100 ms or so of audio.
    pub fn read(&mut self) -> Result<Vec<f32>, String> {
        let io = self.pcm.io_i16().map_err(|e| e.to_string())?;
        loop {
            match io.readi(&mut self.buffer) {
                Ok(frames) => {
                    return Ok(self.buffer[..frames * self.channels]
                        .iter()
                        .step_by(self.channels)
                        .map(|s| f32::from(*s) / 32768.0)
                        .collect())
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
    let samples: Vec<i16> = sound
        .samples
        .iter()
        .map(|s| (s.clamp(-1.0, 1.0) * 32767.0) as i16)
        .flat_map(|s| [s, s])
        .collect();
    let io = pcm.io_i16().map_err(explain)?;
    let mut rest = &samples[..];
    while !rest.is_empty() {
        match io.writei(rest) {
            Ok(frames) => rest = &rest[frames * 2..],
            Err(e) => pcm.try_recover(e, true).map_err(explain)?,
        }
    }
    pcm.drain().map_err(explain)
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

/// The fewest channels the hardware behind a `plughw:` device records.
fn native_channels(name: &str) -> Option<u32> {
    let hardware = name.strip_prefix("plug").filter(|n| n.starts_with("hw:"))?;
    let pcm = PCM::new(hardware, Direction::Capture, true).ok()?;
    let channels = HwParams::any(&pcm).ok()?.get_channels_min().ok();
    channels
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

//! Spoken replies: a Piper voice, played on its own thread.

use crate::audio::{self, Sound};
use crate::models::Models;
use crate::phonemes::phonemize;
use sherpa_onnx::{GenerationConfig, OfflineTts, OfflineTtsConfig};
use std::sync::atomic::{AtomicU8, Ordering};
use std::sync::{mpsc, Arc};

pub struct Synthesizer(OfflineTts);

impl Synthesizer {
    /// `voice` is a directory in the models directory.
    pub fn new(models: &Models, voice: &str) -> Result<Self, String> {
        let mut config = OfflineTtsConfig {
            max_num_sentences: 1,
            silence_scale: 0.2,
            ..Default::default()
        };
        config.model.vits.model = Some(models.file(&format!("{voice}/voice.onnx"))?);
        config.model.vits.tokens = Some(models.file(&format!("{voice}/tokens.txt"))?);
        config.model.num_threads = 3;
        OfflineTts::create(&config)
            .map(Synthesizer)
            .ok_or_else(|| "can't load the voice".into())
    }

    /// `speaker` picks one of the voice's speakers, if it has several.
    pub fn speak(&self, text: &str, speaker: i32) -> Result<Sound, String> {
        let config = GenerationConfig {
            sid: speaker,
            phoneme_codepoints: Some(phonemize(text)?),
            ..Default::default()
        };
        let audio = self
            .0
            .generate_with_config(text, &config, None::<fn(&[f32], f32) -> bool>)
            .ok_or("speech synthesis failed")?;
        Ok(Sound {
            samples: audio.samples().to_vec(),
            rate: audio.sample_rate() as u32,
        })
    }
}

/// Plays sounds one after another, in the background.
pub struct Player {
    requests: mpsc::Sender<Request>,
    volume: Arc<AtomicU8>,
}

enum Request {
    Play(Sound),
    Done(mpsc::Sender<()>),
}

impl Player {
    pub fn new(device: &str, volume: u8) -> Self {
        let device = device.to_string();
        let shared = Arc::new(AtomicU8::new(volume));
        let volume = shared.clone();
        let (tx, rx) = mpsc::channel();
        std::thread::spawn(move || {
            for request in rx {
                match request {
                    Request::Play(sound) => {
                        let sound = sound.at_volume(volume.load(Ordering::Relaxed));
                        if let Err(e) = audio::play(&device, &sound) {
                            eprintln!("kitchen-voice: can't play sound: {e}");
                        }
                    }
                    Request::Done(tx) => drop(tx.send(())),
                }
            }
        });
        Player {
            requests: tx,
            volume: shared,
        }
    }

    /// From the next sound on.
    pub fn set_volume(&self, volume: u8) {
        self.volume.store(volume, Ordering::Relaxed);
    }

    pub fn play(&self, sound: Sound) {
        let _ = self.requests.send(Request::Play(sound));
    }

    /// Wait until everything has been played.
    pub fn finish(&self) {
        let (tx, rx) = mpsc::channel();
        if self.requests.send(Request::Done(tx)).is_ok() {
            let _ = rx.recv();
        }
    }
}

/// Two soft rising notes: "go ahead".
pub fn chime() -> Sound {
    notes(&[660.0, 880.0], 0.09, 0.3)
}

/// A timer going off: three insistent beeps, twice.
pub fn alarm() -> Sound {
    const BEEPS: [f32; 4] = [988.0, 988.0, 988.0, 0.0];
    notes(&[BEEPS, BEEPS].concat(), 0.13, 0.9)
}

/// Notes (0 Hz is a rest) of `length` seconds each.
fn notes(frequencies: &[f32], length: f32, volume: f32) -> Sound {
    const RATE: u32 = 22_050;
    let n = (RATE as f32 * length) as usize;
    let samples = frequencies
        .iter()
        .flat_map(|frequency| {
            (0..n).map(move |i| {
                let t = i as f32 / RATE as f32;
                // Fading in and out avoids clicks.
                let fade = (std::f32::consts::PI * i as f32 / n as f32).sin();
                volume * fade * (std::f32::consts::TAU * frequency * t).sin()
            })
        })
        .collect();
    Sound {
        samples,
        rate: RATE,
    }
}

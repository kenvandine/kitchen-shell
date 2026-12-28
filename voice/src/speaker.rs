//! Spoken replies: a Piper voice, played on its own thread.

use crate::audio::{self, Sound};
use crate::models::Models;
use crate::phonemes::phonemize;
use sherpa_onnx::{GenerationConfig, OfflineTts, OfflineTtsConfig};
use std::sync::mpsc;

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
pub struct Player(mpsc::Sender<Request>);

enum Request {
    Play(Sound),
    Done(mpsc::Sender<()>),
}

impl Player {
    pub fn new(device: &str) -> Self {
        let device = device.to_string();
        let (tx, rx) = mpsc::channel();
        std::thread::spawn(move || {
            for request in rx {
                match request {
                    Request::Play(sound) => {
                        if let Err(e) = audio::play(&device, &sound) {
                            eprintln!("kitchen-voice: can't play sound: {e}");
                        }
                    }
                    Request::Done(tx) => drop(tx.send(())),
                }
            }
        });
        Player(tx)
    }

    pub fn play(&self, sound: Sound) {
        let _ = self.0.send(Request::Play(sound));
    }

    /// Wait until everything has been played.
    pub fn finish(&self) {
        let (tx, rx) = mpsc::channel();
        if self.0.send(Request::Done(tx)).is_ok() {
            let _ = rx.recv();
        }
    }
}

/// Two soft rising notes: "go ahead".
pub fn chime() -> Sound {
    const RATE: u32 = 22_050;
    const NOTE: f32 = 0.09;
    let mut samples = Vec::new();
    for frequency in [660.0, 880.0] {
        let n = (RATE as f32 * NOTE) as usize;
        samples.extend((0..n).map(|i| {
            let t = i as f32 / RATE as f32;
            // Fading in and out avoids clicks.
            let fade = (std::f32::consts::PI * i as f32 / n as f32).sin();
            0.15 * fade * (std::f32::consts::TAU * frequency * t).sin()
        }));
    }
    Sound {
        samples,
        rate: RATE,
    }
}

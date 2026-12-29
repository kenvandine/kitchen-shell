//! From microphone audio to commands: wait for the wake word, record until
//! the speaker stops, transcribe.

use crate::models::Models;
use crate::skills::{is_tail_of, Utterance};
use crate::sounds_like;
use crate::wake_word::WakeWord;
use crate::SAMPLE_RATE;
use kitchen_config::{Sensitivity, Voice};
use sherpa_onnx::{
    OfflineRecognizer, OfflineRecognizerConfig, SileroVadModelConfig, VadModelConfig,
    VoiceActivityDetector,
};
use std::time::{Duration, Instant};

/// The wake word is only recognized a moment after it was said, and "hey
/// kitchen add milk" comes out in one breath. So a recording starts this far
/// back, wake word included; [`Utterance`] takes it out of the transcript.
const LOOK_BACK: usize = SAMPLE_RATE as usize * 3 / 2;

/// How much of what someone starts to say to check for the wake word: enough
/// for "hey" and a name.
const OPENING: usize = SAMPLE_RATE as usize * 13 / 10;

/// How long to wait for someone to start talking.
const PATIENCE: usize = SAMPLE_RATE as usize * 6;

/// Nobody's shopping command is this long; it's a TV or a conversation.
const LONGEST: usize = SAMPLE_RATE as usize * 15;

/// A pause this long, in seconds, ends the command.
const PAUSE: f32 = 0.8;

/// How long someone can have been talking before it's noticed.
const ONSET: usize = SAMPLE_RATE as usize * 2 / 5;

/// How long the last part of the wake word can take, in seconds.
const TAIL: f32 = 0.4;

#[derive(Debug, PartialEq, Eq)]
pub enum Heard {
    /// Nothing to act on (yet).
    Nothing,
    /// The wake word; now recording a command.
    WakeWord,
    /// Someone started, then stopped, talking: transcribing takes a moment,
    /// so call [`Listener::transcribe`] once that's on screen.
    Speech,
    /// Nobody said anything.
    Silence,
}

pub struct Listener {
    wake_word: WakeWord,
    phrase: String,
    /// The wake word model is quick, but hears some names badly, above all
    /// in a room with an echo. Speech-to-text does much better, and is only
    /// needed when someone starts talking.
    openings: Option<Openings>,
    voice_activity: VoiceActivityDetector,
    recognizer: OfflineRecognizer,
    /// While waiting: the last [`LOOK_BACK`], or since someone started
    /// talking. While recording: everything.
    audio: Vec<f32>,
    recording: bool,
    /// How much of `audio` was there before anyone could answer.
    head_start: usize,
    /// Where in `audio` the last part of the wake word starts.
    wake_word_end: usize,
}

impl Listener {
    pub fn new(models: &Models, options: &Voice) -> Result<Self, String> {
        let wake_word = WakeWord::new(models, &options.wake_word, options.wake_sensitivity)?;

        let voice_activity = detect_speech(models, PAUSE)?;
        let openings = match options.wake_sensitivity {
            Sensitivity::Low => None,
            Sensitivity::Medium | Sensitivity::High => Some(Openings {
                voice_activity: detect_speech(models, 0.3)?,
                heard: None,
            }),
        };

        let mut config = OfflineRecognizerConfig::default();
        let model = &mut config.model_config;
        model.transducer.encoder = Some(models.file("speech-to-text/encoder.onnx")?);
        model.transducer.decoder = Some(models.file("speech-to-text/decoder.onnx")?);
        model.transducer.joiner = Some(models.file("speech-to-text/joiner.onnx")?);
        model.model_type = Some("nemo_transducer".into());
        model.tokens = Some(models.file("speech-to-text/tokens.txt")?);
        // Leaves a core of the Pi's four to the screen.
        model.num_threads = 3;
        let recognizer =
            OfflineRecognizer::create(&config).ok_or("can't load the speech-to-text model")?;

        Ok(Listener {
            wake_word,
            phrase: options.wake_word.clone(),
            openings,
            voice_activity,
            recognizer,
            audio: Vec::new(),
            recording: false,
            head_start: 0,
            wake_word_end: 0,
        })
    }

    /// Feed the next bit of audio, 16 kHz mono.
    pub fn hear(&mut self, samples: &[f32]) -> Heard {
        self.audio.extend_from_slice(samples);
        if !self.recording {
            let spotted = match self.wake_word.heard_in(samples) {
                Some(ago) => {
                    self.keep(LOOK_BACK);
                    Some(self.audio.len().saturating_sub(ago))
                }
                None => self.check_opening(samples),
            };
            let Some(wake_word_end) = spotted else {
                return Heard::Nothing;
            };
            eprintln!("kitchen-voice: heard the wake word");
            self.wake_word_end = wake_word_end;
            self.voice_activity.reset();
            self.voice_activity.clear();
            self.voice_activity.accept_waveform(&self.audio);
            self.recording = true;
            self.head_start = self.audio.len();
            return Heard::WakeWord;
        }

        self.voice_activity.accept_waveform(samples);
        if !self.voice_activity.is_empty() || self.audio.len() > LONGEST {
            return Heard::Speech;
        }
        if !self.voice_activity.detected() && self.audio.len() > self.head_start + PATIENCE {
            self.stop();
            return Heard::Silence;
        }
        Heard::Nothing
    }

    /// Drop all but the last `samples` of the audio.
    fn keep(&mut self, samples: usize) {
        let excess = self.audio.len().saturating_sub(samples);
        self.audio.drain(..excess);
    }

    /// If someone has just started talking, check whether it was with the
    /// wake word. Returns where in the audio its last part starts.
    fn check_opening(&mut self, samples: &[f32]) -> Option<usize> {
        let Some(openings) = &mut self.openings else {
            self.keep(LOOK_BACK);
            return None;
        };
        let Some(length) = openings.hear(samples) else {
            let so_far = openings.so_far();
            self.keep(LOOK_BACK.max(so_far));
            return None;
        };
        self.keep(length);
        let (tokens, times) = self.recognize(&self.audio)?;
        let times = times.filter(|t| t.len() == tokens.len())?;
        // Where each word starts, among the tokens.
        let starts: Vec<usize> = (0..tokens.len())
            .filter(|i| *i == 0 || tokens[*i].starts_with([' ', '▁']))
            .collect();
        let ends = starts.iter().skip(1).copied().chain([tokens.len()]);
        let words: Vec<String> = starts
            .iter()
            .zip(ends)
            .map(|(start, end)| tokens[*start..end].concat())
            .collect();
        let words: Vec<&str> = words.iter().map(String::as_str).collect();
        let count = sounds_like::wake_word(&words, &self.phrase)?;
        let end = starts.get(count).copied().unwrap_or(tokens.len());
        // Not 0, which is for no wake word.
        Some(((times[end - 1] * SAMPLE_RATE as f32) as usize).max(1))
    }

    /// The tokens in `audio`, and when each starts.
    fn recognize(&self, audio: &[f32]) -> Option<(Vec<String>, Option<Vec<f32>>)> {
        let stream = self.recognizer.create_stream();
        stream.accept_waveform(SAMPLE_RATE, audio);
        self.recognizer.decode(&stream);
        let result = stream.get_result()?;
        Some((result.tokens, result.timestamps))
    }

    /// Record a command without waiting for the wake word.
    pub fn start(&mut self) {
        self.stop();
        self.recording = true;
    }

    /// Go back to waiting for the wake word.
    pub fn stop(&mut self) {
        self.audio.clear();
        self.voice_activity.reset();
        self.voice_activity.clear();
        self.wake_word.reset();
        if let Some(openings) = &mut self.openings {
            openings.reset();
        }
        self.recording = false;
        self.head_start = 0;
        self.wake_word_end = 0;
    }

    /// What was said, after [`Heard::Speech`]. `None` if that was only the
    /// wake word, or a noise: still recording then.
    pub fn transcribe(&mut self) -> Option<Utterance> {
        let started = Instant::now();
        let text = match self.recognize(&self.audio) {
            Some((tokens, times)) => self
                .after_wake_word(&tokens, times.as_deref())
                .unwrap_or_else(|| tokens.concat().replace('▁', " ")),
            None => String::new(),
        };
        let length = Duration::from_secs_f32(self.audio.len() as f32 / SAMPLE_RATE as f32);
        // Not the words: what's said in the kitchen doesn't belong in a log.
        let peak = self.audio.iter().fold(0.0f32, |max, s| max.max(s.abs()));
        eprintln!(
            "kitchen-voice: transcribed {length:.1?} of speech in {:.2?}, at {:.0} dB",
            started.elapsed(),
            20.0 * peak.max(1e-5).log10()
        );

        let wake_word = (self.head_start > 0).then_some(self.phrase.as_str());
        let said = Utterance::new(&text, wake_word);
        if said.is_empty() && self.audio.len() <= LONGEST {
            // Someone may just have started on the actual command.
            let recent = self.audio.len().saturating_sub(ONSET);
            let recent = self.audio.split_off(recent);
            self.start();
            self.voice_activity.accept_waveform(&recent);
            self.audio = recent;
            return None;
        }
        self.stop();
        (!said.is_empty()).then_some(said)
    }

    /// The words that start after the wake word, going by the time of each.
    /// More reliable than recognizing it in the text, where a mumbled one
    /// can turn into anything.
    fn after_wake_word(&self, tokens: &[String], times: Option<&[f32]>) -> Option<String> {
        let times = times.filter(|t| t.len() == tokens.len())?;
        let end = self.wake_word_end as f32 / SAMPLE_RATE as f32;
        // A word is a token that starts with a space, and the ones after it
        // that don't.
        let start = tokens
            .iter()
            .zip(times)
            .position(|(token, time)| {
                let word = token.trim_start_matches([' ', '▁']);
                // "Demeter" can come out as "the meet her".
                let leftover = *time < end + TAIL && is_tail_of(word, &self.phrase);
                word.len() < token.len() && *time > end && !leftover
            })
            .unwrap_or(tokens.len());
        let start = if self.wake_word_end == 0 { 0 } else { start };
        Some(tokens[start..].concat().replace('▁', " "))
    }

    pub fn is_recording(&self) -> bool {
        self.recording
    }
}

fn detect_speech(models: &Models, pause: f32) -> Result<VoiceActivityDetector, String> {
    let config = VadModelConfig {
        silero_vad: SileroVadModelConfig {
            model: Some(models.file("silero_vad.onnx")?),
            threshold: 0.5,
            min_silence_duration: pause,
            min_speech_duration: 0.2,
            window_size: 512,
            max_speech_duration: (LONGEST / SAMPLE_RATE as usize) as f32,
        },
        sample_rate: SAMPLE_RATE,
        num_threads: 1,
        ..Default::default()
    };
    VoiceActivityDetector::create(&config, 30.0)
        .ok_or_else(|| "can't load the voice activity model".into())
}

/// Notices when someone starts talking.
struct Openings {
    voice_activity: VoiceActivityDetector,
    /// How much has been heard since someone started talking, [`ONSET`]
    /// included. 0 once it's been checked, `None` while it's quiet.
    heard: Option<usize>,
}

impl Openings {
    /// Returns how much of the latest audio to check, once there is enough
    /// or it went quiet again.
    fn hear(&mut self, samples: &[f32]) -> Option<usize> {
        self.voice_activity.accept_waveform(samples);
        // Only the start of it matters.
        self.voice_activity.clear();
        let talking = self.voice_activity.detected();
        match self.heard {
            None if talking => {
                self.heard = Some(ONSET + samples.len());
                None
            }
            None => None,
            Some(0) => {
                if !talking {
                    self.heard = None;
                }
                None
            }
            Some(before) => {
                let heard = before + samples.len();
                if talking && heard < ONSET + OPENING {
                    self.heard = Some(heard);
                    return None;
                }
                self.heard = talking.then_some(0);
                Some(heard)
            }
        }
    }

    fn so_far(&self) -> usize {
        self.heard.unwrap_or(0)
    }

    fn reset(&mut self) {
        self.voice_activity.reset();
        self.voice_activity.clear();
        self.heard = None;
    }
}

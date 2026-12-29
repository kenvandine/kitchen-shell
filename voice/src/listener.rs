//! From microphone audio to commands: wait for the wake word, record until
//! the speaker stops, transcribe.

use crate::models::Models;
use crate::skills::{is_tail_of, Utterance};
use crate::wake_word::WakeWord;
use crate::SAMPLE_RATE;
use kitchen_config::Voice;
use sherpa_onnx::{
    OfflineRecognizer, OfflineRecognizerConfig, SileroVadModelConfig, VadModelConfig,
    VoiceActivityDetector,
};
use std::time::{Duration, Instant};

/// The wake word is only recognized a moment after it was said, and "hey
/// kitchen add milk" comes out in one breath. So a recording starts this far
/// back, wake word included; [`Utterance`] takes it out of the transcript.
const LOOK_BACK: usize = SAMPLE_RATE as usize * 3 / 2;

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
    voice_activity: VoiceActivityDetector,
    recognizer: OfflineRecognizer,
    /// While waiting: the last [`LOOK_BACK`]. While recording: everything.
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

        let config = VadModelConfig {
            silero_vad: SileroVadModelConfig {
                model: Some(models.file("silero_vad.onnx")?),
                threshold: 0.5,
                min_silence_duration: PAUSE,
                min_speech_duration: 0.2,
                window_size: 512,
                max_speech_duration: (LONGEST / SAMPLE_RATE as usize) as f32,
            },
            sample_rate: SAMPLE_RATE,
            num_threads: 1,
            ..Default::default()
        };
        let voice_activity = VoiceActivityDetector::create(&config, 30.0)
            .ok_or("can't load the voice activity model")?;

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
            let excess = self.audio.len().saturating_sub(LOOK_BACK);
            self.audio.drain(..excess);
            let Some(ago) = self.wake_word.heard_in(samples) else {
                return Heard::Nothing;
            };
            eprintln!("kitchen-voice: heard the wake word");
            self.wake_word_end = self.audio.len().saturating_sub(ago);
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
        self.recording = false;
        self.head_start = 0;
        self.wake_word_end = 0;
    }

    /// What was said, after [`Heard::Speech`]. `None` if that was only the
    /// wake word, or a noise: still recording then.
    pub fn transcribe(&mut self) -> Option<Utterance> {
        let started = Instant::now();
        let stream = self.recognizer.create_stream();
        stream.accept_waveform(SAMPLE_RATE, &self.audio);
        self.recognizer.decode(&stream);
        let text = match stream.get_result() {
            Some(result) => self
                .after_wake_word(&result.tokens, result.timestamps.as_deref())
                .unwrap_or(result.text),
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

//! Spotting the wake word.
//!
//! The model spots any phrase, given as the tokens it was trained on, so
//! changing the wake word needs no training. Splitting a phrase into those
//! tokens is the job of the SentencePiece model that ships with it. That's
//! a small, simple format, so it's read here rather than pulling in the
//! SentencePiece library.

use crate::models::Models;
use crate::SAMPLE_RATE;
use kitchen_config::Sensitivity;
use sherpa_onnx::{KeywordSpotter, KeywordSpotterConfig, OnlineStream};
use std::collections::HashMap;

pub struct WakeWord {
    spotter: KeywordSpotter,
    stream: OnlineStream,
    /// Samples fed to `stream`.
    fed: usize,
}

impl WakeWord {
    /// Listens for `phrase`, with or without a "hey" in front.
    pub fn new(models: &Models, phrase: &str, sensitivity: Sensitivity) -> Result<Self, String> {
        let hey = format!("hey {phrase}");
        match phrase.starts_with("hey ") {
            true => Self::any_of(models, &[phrase], sensitivity),
            false => Self::any_of(models, &[phrase, &hey], sensitivity),
        }
    }

    fn any_of(models: &Models, phrases: &[&str], sensitivity: Sensitivity) -> Result<Self, String> {
        Self::spelled(models, phrases, 1, sensitivity)
    }

    pub fn spelled(
        models: &Models,
        phrases: &[&str],
        spellings: usize,
        sensitivity: Sensitivity,
    ) -> Result<Self, String> {
        let vocabulary = std::fs::read(models.file("wake-word/bpe.model")?)
            .map_err(|e| e.to_string())
            .and_then(|bytes| Vocabulary::parse(&bytes))
            .map_err(|e| format!("can't read the wake word vocabulary: {e}"))?;
        // The boost makes the phrase easier to match, the threshold is how
        // sure the model has to be.
        let (boost, threshold) = match sensitivity {
            Sensitivity::Low => (1.0, 0.35),
            Sensitivity::Medium => (1.5, 0.2),
            Sensitivity::High => (2.5, 0.1),
        };
        let mut keywords = Vec::new();
        for phrase in phrases {
            let splits = vocabulary.splits(phrase, spellings);
            if splits.is_empty() {
                return Err(format!("can't listen for {phrase:?}"));
            }
            for tokens in splits {
                keywords.push(format!("{} :{boost} #{threshold}", tokens.join(" ")));
            }
        }
        let mut config = KeywordSpotterConfig {
            keywords_buf: Some(keywords.join("\n")),
            ..Default::default()
        };
        let model = &mut config.model_config;
        model.transducer.encoder = Some(models.file("wake-word/encoder.onnx")?);
        model.transducer.decoder = Some(models.file("wake-word/decoder.onnx")?);
        model.transducer.joiner = Some(models.file("wake-word/joiner.onnx")?);
        model.tokens = Some(models.file("wake-word/tokens.txt")?);
        model.num_threads = 1;

        let spotter = KeywordSpotter::create(&config).ok_or("can't load the wake word model")?;
        let stream = spotter.create_stream();
        Ok(WakeWord {
            spotter,
            stream,
            fed: 0,
        })
    }

    /// Feed the next bit of audio. If it completed the wake word, returns how
    /// many samples ago the last part of it was said: recognizing it takes
    /// a moment.
    pub fn heard_in(&mut self, samples: &[f32]) -> Option<usize> {
        self.fed += samples.len();
        self.stream.accept_waveform(SAMPLE_RATE, samples);
        while self.spotter.is_ready(&self.stream) {
            self.spotter.decode(&self.stream);
            let found = self.spotter.get_result(&self.stream);
            if let Some(found) = found.filter(|r| !r.keyword.is_empty()) {
                let last = found.timestamps.last().copied().unwrap_or(0.0);
                let last = (f64::from(last) * f64::from(SAMPLE_RATE)) as usize;
                let ago = self.fed.saturating_sub(last);
                self.reset();
                return Some(ago);
            }
        }
        None
    }

    /// Forget what was heard so far.
    pub fn reset(&mut self) {
        self.stream = self.spotter.create_stream();
        self.fed = 0;
    }
}

/// The word pieces of a SentencePiece unigram model, with their log
/// probabilities.
struct Vocabulary {
    scores: HashMap<String, f32>,
    longest: usize,
}

impl Vocabulary {
    /// Read the pieces from a `ModelProto`: field 1, repeated, is
    /// `{ 1: piece (string), 2: score (float), 3: type (enum) }`.
    fn parse(model: &[u8]) -> Result<Self, String> {
        const NORMAL: u64 = 1;
        const TRAINER_SPEC: u64 = 2;
        const MODEL_TYPE: u64 = 3;
        const UNIGRAM: u64 = 1;

        let mut scores = HashMap::new();
        for (field, value) in Fields(model) {
            match (field, value?) {
                (1, Value::Bytes(piece)) => {
                    let (mut text, mut score, mut kind) = (None, 0.0, NORMAL);
                    for (field, value) in Fields(piece) {
                        match (field, value?) {
                            (1, Value::Bytes(b)) => text = std::str::from_utf8(b).ok(),
                            (2, Value::Fixed32(bits)) => score = f32::from_bits(bits),
                            (3, Value::Varint(n)) => kind = n,
                            _ => {}
                        }
                    }
                    if let (Some(text), NORMAL) = (text, kind) {
                        scores.insert(text.to_string(), score);
                    }
                }
                (TRAINER_SPEC, Value::Bytes(spec)) => {
                    for (field, value) in Fields(spec) {
                        if let (MODEL_TYPE, Value::Varint(n)) = (field, value?) {
                            if n != UNIGRAM {
                                return Err("not a unigram model".into());
                            }
                        }
                    }
                }
                _ => {}
            }
        }
        if scores.is_empty() {
            return Err("no word pieces in it".into());
        }
        let longest = scores.keys().map(|p| p.chars().count()).max().unwrap_or(0);
        Ok(Vocabulary { scores, longest })
    }

    /// The `n` most probable ways to split `phrase` into pieces, best first.
    /// The model learned to write each word one way, but for a name it's
    /// hardly seen, it's anyone's guess which.
    fn splits(&self, phrase: &str, n: usize) -> Vec<Vec<String>> {
        let text: Vec<char> = phrase
            .split_whitespace()
            .flat_map(|w| std::iter::once('▁').chain(w.to_uppercase().chars().collect::<Vec<_>>()))
            .collect();
        // best[i]: the best splits of the first i characters.
        let mut best: Vec<Vec<(f32, Vec<String>)>> = vec![Vec::new(); text.len() + 1];
        best[0].push((0.0, Vec::new()));
        for end in 1..=text.len() {
            let mut found = Vec::new();
            for start in end.saturating_sub(self.longest)..end {
                let piece: String = text[start..end].iter().collect();
                if let Some(score) = self.scores.get(&piece) {
                    for (before, pieces) in &best[start] {
                        let mut pieces = pieces.clone();
                        pieces.push(piece.clone());
                        found.push((before + score, pieces));
                    }
                }
            }
            found.sort_by(|a, b| b.0.total_cmp(&a.0));
            found.truncate(n);
            best[end] = found;
        }
        let all = best.pop().unwrap_or_default();
        all.into_iter()
            .map(|(_, pieces)| pieces)
            .filter(|p| !p.is_empty())
            .collect()
    }
}

enum Value<'a> {
    Varint(u64),
    Bytes(&'a [u8]),
    Fixed32(u32),
    Fixed64,
}

/// The fields of a serialized protocol buffer message.
struct Fields<'a>(&'a [u8]);

impl<'a> Fields<'a> {
    fn varint(&mut self) -> Option<u64> {
        let mut n = 0;
        for shift in (0..64).step_by(7) {
            let (byte, rest) = self.0.split_first()?;
            self.0 = rest;
            n |= u64::from(byte & 0x7f) << shift;
            if byte & 0x80 == 0 {
                return Some(n);
            }
        }
        None
    }

    fn take(&mut self, n: usize) -> Option<&'a [u8]> {
        let (bytes, rest) = self.0.split_at_checked(n)?;
        self.0 = rest;
        Some(bytes)
    }

    fn field(&mut self) -> Option<(u64, Value<'a>)> {
        let key = self.varint()?;
        let value = match key & 7 {
            0 => Value::Varint(self.varint()?),
            1 => self.take(8).map(|_| Value::Fixed64)?,
            2 => {
                let len = self.varint()?;
                Value::Bytes(self.take(len.try_into().ok()?)?)
            }
            5 => Value::Fixed32(u32::from_le_bytes(self.take(4)?.try_into().ok()?)),
            _ => return None,
        };
        Some((key >> 3, value))
    }
}

impl<'a> Iterator for Fields<'a> {
    type Item = (u64, Result<Value<'a>, String>);

    fn next(&mut self) -> Option<Self::Item> {
        if self.0.is_empty() {
            return None;
        }
        Some(match self.field() {
            Some((field, value)) => (field, Ok(value)),
            None => {
                self.0 = &[];
                (0, Err("damaged file".into()))
            }
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A tiny model: just enough of the format.
    fn model(pieces: &[(&str, f32)]) -> Vec<u8> {
        let mut out = Vec::new();
        for (text, score) in pieces {
            let mut piece = vec![0x0a, text.len() as u8];
            piece.extend(text.as_bytes());
            piece.push(0x15);
            piece.extend(score.to_le_bytes());
            out.extend([0x0a, piece.len() as u8]);
            out.extend(piece);
        }
        out
    }

    #[test]
    fn splits_into_the_likeliest_pieces() {
        let v = Vocabulary::parse(&model(&[
            ("▁", -3.0),
            ("▁HE", -4.0),
            ("▁HEY", -20.0),
            ("Y", -4.0),
            ("H", -5.0),
            ("E", -5.0),
        ]))
        .unwrap();
        assert_eq!(v.splits("hey", 1), [["▁HE", "Y"]]);
        assert_eq!(v.splits("hey he", 1), [["▁HE", "Y", "▁HE"]]);
        let hey = v.splits("hey", 9);
        assert_eq!(hey.len(), 3);
        assert_eq!(hey[1], ["▁", "H", "E", "Y"]);
        assert_eq!(hey[2], ["▁HEY"]);
        assert!(v.splits("hex", 1).is_empty());
        assert!(v.splits("", 1).is_empty());
    }

    #[test]
    fn rejects_damaged_files() {
        let mut bytes = model(&[("▁HE", -4.0)]);
        bytes.pop();
        assert!(Vocabulary::parse(&bytes).is_err());
        assert!(Vocabulary::parse(&[]).is_err());
        assert!(Vocabulary::parse(&[0xff; 32]).is_err());
    }

    /// The examples from the model's documentation.
    #[test]
    #[ignore = "needs the speech models"]
    fn matches_the_real_model() {
        let bytes = std::fs::read(Models::locate().file("wake-word/bpe.model").unwrap()).unwrap();
        let v = Vocabulary::parse(&bytes).unwrap();
        for (phrase, tokens) in [
            ("hello world", "▁HE LL O ▁WORLD"),
            ("hi google", "▁HI ▁GO O G LE"),
            ("hey siri", "▁HE Y ▁S I RI"),
        ] {
            assert_eq!(v.splits(phrase, 1)[0].join(" "), tokens);
        }
    }
}

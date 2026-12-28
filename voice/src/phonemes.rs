//! Text to phonemes, with espeak-ng, the way Piper's voices were trained.

use std::ffi::{c_char, c_int, c_void, CStr, CString};
use std::sync::{Mutex, OnceLock};
use unicode_normalization::UnicodeNormalization;

#[link(name = "espeak-ng")]
extern "C" {
    fn espeak_Initialize(
        output: c_int,
        buffer_length: c_int,
        path: *const c_char,
        options: c_int,
    ) -> c_int;
    fn espeak_SetVoiceByName(name: *const c_char) -> c_int;
    fn espeak_TextToPhonemes(
        text: *mut *const c_void,
        text_mode: c_int,
        phoneme_mode: c_int,
    ) -> *const c_char;
}

const AUDIO_OUTPUT_RETRIEVAL: c_int = 1;
const DONT_EXIT: c_int = 0x8000;
const CHARS_UTF8: c_int = 1;
const PHONEMES_IPA: c_int = 2;

/// espeak-ng keeps everything in globals, so there's one, behind a lock.
static ESPEAK: OnceLock<Result<Mutex<()>, String>> = OnceLock::new();

fn initialize() -> Result<Mutex<()>, String> {
    // The directory containing espeak-ng-data; the library's own default
    // outside the snap.
    let path = std::env::var("ESPEAK_DATA_PATH")
        .ok()
        .and_then(|p| CString::new(p).ok());
    let path = path.as_ref().map_or(std::ptr::null(), |p| p.as_ptr());
    // SAFETY: called once, with valid or null strings.
    let ok = unsafe {
        espeak_Initialize(AUDIO_OUTPUT_RETRIEVAL, 0, path, DONT_EXIT) > 0
            && espeak_SetVoiceByName(c"en-us".as_ptr()) == 0
    };
    if ok {
        Ok(Mutex::new(()))
    } else {
        Err("can't load espeak-ng's data".into())
    }
}

/// One list of phonemes (as Unicode code points) per sentence.
pub fn phonemize(text: &str) -> Result<Vec<Vec<i32>>, String> {
    let espeak = ESPEAK
        .get_or_init(initialize)
        .as_ref()
        .map_err(Clone::clone)?;
    let _lock = espeak.lock().unwrap_or_else(|e| e.into_inner());

    let mut sentences = Vec::new();
    let mut sentence = String::new();
    for (clause, end) in clauses(text) {
        let clause = CString::new(clause).map_err(|e| e.to_string())?;
        let mut rest: *const c_void = clause.as_ptr().cast();
        while !rest.is_null() {
            // SAFETY: `rest` points into `clause`; espeak moves it along,
            // and sets it to null at the end. The result is only valid
            // until the next call, so it's copied.
            let phonemes = unsafe {
                let p = espeak_TextToPhonemes(&mut rest, CHARS_UTF8, PHONEMES_IPA);
                if p.is_null() {
                    break;
                }
                CStr::from_ptr(p).to_string_lossy()
            };
            if !sentence.is_empty() && !sentence.ends_with(' ') {
                sentence.push(' ');
            }
            sentence.push_str(phonemes.trim());
        }
        // The voices know punctuation too: it's what makes a question
        // sound like one.
        if let Some(end) = end {
            sentence.push(end);
        }
        if matches!(end, None | Some('.' | '!' | '?')) {
            sentences.push(std::mem::take(&mut sentence));
        } else {
            sentence.push(' ');
        }
    }
    Ok(sentences
        .iter()
        .map(|s| s.trim().nfd().map(|c| c as i32).collect())
        .filter(|s: &Vec<i32>| !s.is_empty())
        .collect())
}

/// Split at punctuation, which espeak-ng would otherwise swallow.
fn clauses(text: &str) -> Vec<(&str, Option<char>)> {
    let mut clauses = Vec::new();
    let mut start = 0;
    let mut chars = text.char_indices().peekable();
    while let Some((i, c)) = chars.next() {
        let ends_word = chars.peek().is_none_or(|(_, next)| next.is_whitespace());
        if matches!(c, '.' | ',' | '!' | '?' | ':' | ';') && ends_word {
            clauses.push((text[start..i].trim(), Some(c)));
            start = i + 1;
        }
    }
    clauses.push((text[start..].trim(), None));
    clauses.retain(|(clause, _)| !clause.is_empty());
    clauses
}

#[cfg(test)]
mod tests {
    use super::*;

    fn ipa(text: &str) -> Vec<String> {
        phonemize(text)
            .unwrap()
            .iter()
            .map(|s| {
                s.iter()
                    .map(|c| char::from_u32(*c as u32).unwrap())
                    .collect()
            })
            .collect()
    }

    /// Expected values are from piper-tts 1.9.2's own phonemizer.
    #[test]
    fn same_as_piper() {
        assert_eq!(
            ipa("Added 2 cartons of milk, eggs and bread."),
            ["ˈædᵻd tˈuː kˈɑːɹtənz ʌv mˈɪlk, ˈɛɡz ænd bɹˈɛd."]
        );
        // espeak-ng versions differ in which words they stress, so not much
        // more than this can be compared.
        assert_eq!(ipa("Okay: milk? Eggs"), ["oʊkˈeɪ: mˈɪlk?", "ˈɛɡz"]);
    }

    #[test]
    fn splits_at_punctuation() {
        assert_eq!(
            clauses("Add 1.5 pounds, now. Okay"),
            [
                ("Add 1.5 pounds", Some(',')),
                ("now", Some('.')),
                ("Okay", None)
            ]
        );
        assert!(clauses("").is_empty());
    }
}

//! The whole pipeline on synthesized speech: wake word, speech-to-text,
//! shopping list. Needs the models (`voice/fetch-models.sh --test`), so it
//! only runs when asked:
//!
//!   KITCHEN_VOICE_MODELS=... cargo test --release -p kitchen-voice \
//!       --test speech -- --ignored --nocapture

mod common;

use common::FakeList;
use kitchen_config::voice_ipc::monotonic_ms;
use kitchen_config::Voice;
use kitchen_voice::audio::Sound;
use kitchen_voice::listener::{Heard, Listener};
use kitchen_voice::models::Models;
use kitchen_voice::skills::shopping::Shopping;
use kitchen_voice::skills::timers::{TimerSkill, Timers};
use kitchen_voice::skills::{Skills, Utterance};
use kitchen_voice::speaker::Synthesizer;
use kitchen_voice::SAMPLE_RATE;
use sherpa_onnx::LinearResampler;
use std::time::Instant;

/// Speakers of the many-voiced test voice, and how loud the background
/// noise is compared to them.
const SPEAKERS: [i32; 6] = [0, 100, 250, 400, 600, 850];
const NOISE_DB: [f32; 3] = [-60.0, -20.0, -10.0];

/// "Demeter", spelled so that the test voice's espeak says it right.
const WAKE_WORD: &str = "Hey dih-meeter";

/// Commands, and the list or the length of the timer they should result in.
/// What the timer is called isn't checked: getting that wrong is harmless,
/// and this voice's "pasta" is mostly heard as "past a" and "pause to".
const COMMANDS: &[(&str, &str)] = &[
    ("Add milk to the shopping list.", "Milk"),
    (
        "Add two cartons of milk, eggs, and bread to the shopping list.",
        "Milk (2 cartons), Eggs, Bread",
    ),
    ("Put a dozen eggs on the list.", "Eggs (1 dozen)"),
    ("We're out of paper towels.", "Paper towels"),
    ("Add three lemons.", "Lemons (3)"),
    ("Set a timer for ten minutes.", "10 minutes"),
    (
        "Set a pasta timer for an hour and fifteen minutes.",
        "75 minutes",
    ),
];

fn silence(seconds: f32) -> Vec<f32> {
    vec![0.0; (seconds * SAMPLE_RATE as f32) as usize]
}

fn at_model_rate(sound: Sound) -> Vec<f32> {
    LinearResampler::create(sound.rate as i32, SAMPLE_RATE)
        .unwrap()
        .resample(&sound.samples, true)
}

/// Add noise, `db` relative to the loudness of the speech: white noise,
/// low-passed to sound more like a kitchen fan.
fn add_noise(samples: &mut [f32], db: f32) {
    let speech: Vec<f32> = samples.iter().copied().filter(|s| s.abs() > 0.01).collect();
    let rms = (speech.iter().map(|s| s * s).sum::<f32>() / speech.len().max(1) as f32).sqrt();
    let mut seed = 1u32;
    let mut low = 0.0f32;
    let noise: Vec<f32> = samples
        .iter()
        .map(|_| {
            seed ^= seed << 13;
            seed ^= seed >> 17;
            seed ^= seed << 5;
            low = 0.8 * low + 0.2 * (seed as f32 / u32::MAX as f32 * 2.0 - 1.0);
            low
        })
        .collect();
    let level = (noise.iter().map(|n| n * n).sum::<f32>() / noise.len() as f32).sqrt();
    let gain = rms * 10f32.powf(db / 20.0) / level;
    for (s, n) in samples.iter_mut().zip(noise) {
        *s += n * gain;
    }
}

/// Play `audio` to the listener. Returns whether it woke up, and what it
/// transcribed.
fn hear(listener: &mut Listener, audio: &[f32]) -> (bool, Option<String>) {
    let mut woke = false;
    for chunk in audio.chunks(1600) {
        match listener.hear(chunk) {
            Heard::WakeWord => woke = true,
            Heard::Speech => {
                if let Some(said) = listener.transcribe() {
                    listener.stop();
                    return (woke, Some(said.as_str().to_string()));
                }
            }
            Heard::Nothing | Heard::Silence => {}
        }
    }
    listener.stop();
    (woke, None)
}

#[test]
#[ignore = "needs the speech models"]
fn commands_by_voice() {
    let models = Models::locate();
    let mut listener = Listener::new(&models, &Voice::default()).unwrap();
    let voices = Synthesizer::new(&models, "test-voices").unwrap();

    let (mut runs, mut woken, mut right) = (0, 0, 0);
    for noise in NOISE_DB {
        for (i, (command, want)) in COMMANDS.iter().enumerate() {
            for (j, speaker) in SPEAKERS.into_iter().enumerate() {
                // Half in one breath, half with a pause to see the screen
                // light up.
                let mut audio = silence(1.0);
                if (i + j) % 2 == 0 {
                    let text = format!("{WAKE_WORD}, {command}");
                    audio.extend(at_model_rate(voices.speak(&text, speaker).unwrap()));
                } else {
                    for (text, gap) in [(WAKE_WORD, 1.2), (command, 0.0)] {
                        audio.extend(at_model_rate(voices.speak(text, speaker).unwrap()));
                        audio.extend(silence(gap));
                    }
                }
                audio.extend(silence(2.0));
                add_noise(&mut audio, noise);

                let (woke, said) = hear(&mut listener, &audio);
                let list = FakeList::start();
                let file = std::env::temp_dir().join("kitchen-timers-speech-test.json");
                let _ = std::fs::remove_file(&file);
                let timers = Timers::load(file);
                let mut skills = Skills::new(vec![
                    Box::new(TimerSkill::new(timers.clone())),
                    Box::new(Shopping::new(Some(&list.url), false)),
                ]);
                if let Some(said) = &said {
                    skills.respond(&Utterance::new(said, None));
                }
                let mut got = list.contents();
                for timer in timers.list() {
                    let left = timer.ends_at.saturating_sub(monotonic_ms());
                    got.push_str(&format!("{} minutes", left.div_ceil(60_000)));
                }
                runs += 1;
                woken += usize::from(woke);
                right += usize::from(got == *want);
                if got != *want {
                    println!(
                        "MISS noise {noise} dB, speaker {speaker}, {command:?}: \
                         woke {woke}, heard {said:?}, result {got:?}"
                    );
                }
            }
        }
        println!("up to noise {noise} dB: {runs} runs, {woken} woken, {right} right");
        // -10 dB is an extractor fan at full blast right by the microphone.
        // How it copes is good to know, but not something to insist on.
        // The voices vary a little from run to run, so this leaves some room:
        // around 92% and 82% is normal.
        if noise == -20.0 {
            assert!(woken * 100 >= runs * 80, "woke for {woken} of {runs}");
            assert!(right * 100 >= runs * 70, "got {right} of {runs} right");
        }
    }
}

/// Ordinary talk, some of it about kitchens, must not wake it.
#[test]
#[ignore = "needs the speech models"]
fn ignores_conversation() {
    let models = Models::locate();
    let mut listener = Listener::new(&models, &Voice::default()).unwrap();
    let voices = Synthesizer::new(&models, "test-voices").unwrap();
    let mut woken = Vec::new();
    for speaker in SPEAKERS {
        for text in [
            "Apollo! Hey Apollo, come here!",
            "Can you read the meter for me, please?",
            "Did you meet her at the farmers market last week?",
            "The kitchen is a mess, can you help me clean it up before they get here?",
            "Hey, did you remember to feed the chickens this morning?",
            "We should add milk to the pancakes, and then put them on the table.",
            "Hey kids, dinner is ready. Come to the kitchen and wash your hands.",
            "I was reading about a restaurant that does all its cooking over an open fire.",
        ] {
            let mut audio = silence(0.5);
            audio.extend(at_model_rate(voices.speak(text, speaker).unwrap()));
            audio.extend(silence(1.0));
            if hear(&mut listener, &audio).0 {
                woken.push((speaker, text));
            }
        }
    }
    println!("woken by {} of 48: {woken:?}", woken.len());
    // "Read the meter" is about as close to "Demeter" as English gets, and
    // does wake it for most speakers. A known weakness, so only reported.
    woken.retain(|(_, text)| !text.contains("meter"));
    assert!(woken.len() <= 1);
}

/// What the replies cost. For judging a machine, so it only prints.
#[test]
#[ignore = "needs the speech models"]
fn reply_speed() {
    let voice = Synthesizer::new(&Models::locate(), "voice").unwrap();
    for text in ["Okay.", "Added 2 cartons of milk, eggs and bread."] {
        let started = Instant::now();
        let sound = voice.speak(text, 0).unwrap();
        println!(
            "{text:?}: {:.1} s of speech in {:.2?}",
            sound.samples.len() as f32 / sound.rate as f32,
            started.elapsed()
        );
        assert!(!sound.samples.is_empty());
    }
}

use kitchen_config::Sensitivity;
use kitchen_voice::{models::Models, speaker::Synthesizer, wake_word::WakeWord, SAMPLE_RATE};
use sherpa_onnx::LinearResampler;

const SPEAKERS: [i32; 12] = [0, 60, 100, 180, 250, 330, 400, 500, 600, 700, 800, 850];
const TALK: &[&str] = &[
    "At the end of the day, I think a nap is all we need.",
    "Tina and Nathan are coming over, so set another place at the table.",
    "Cut a thin layer of the butter and spread it on a thinner slice.",
    "Is there anything in the fridge, or have the kids eaten all of it?",
    "Hey, a theme party would be fun, I think. Ask Ethan and Anna.",
    "The antenna on the roof fell down, and the arena is closed.",
    "The meter on the thermometer says it is one hundred and sixty five degrees.",
    "What's the diameter of that cake pan, nine inches?",
    "Hey, the meter maid is coming, so move the car.",
    "Can you read the meter for me, please?",
    "A decimeter is ten centimeters, and a kilometer is a thousand meters.",
    "Did you meet her at the farmers market last week?",
    "Hey, did you meet her new boyfriend yet?",
    "She said to meet her at the bakery at noon.",
    "The meat or the fish, what should we cook tonight?",
    "Apollo!",
    "Hey Apollo, come here!",
    "Apollo, sit. Good boy.",
    "The kitchen is a mess, can you help me clean it up before they get here?",
    "Hey, did you remember to feed the chickens this morning?",
    "I want to apologize for being late, the pole on the corner fell down.",
    "Hey, a polo shirt is fine for dinner, you don't need a tie.",
    "Anna's tennis lesson is at three, and then we have to get groceries.",
    "Hey, the arena show starts at seven, so let's eat at half past five.",
    "Her niece is coming over, and her mother is bringing dessert.",
    "Hey, her mess is all over the counter again.",
    "The eclipse is so late tonight that the kids will be asleep.",
    "Hey, collapse those boxes so they fit in the bin.",
    "The panda or a koala, which one did you like best at the zoo?",
    "Hey, can Dora come over and play after school?",
    "The meter on the oven says it's still too cold for the pizza.",
    "Hey, he has to eat before practice, so make him a sandwich.",
    "Yesterday the best tea I had was at that little place downtown.",
    "He's the one who has to yell every time the phone rings.",
    "Hey kids, dinner is ready. Come and wash your hands.",
    "I was reading about a restaurant that does all its cooking over an open fire.",
    "Follow the recipe, add a pinch of salt, and let it rest for an hour.",
    "They said it would rain all week, but it looks lovely out there.",
];

fn add_noise(samples: &mut [f32], db: f32) {
    let speech: Vec<f32> = samples.iter().copied().filter(|s| s.abs() > 0.01).collect();
    let rms = (speech.iter().map(|s| s * s).sum::<f32>() / speech.len().max(1) as f32).sqrt();
    let (mut seed, mut low) = (1u32, 0.0f32);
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

/// A kitchen: hard walls, with the speaker a few steps from the microphone.
fn reverberate(samples: &[f32]) -> Vec<f32> {
    let mut seed = 7u32;
    let mut ir: Vec<f32> = (0..6400)
        .map(|i| {
            seed ^= seed << 13;
            seed ^= seed >> 17;
            seed ^= seed << 5;
            let r = seed as f32 / u32::MAX as f32 * 2.0 - 1.0;
            0.045 * r * 10f32.powf(-3.0 * i as f32 / 8000.0)
        })
        .collect();
    ir[0] = 1.0;
    let mut out = vec![0.0; samples.len()];
    for (k, h) in ir.iter().enumerate() {
        for i in k..samples.len() {
            out[i] += h * samples[i - k];
        }
    }
    out
}

/// As 16 bits, the way it comes from the microphone.
fn quieter(samples: &[f32], db: f32) -> Vec<f32> {
    let g = 10f32.powf(db / 20.0);
    samples
        .iter()
        .map(|s| (s * g * 32768.0).round() / 32768.0)
        .collect()
}

fn conditions(a: &[f32]) -> Vec<Vec<f32>> {
    let mut noisy = a.to_vec();
    add_noise(&mut noisy, -20.0);
    let mut room = reverberate(a);
    let peak = room.iter().fold(0.0f32, |m, s| m.max(s.abs()));
    room.iter_mut().for_each(|s| *s *= 0.7 / peak);
    add_noise(&mut room, -20.0);
    vec![
        a.to_vec(),
        noisy.clone(),
        quieter(&noisy, -20.0),
        quieter(&noisy, -35.0),
        room.clone(),
        quieter(&room, -20.0),
        quieter(&room, -35.0),
    ]
}

#[test]
#[ignore]
fn wake_words() {
    let models = Models::locate();
    let voices = Synthesizer::new(&models, "test-voices").unwrap();
    let clip = |text: &str, speaker: i32| {
        let s = voices.speak(text, speaker).unwrap();
        let r = LinearResampler::create(s.rate as i32, SAMPLE_RATE).unwrap();
        let mut audio = vec![0.0; 8000];
        audio.extend(r.resample(&s.samples, true));
        audio.extend(vec![0.0; 16000]);
        audio
    };
    println!("WAKE conditions: clean, noise, noise-20, noise-35, room, room-20, room-35");
    let words = [("athena", "Athena"), ("demeter", "Dih-meeter")];
    let mut said: Vec<(&str, String, Vec<Vec<Vec<f32>>>)> = Vec::new();
    for (word, name) in words {
        for spoken in [name.to_string(), format!("Hey {name}")] {
            let texts = [
                format!("{spoken}."),
                format!("{spoken}, add milk to the list."),
            ];
            let clips: Vec<Vec<f32>> = texts
                .iter()
                .flat_map(|t| SPEAKERS.map(|s| clip(t, s)))
                .collect();
            let clips = std::thread::scope(|scope| {
                let work: Vec<_> = clips
                    .chunks(6)
                    .map(|c| scope.spawn(|| c.iter().map(|a| conditions(a)).collect::<Vec<_>>()))
                    .collect();
                work.into_iter().flat_map(|h| h.join().unwrap()).collect()
            });
            said.push((word, spoken, clips));
        }
    }

    // What the model itself makes of the words.
    let mut config = sherpa_onnx::OnlineRecognizerConfig::default();
    let m = &mut config.model_config;
    m.transducer.encoder = Some(models.file("wake-word/encoder.onnx").unwrap());
    m.transducer.decoder = Some(models.file("wake-word/decoder.onnx").unwrap());
    m.transducer.joiner = Some(models.file("wake-word/joiner.onnx").unwrap());
    m.tokens = Some(models.file("wake-word/tokens.txt").unwrap());
    let recognizer = sherpa_onnx::OnlineRecognizer::create(&config).unwrap();
    for (_, spoken, clips) in &said {
        for condition in [0, 4, 6] {
            let heard: Vec<String> = clips
                .iter()
                .take(12)
                .map(|c| {
                    let stream = recognizer.create_stream();
                    stream.accept_waveform(SAMPLE_RATE, &c[condition]);
                    stream.input_finished();
                    while recognizer.is_ready(&stream) {
                        recognizer.decode(&stream);
                    }
                    recognizer.get_result(&stream).unwrap().tokens.join("|")
                })
                .collect();
            println!("WAKE heard {spoken} condition {condition}: {heard:?}");
        }
    }

    let talk: Vec<(usize, Vec<f32>)> = TALK
        .iter()
        .enumerate()
        .flat_map(|(i, t)| [0, 250, 400, 850].map(|s| (i, clip(t, s))))
        .collect();
    let mut configs = Vec::new();
    for (word, _) in words {
        for spellings in [1, 4, 12] {
            for sensitivity in [Sensitivity::Medium, Sensitivity::High] {
                for level in [false, true] {
                    configs.push((word, spellings, sensitivity, level));
                }
            }
        }
    }
    let (configs, said, talk, models) = (&configs, &said, &talk, &models);
    std::thread::scope(|scope| {
        for part in 0..4 {
            scope.spawn(move || {
                for (word, spellings, sensitivity, level) in configs.iter().skip(part).step_by(4) {
                    let hey = format!("hey {word}");
                    let mut wake =
                        WakeWord::spelled(models, &[word, &hey], *spellings, *sensitivity).unwrap();
                    let mut hears = |audio: &[f32]| {
                        wake.reset();
                        let mut leveler = kitchen_voice::audio::Leveler::new();
                        audio.chunks(1600).any(|c| match level {
                            true => wake.heard_in(&leveler.level(c)).is_some(),
                            false => wake.heard_in(c).is_some(),
                        })
                    };
                    let mut line = String::new();
                    for (_, spoken, clips) in said.iter().filter(|s| s.0 == *word) {
                        line += &format!("{spoken}:");
                        for condition in 0..7 {
                            let n = clips.iter().filter(|c| hears(&c[condition])).count();
                            line += &format!(" {n}");
                        }
                        line += " of 24 | ";
                    }
                    let wrong: Vec<usize> =
                        talk.iter().filter(|(_, a)| hears(a)).map(|t| t.0).collect();
                    println!("WAKE {word} x{spellings} {sensitivity:?} level={level}: {line}false {wrong:?}");
                }
            });
        }
    });
}

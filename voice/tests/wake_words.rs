use kitchen_config::Sensitivity;
use kitchen_voice::{models::Models, speaker::Synthesizer, wake_word::WakeWord, SAMPLE_RATE};
use sherpa_onnx::LinearResampler;

const SPEAKERS: [i32; 12] = [0, 60, 100, 180, 250, 330, 400, 500, 600, 700, 800, 850];
const CANDIDATES: &[&[&str]] = &[
    &["demeter"],
    &["hey demeter"],
    &["demeter", "hey demeter"],
    &["demeter", "hey demeter", "dimeter", "hey dimeter"],
    &["demeter", "hey demeter", "the meter", "hey the meter"],
];
const TALK: &[&str] = &[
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
    let talk: Vec<(usize, Vec<f32>)> = TALK
        .iter()
        .enumerate()
        .flat_map(|(i, t)| [0, 250, 400, 700, 850].map(|s| (i, clip(t, s))))
        .collect();
    let hours = talk.iter().map(|t| t.1.len()).sum::<usize>() as f32 / 16000.0 / 60.0;
    println!("WAKE {hours:.1} minutes of talk");
    let said: Vec<(&str, Vec<Vec<f32>>)> = ["Dih-meeter", "Hey dih-meeter"]
        .into_iter()
        .map(|spoken| {
            let clips = [
                format!("{spoken}."),
                format!("{spoken}, add milk to the list."),
            ]
            .iter()
            .flat_map(|t| SPEAKERS.map(|s| clip(t, s)))
            .collect();
            (spoken, clips)
        })
        .collect();
    for phrases in CANDIDATES {
        for sensitivity in [Sensitivity::Low, Sensitivity::Medium, Sensitivity::High] {
            let mut wake = WakeWord::any_of(&models, phrases, sensitivity).unwrap();
            let mut hears = |audio: &[f32]| {
                wake.reset();
                audio.chunks(1600).any(|c| wake.heard_in(c).is_some())
            };
            let mut line = String::new();
            for (spoken, clips) in &said {
                line += &format!("{spoken}:");
                for db in [-60.0, -20.0, -10.0] {
                    let n = clips
                        .iter()
                        .filter(|a| {
                            let mut a = a.to_vec();
                            add_noise(&mut a, db);
                            hears(&a)
                        })
                        .count();
                    line += &format!(" {n}/{}", clips.len());
                }
                line += " ";
            }
            let wrong: Vec<usize> = talk.iter().filter(|(_, a)| hears(a)).map(|t| t.0).collect();
            println!("WAKE {phrases:?} {sensitivity:?}: {line}| false {wrong:?}");
        }
    }
}

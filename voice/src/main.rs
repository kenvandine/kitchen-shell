//! `kitchen-voice` - the voice service, and a few tools to set it up.
//!
//!   kitchen-voice                 run the service
//!   kitchen-voice devices         list microphones and speakers
//!   kitchen-voice say <text>      speak
//!   kitchen-voice do <command>    act on a typed command

use kitchen_config::voice_ipc::{self, State, Status};
use kitchen_config::Config;
use kitchen_voice::audio::{self, Microphone};
use kitchen_voice::listener::{Heard, Listener};
use kitchen_voice::models::Models;
use kitchen_voice::skills::shopping::Shopping;
use kitchen_voice::skills::{Skills, Utterance};
use kitchen_voice::speaker::{chime, Player, Synthesizer};
use kitchen_voice::status::StatusServer;
use std::path::PathBuf;
use std::process::ExitCode;
use std::sync::mpsc::{self, Sender};
use std::time::Duration;

/// Directory, among the models, of the voice that replies.
const VOICE: &str = "voice";

fn main() -> ExitCode {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let words = args.get(1..).unwrap_or_default().join(" ");
    let result = match args.first().map(String::as_str) {
        None => run(),
        Some("devices") => {
            devices();
            Ok(())
        }
        Some("say") if !words.is_empty() => say(&words),
        Some("do") if !words.is_empty() => read_config().map(|config| {
            let said = Utterance::new(&words, &config.voice.wake_word);
            println!("{}", skills(&config).respond(&said).text);
        }),
        _ => {
            eprintln!("usage: kitchen-voice [devices | say <text> | do <command>]");
            return ExitCode::from(2);
        }
    };
    match result {
        Ok(()) => ExitCode::SUCCESS,
        Err(e) => {
            eprintln!("kitchen-voice: {e}");
            ExitCode::FAILURE
        }
    }
}

/// Everything voice commands can do. New skills go here.
fn skills(config: &Config) -> Skills {
    Skills::new(vec![Box::new(Shopping::new(
        config.shopping_list.url.as_deref(),
        config.ignore_tls_errors,
    ))])
}

fn devices() {
    for (title, direction) in [
        ("Microphones", alsa::Direction::Capture),
        ("Speakers", alsa::Direction::Playback),
    ] {
        println!("{title} (\"auto\" picks the first):");
        let mut none = true;
        for d in audio::devices().iter().filter(|d| d.direction == direction) {
            println!("  {:40} {}", d.name, d.description);
            none = false;
        }
        if none {
            println!("  none");
        }
    }
}

fn say(text: &str) -> Result<(), String> {
    let config = read_config()?;
    let sound = Synthesizer::new(&Models::locate(), VOICE)?.speak(text, 0)?;
    audio::play(&config.voice.output_device, &sound)
}

enum Event {
    Audio(Vec<f32>),
    MicrophoneLost(String),
    /// From the shell's microphone button.
    Listen,
    Cancel,
    ConfigChanged,
}

fn run() -> Result<(), String> {
    let config = read_config()?;
    let (events, inbox) = mpsc::channel();

    let from_shell = events.clone();
    let status = StatusServer::start(
        &voice_ipc::socket_path(),
        Status::new(State::Unavailable, "Voice control is starting"),
        move |line| {
            let _ = match line {
                voice_ipc::LISTEN => from_shell.send(Event::Listen),
                voice_ipc::CANCEL => from_shell.send(Event::Cancel),
                _ => Ok(()),
            };
        },
    )
    .map_err(|e| format!("can't open the status socket: {e}"))?;

    let models = Models::locate();
    let mut listener = Listener::new(&models, &config.voice)?;
    let synthesizer = match config.voice.spoken_replies {
        true => Some(Synthesizer::new(&models, VOICE)?),
        false => None,
    };
    let player = Player::new(&config.voice.output_device);
    let mut skills = skills(&config);
    eprintln!("kitchen-voice: ready for {:?}", config.voice.wake_word);

    record(config.voice.input_device.clone(), events.clone());
    watch_config(config, events);

    for event in &inbox {
        let heard = match event {
            Event::Audio(samples) => {
                let heard = listener.hear(&samples);
                if heard == Heard::Nothing && !listener.is_recording() {
                    status.set(Status::new(State::Idle, ""));
                }
                heard
            }
            Event::MicrophoneLost(why) => {
                listener.stop();
                status.set(Status::new(State::Unavailable, why));
                continue;
            }
            Event::Listen => {
                listener.start();
                Heard::WakeWord
            }
            Event::Cancel => {
                listener.stop();
                skills.forget();
                continue;
            }
            // Settings reach into every part of this, so start over: exit,
            // and systemd starts us again.
            Event::ConfigChanged => return Ok(()),
        };
        match heard {
            Heard::Nothing => {}
            Heard::WakeWord => {
                status.set(Status::new(State::Listening, ""));
                player.play(chime());
            }
            Heard::Silence => skills.forget(),
            Heard::Speech => {
                let Some(said) = listener.transcribe() else {
                    continue;
                };
                status.set(Status::new(State::Thinking, said.as_str()));
                let reply = skills.respond(&said);
                status.set(Status::new(State::Replying, reply.text.as_str()));
                match synthesizer.as_ref().map(|s| s.speak(&reply.text, 0)) {
                    Some(Ok(sound)) => {
                        player.play(sound);
                        player.finish();
                    }
                    Some(Err(e)) => eprintln!("kitchen-voice: can't speak: {e}"),
                    None => {}
                }
                // What came in meanwhile was mostly our own voice.
                let mut changed = false;
                for event in inbox.try_iter() {
                    changed |= matches!(event, Event::ConfigChanged);
                }
                if changed {
                    return Ok(());
                }
                if reply.expects_answer {
                    listener.start();
                    status.set(Status::new(State::Listening, reply.text));
                }
            }
        }
    }
    Ok(())
}

/// Send audio from the microphone, and keep trying to get it back when it's
/// not there.
fn record(device: String, events: Sender<Event>) {
    std::thread::spawn(move || loop {
        let error = match Microphone::open(&device) {
            Ok(mut microphone) => loop {
                match microphone.read() {
                    Ok(samples) => {
                        if events.send(Event::Audio(samples)).is_err() {
                            return;
                        }
                    }
                    Err(e) => break e,
                }
            },
            Err(e) => e,
        };
        eprintln!("kitchen-voice: {error}");
        if events.send(Event::MicrophoneLost(error)).is_err() {
            return;
        }
        std::thread::sleep(Duration::from_secs(5));
    });
}

/// Watch for changes to the settings this service uses.
fn watch_config(config: Config, events: Sender<Event>) {
    std::thread::spawn(move || loop {
        std::thread::sleep(Duration::from_secs(2));
        // Sites and themes are the shell's business.
        let same = read_config().is_ok_and(|new| {
            new.voice == config.voice
                && new.shopping_list == config.shopping_list
                && new.ignore_tls_errors == config.ignore_tls_errors
        });
        if !same {
            let _ = events.send(Event::ConfigChanged);
            return;
        }
    });
}

/// Where the configure hook writes the normalized config; same as the shell.
fn read_config() -> Result<Config, String> {
    let path = match (
        std::env::var_os("KITCHEN_SHELL_CONFIG"),
        std::env::var_os("SNAP_DATA"),
    ) {
        (Some(path), _) => PathBuf::from(path),
        (None, Some(data)) => PathBuf::from(data).join("config.json"),
        (None, None) => PathBuf::from("config.json"),
    };
    let json = std::fs::read_to_string(&path)
        .map_err(|e| format!("can't read {}: {e}", path.display()))?;
    serde_json::from_str(&json).map_err(|e| format!("{}: {e}", path.display()))
}

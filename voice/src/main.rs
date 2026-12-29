//! `kitchen-voice` - the voice service, and a few tools to set it up.
//!
//!   kitchen-voice                 run the service
//!   kitchen-voice devices         list microphones and speakers
//!   kitchen-voice say <text>      speak
//!   kitchen-voice do <command>    have the running service act on a command

use kitchen_config::voice_ipc::{self, Message, State, Status, VOLUMES};
use kitchen_config::{Config, Voice};
use kitchen_voice::audio::{self, Microphone};
use kitchen_voice::listener::{Heard, Listener};
use kitchen_voice::models::Models;
use kitchen_voice::skills::shopping::Shopping;
use kitchen_voice::skills::timers::{TimerSkill, Timers};
use kitchen_voice::skills::{Skills, Utterance};
use kitchen_voice::speaker::{alarm, chime, Player, Synthesizer};
use kitchen_voice::status::StatusServer;
use std::collections::VecDeque;
use std::io::{BufRead, BufReader, Write};
use std::os::unix::net::UnixStream;
use std::path::PathBuf;
use std::process::ExitCode;
use std::sync::mpsc::{self, RecvTimeoutError, Sender};
use std::time::{Duration, Instant};

/// Directory, among the models, of the voice that replies.
const VOICE: &str = "voice";

/// From one alarm sound to the next: long enough in between to be heard
/// saying "stop".
const ALARM_EVERY: Duration = Duration::from_secs(4);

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
        Some("do") if !words.is_empty() => command(&words),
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
fn skills(config: &Config, timers: Timers) -> Skills {
    Skills::new(vec![
        // Before shopping, for "add five minutes to the timer".
        Box::new(TimerSkill::new(timers)),
        Box::new(Shopping::new(
            config.shopping_list.url.as_deref(),
            config.ignore_tls_errors,
        )),
    ])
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
    let sound = Synthesizer::new(&Models::locate(), VOICE)?
        .speak(text, 0)?
        .loud()
        .at_volume(read_volume());
    audio::play(&config.voice.output_device, &sound)
}

/// Have the running service act on `text`, and print its reply.
fn command(text: &str) -> Result<(), String> {
    let run = || -> std::io::Result<Option<String>> {
        let mut service = UnixStream::connect(voice_ipc::socket_path())?;
        writeln!(service, "{} {text}", voice_ipc::DO)?;
        let mut thinking = false;
        for line in BufReader::new(service).lines() {
            match serde_json::from_str(&line?)? {
                Message::Status(s) if s.state == State::Thinking => thinking = true,
                Message::Status(s) if s.state == State::Replying && thinking => {
                    return Ok(Some(s.text));
                }
                _ => {}
            }
        }
        Ok(None)
    };
    match run() {
        Ok(Some(reply)) => {
            println!("{reply}");
            Ok(())
        }
        Ok(None) => Err("the voice service stopped".into()),
        Err(e) => Err(format!("can't reach the voice service: {e}")),
    }
}

enum Event {
    Audio(Vec<f32>),
    MicrophoneLost(String),
    /// From the shell's microphone button.
    Listen,
    Cancel,
    StopTimer(u32),
    Volume(u8),
    /// Typed rather than spoken.
    Command(Utterance),
    ConfigChanged,
}

fn run() -> Result<(), String> {
    let config = read_config()?;
    let (events, inbox) = mpsc::channel();

    let from_shell = events.clone();
    let status = StatusServer::start(
        &voice_ipc::socket_path(),
        Status::new(State::Unavailable, "Voice control is starting"),
        read_volume(),
        move |line| {
            let _ = match line {
                voice_ipc::LISTEN => from_shell.send(Event::Listen),
                voice_ipc::CANCEL => from_shell.send(Event::Cancel),
                _ => match line.split_once(' ') {
                    Some((voice_ipc::DO, said)) => {
                        from_shell.send(Event::Command(Utterance::new(said, None)))
                    }
                    Some((voice_ipc::STOP_TIMER, id)) => match id.parse() {
                        Ok(id) => from_shell.send(Event::StopTimer(id)),
                        Err(_) => Ok(()),
                    },
                    Some((voice_ipc::VOLUME, percent)) => match percent.parse() {
                        Ok(percent) => from_shell.send(Event::Volume(percent)),
                        Err(_) => Ok(()),
                    },
                    _ => Ok(()),
                },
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
    let player = Player::new(&config.voice.output_device, read_volume());
    // Timers outlive a restart of the service, which any change to its
    // settings causes, but not of the device.
    let timers = Timers::load(voice_ipc::runtime_dir().join("kitchen-timers.json"));
    let mut skills = skills(&config, timers.clone());
    eprintln!("kitchen-voice: ready for {:?}", config.voice.wake_word);

    record(&config.voice, events.clone());
    watch_config(config, events);

    let say = |text: &str| match synthesizer.as_ref().map(|s| s.speak(text, 0)) {
        Some(Ok(sound)) => player.play(sound.loud()),
        Some(Err(e)) => eprintln!("kitchen-voice: can't speak: {e}"),
        None => {}
    };
    let mut last_alarm: Option<Instant> = None;
    // Things that happened while speaking.
    let mut waiting = VecDeque::new();

    loop {
        for name in timers.ring_due() {
            player.play(alarm());
            say(&format!("Your {} is done.", name.to_lowercase()));
            last_alarm = Some(Instant::now());
        }
        // Quiet while someone is talking to us.
        if timers.any_ringing()
            && !listener.is_recording()
            && last_alarm.is_none_or(|t| t.elapsed() >= ALARM_EVERY)
        {
            player.play(alarm());
            last_alarm = Some(Instant::now());
        }
        status.set_timers(timers.list());

        let event = match waiting.pop_front() {
            Some(event) => event,
            // Audio comes in all the time, but there may be no microphone.
            None => match inbox.recv_timeout(Duration::from_millis(200)) {
                Ok(event) => event,
                Err(RecvTimeoutError::Timeout) => continue,
                Err(RecvTimeoutError::Disconnected) => return Ok(()),
            },
        };
        let said = match event {
            Event::Audio(samples) => match listener.hear(&samples) {
                Heard::Nothing => {
                    if !listener.is_recording() {
                        status.set(Status::new(State::Idle, ""));
                    }
                    None
                }
                Heard::WakeWord => {
                    status.set(Status::new(State::Listening, ""));
                    player.play(chime());
                    None
                }
                Heard::Silence => {
                    skills.forget();
                    None
                }
                Heard::Speech => listener.transcribe(),
            },
            Event::MicrophoneLost(why) => {
                listener.stop();
                status.set(Status::new(State::Unavailable, why));
                None
            }
            Event::Listen => {
                listener.start();
                status.set(Status::new(State::Listening, ""));
                player.play(chime());
                None
            }
            Event::Cancel => {
                listener.stop();
                skills.forget();
                None
            }
            Event::StopTimer(id) => {
                timers.stop(id);
                None
            }
            Event::Volume(volume) => {
                let volume = volume.clamp(*VOLUMES.start(), *VOLUMES.end());
                if let Err(e) = std::fs::write(volume_file(), volume.to_string()) {
                    eprintln!("kitchen-voice: can't save the volume: {e}");
                }
                player.set_volume(volume);
                status.set_volume(volume);
                // So you can hear how loud that is.
                if !listener.is_recording() {
                    player.play(chime());
                }
                None
            }
            Event::Command(said) => {
                listener.stop();
                Some(said)
            }
            // Settings reach into every part of this, so start over: exit,
            // and systemd starts us again.
            Event::ConfigChanged => return Ok(()),
        };
        let Some(said) = said else { continue };

        status.set(Status::new(State::Thinking, said.as_str()));
        let reply = skills.respond(&said);
        status.set(Status::new(State::Replying, reply.text.as_str()));
        status.set_timers(timers.list());
        say(&reply.text);
        player.finish();
        // What came in meanwhile was mostly our own voice.
        waiting.extend(inbox.try_iter().filter(|e| !matches!(e, Event::Audio(_))));
        if reply.expects_answer {
            listener.start();
            status.set(Status::new(State::Listening, reply.text));
        }
    }
}

/// Send audio from the microphone, and keep trying to get it back when it's
/// not there.
fn record(options: &Voice, events: Sender<Event>) {
    let (device, volume) = (options.input_device.clone(), options.input_volume);
    std::thread::spawn(move || loop {
        let error = match Microphone::open(&device, volume) {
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

/// Set on the screen rather than with `snap set`, so kept apart from the
/// configuration.
fn volume_file() -> PathBuf {
    std::env::var_os("SNAP_DATA")
        .map(PathBuf::from)
        .unwrap_or_default()
        .join("volume")
}

fn read_volume() -> u8 {
    const DEFAULT: u8 = 80;
    std::fs::read_to_string(volume_file())
        .ok()
        .and_then(|s| s.trim().parse().ok())
        .filter(|v| VOLUMES.contains(v))
        .unwrap_or(DEFAULT)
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

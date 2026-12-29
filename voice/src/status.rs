//! Telling the shell what's going on, and hearing back from it. See
//! [`kitchen_config::voice_ipc`] for the protocol.

use kitchen_config::voice_ipc::{Message, Status, Timer};
use std::io::{BufRead, BufReader, Write};
use std::os::unix::net::{UnixListener, UnixStream};
use std::path::Path;
use std::sync::{Arc, Mutex};
use std::time::Duration;

#[derive(Clone)]
pub struct StatusServer(Arc<Mutex<Shared>>);

struct Shared {
    status: Status,
    timers: Vec<Timer>,
    volume: u8,
    clients: Vec<UnixStream>,
}

impl StatusServer {
    /// Listen on `path`. `on_line` is called, from another thread, with each
    /// line a client sends.
    pub fn start(
        path: &Path,
        status: Status,
        volume: u8,
        on_line: impl Fn(&str) + Send + Sync + 'static,
    ) -> std::io::Result<Self> {
        if let Some(dir) = path.parent() {
            std::fs::create_dir_all(dir)?;
        }
        // Left over from last time.
        let _ = std::fs::remove_file(path);
        let listener = UnixListener::bind(path)?;
        let shared = Arc::new(Mutex::new(Shared {
            status,
            timers: Vec::new(),
            volume,
            clients: Vec::new(),
        }));
        let server = StatusServer(shared.clone());
        let on_line = Arc::new(on_line);
        std::thread::spawn(move || {
            for mut client in listener.incoming().flatten() {
                // A stuck client must not hold up the assistant.
                let _ = client.set_write_timeout(Some(Duration::from_millis(200)));
                let Ok(reader) = client.try_clone() else {
                    continue;
                };
                {
                    let mut shared = shared.lock().unwrap_or_else(|e| e.into_inner());
                    let now = [
                        Message::Status(shared.status.clone()),
                        Message::Timers(shared.timers.clone()),
                        Message::Volume(shared.volume),
                    ];
                    if now.iter().any(|m| send(&mut client, m).is_err()) {
                        continue;
                    }
                    shared.clients.push(client);
                }
                let on_line = on_line.clone();
                std::thread::spawn(move || {
                    for line in BufReader::new(reader).lines().map_while(Result::ok) {
                        on_line(line.trim());
                    }
                });
            }
        });
        Ok(server)
    }

    pub fn set(&self, status: Status) {
        let mut shared = self.0.lock().unwrap_or_else(|e| e.into_inner());
        if shared.status != status {
            shared.status = status.clone();
            shared.tell_everyone(&Message::Status(status));
        }
    }

    pub fn set_volume(&self, volume: u8) {
        let mut shared = self.0.lock().unwrap_or_else(|e| e.into_inner());
        shared.volume = volume;
        shared.tell_everyone(&Message::Volume(volume));
    }

    pub fn set_timers(&self, timers: Vec<Timer>) {
        let mut shared = self.0.lock().unwrap_or_else(|e| e.into_inner());
        if shared.timers != timers {
            shared.timers = timers.clone();
            shared.tell_everyone(&Message::Timers(timers));
        }
    }
}

impl Shared {
    fn tell_everyone(&mut self, message: &Message) {
        self.clients.retain_mut(|c| send(c, message).is_ok());
    }
}

fn send(client: &mut UnixStream, message: &Message) -> std::io::Result<()> {
    let mut line = serde_json::to_string(message)?;
    line.push('\n');
    client.write_all(line.as_bytes())
}

#[cfg(test)]
mod tests {
    use super::*;
    use kitchen_config::voice_ipc::State;
    use std::sync::mpsc;

    #[test]
    fn talks_both_ways() {
        let path = std::env::temp_dir().join(format!("kitchen-voice-{}.sock", std::process::id()));
        let (tx, rx) = mpsc::channel();
        let tx = Mutex::new(tx);
        let server = StatusServer::start(&path, Status::new(State::Idle, ""), 80, move |line| {
            tx.lock().unwrap().send(line.to_string()).unwrap();
        })
        .unwrap();

        let mut client = UnixStream::connect(&path).unwrap();
        let mut lines = BufReader::new(client.try_clone().unwrap()).lines();
        let mut next =
            || -> Message { serde_json::from_str(&lines.next().unwrap().unwrap()).unwrap() };
        assert_eq!(next(), Message::Status(Status::new(State::Idle, "")));
        assert_eq!(next(), Message::Timers(vec![]));
        assert_eq!(next(), Message::Volume(80));
        let thinking = Status::new(State::Thinking, "add milk");
        server.set(thinking.clone());
        assert_eq!(next(), Message::Status(thinking));
        let timers = vec![Timer {
            id: 1,
            name: "Pasta timer".into(),
            ends_at: 5000,
            ringing: false,
        }];
        server.set_timers(timers.clone());
        assert_eq!(next(), Message::Timers(timers));

        server.set_volume(50);
        assert_eq!(next(), Message::Volume(50));

        client.write_all(b"listen\n").unwrap();
        assert_eq!(rx.recv_timeout(Duration::from_secs(5)).unwrap(), "listen");
        std::fs::remove_file(&path).unwrap();
    }
}

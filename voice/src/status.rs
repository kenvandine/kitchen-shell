//! Telling the shell what's going on, and hearing back from it. See
//! [`kitchen_config::voice_ipc`] for the protocol.

use kitchen_config::voice_ipc::Status;
use std::io::{BufRead, BufReader, Write};
use std::os::unix::net::{UnixListener, UnixStream};
use std::path::Path;
use std::sync::{Arc, Mutex};
use std::time::Duration;

#[derive(Clone)]
pub struct StatusServer(Arc<Mutex<Shared>>);

struct Shared {
    status: Status,
    clients: Vec<UnixStream>,
}

impl StatusServer {
    /// Listen on `path`. `on_line` is called, from another thread, with each
    /// line a client sends.
    pub fn start(
        path: &Path,
        status: Status,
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
                    if send(&mut client, &shared.status).is_err() {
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
            shared.clients.retain_mut(|c| send(c, &status).is_ok());
            shared.status = status;
        }
    }
}

fn send(client: &mut UnixStream, status: &Status) -> std::io::Result<()> {
    let mut line = serde_json::to_string(status)?;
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
        let server = StatusServer::start(&path, Status::new(State::Idle, ""), move |line| {
            tx.lock().unwrap().send(line.to_string()).unwrap();
        })
        .unwrap();

        let mut client = UnixStream::connect(&path).unwrap();
        let mut lines = BufReader::new(client.try_clone().unwrap()).lines();
        let mut next =
            || -> Status { serde_json::from_str(&lines.next().unwrap().unwrap()).unwrap() };
        assert_eq!(next(), Status::new(State::Idle, ""));
        server.set(Status::new(State::Thinking, "add milk"));
        assert_eq!(next(), Status::new(State::Thinking, "add milk"));

        client.write_all(b"listen\n").unwrap();
        assert_eq!(rx.recv_timeout(Duration::from_secs(5)).unwrap(), "listen");
        std::fs::remove_file(&path).unwrap();
    }
}

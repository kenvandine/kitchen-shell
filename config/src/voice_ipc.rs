//! What the `voice` service and the shell say to each other.
//!
//! The service listens on a Unix socket in the snap's runtime directory.
//! It sends each client one JSON [`Message`] per line, starting with the
//! current state of things; clients send the plain-text lines [`LISTEN`],
//! [`CANCEL`], [`STOP_TIMER`], [`VOLUME`] and [`DO`].

use serde::{Deserialize, Serialize};
use std::path::PathBuf;

/// Start listening for a command as if the wake word had been said.
pub const LISTEN: &str = "listen";
/// Stop listening.
pub const CANCEL: &str = "cancel";
/// Followed by a space and a timer's id: cancel it, or silence it if it's
/// ringing.
pub const STOP_TIMER: &str = "stop-timer";

/// Followed by a space and a percentage, of [`VOLUMES`].
pub const VOLUME: &str = "volume";

/// There's no silence: a timer that can't be heard is worse than none.
/// Replies can be turned off with `voice.spoken-replies`.
pub const VOLUMES: std::ops::RangeInclusive<u8> = 10..=100;

/// Followed by a space and a command: act on it as if it had been said.
pub const DO: &str = "do";

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Message {
    Status(Status),
    /// All timers, whenever any of them changes.
    Timers(Vec<Timer>),
    /// How loud the service is, in percent.
    Volume(u8),
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Timer {
    pub id: u32,
    /// "Pasta timer", or "10 minute timer" if it wasn't given a name.
    pub name: String,
    /// When it goes off, on the [`monotonic_ms`] clock.
    pub ends_at: u64,
    pub ringing: bool,
}

/// Milliseconds on a clock that every process shares and nobody sets. The
/// Pi's wall clock can jump by hours when it first reaches a time server.
pub fn monotonic_ms() -> u64 {
    let mut t = libc::timespec {
        tv_sec: 0,
        tv_nsec: 0,
    };
    // SAFETY: `t` is valid, and this clock always exists.
    unsafe { libc::clock_gettime(libc::CLOCK_MONOTONIC, &mut t) };
    t.tv_sec as u64 * 1000 + t.tv_nsec as u64 / 1_000_000
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum State {
    /// Waiting for the wake word.
    Idle,
    /// Waiting for, or hearing, a command.
    Listening,
    /// Acting on a command; `text` is what was heard.
    Thinking,
    /// `text` is the reply.
    Replying,
    /// Not working; `text` says why.
    Unavailable,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Status {
    pub state: State,
    #[serde(default)]
    pub text: String,
}

impl Status {
    pub fn new(state: State, text: impl Into<String>) -> Self {
        Status {
            state,
            text: text.into(),
        }
    }
}

/// `KITCHEN_VOICE_SOCKET` overrides the location for development.
pub fn socket_path() -> PathBuf {
    match std::env::var_os("KITCHEN_VOICE_SOCKET") {
        Some(p) => p.into(),
        None => runtime_dir().join("kitchen-voice.sock"),
    }
}

/// For files that needn't outlive a reboot.
pub fn runtime_dir() -> PathBuf {
    std::env::var_os("XDG_RUNTIME_DIR")
        .map(PathBuf::from)
        .unwrap_or_else(std::env::temp_dir)
}

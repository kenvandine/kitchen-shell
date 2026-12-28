//! What the `voice` service and the shell say to each other.
//!
//! The service listens on a Unix socket in the snap's runtime directory.
//! It sends each client one JSON [`Status`] per line, starting with the
//! current one; clients send the plain-text lines [`LISTEN`] and [`CANCEL`].

use serde::{Deserialize, Serialize};
use std::path::PathBuf;

/// Start listening for a command as if the wake word had been said.
pub const LISTEN: &str = "listen";
/// Stop listening.
pub const CANCEL: &str = "cancel";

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
    if let Some(p) = std::env::var_os("KITCHEN_VOICE_SOCKET") {
        return p.into();
    }
    std::env::var_os("XDG_RUNTIME_DIR")
        .map(PathBuf::from)
        .unwrap_or_else(std::env::temp_dir)
        .join("kitchen-voice.sock")
}

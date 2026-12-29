//! Offline voice control for kitchen-shell.
//!
//! ```text
//! microphone ─► wake word ─► speech-to-text ─► skills ─► spoken reply
//!  (audio)      (listener)     (listener)     (skills)    (speaker)
//! ```
//!
//! Everything runs on the device; the only thing that leaves it is what a
//! skill sends to its own server, such as an item for the shopping list.

pub mod audio;
pub mod listener;
pub mod models;
pub mod phonemes;
pub mod skills;
mod sounds_like;
pub mod speaker;
pub mod status;
pub mod wake_word;

/// The rate the speech models work at.
pub const SAMPLE_RATE: i32 = 16_000;

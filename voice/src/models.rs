//! Where the speech models live. `fetch-models.sh` downloads them, and
//! gives the directories these names.

use std::path::{Path, PathBuf};

pub struct Models(PathBuf);

impl Models {
    pub fn new(dir: impl Into<PathBuf>) -> Self {
        Models(dir.into())
    }

    /// `KITCHEN_VOICE_MODELS`, or the copy in the snap.
    pub fn locate() -> Self {
        Models(match std::env::var_os("KITCHEN_VOICE_MODELS") {
            Some(dir) => dir.into(),
            None => Path::new(&std::env::var_os("SNAP").unwrap_or_default())
                .join("usr/share/kitchen-voice"),
        })
    }

    /// The path of a model file, or an error naming it if it isn't there.
    pub fn file(&self, name: &str) -> Result<String, String> {
        let path = self.0.join(name);
        if !path.exists() {
            return Err(format!("speech model {} is missing", path.display()));
        }
        Ok(path.to_string_lossy().into_owned())
    }
}

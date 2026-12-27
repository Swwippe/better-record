//! The settings the app itself needs, before or without its page. The others
//! are kept by the page.

use std::path::{Path, PathBuf};
use std::sync::{Mutex, PoisonError};

use br_core::ErrorCode;
use serde::{Deserialize, Serialize};

use crate::error::AppError;

const FILE: &str = "settings.json";

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct Values {
    /// `None`: `Better Record` in the user's videos.
    pub recordings_folder: Option<PathBuf>,
    /// The page is drawn by the GPU: smoother on fast screens, for about
    /// 70 MB more.
    pub smooth_animations: bool,
    /// The keys that start and stop a recording; empty for none.
    pub record_shortcut: String,
    /// The keys that save a replay clip; empty for none.
    pub replay_shortcut: String,
    /// The keys that take a screenshot; empty for none.
    pub screenshot_shortcut: String,
}

impl Default for Values {
    fn default() -> Self {
        Self {
            recordings_folder: None,
            smooth_animations: false,
            record_shortcut: crate::shortcut::DEFAULT.into(),
            replay_shortcut: crate::shortcut::REPLAY_DEFAULT.into(),
            screenshot_shortcut: crate::shortcut::SCREENSHOT_DEFAULT.into(),
        }
    }
}

#[derive(Debug)]
pub struct Preferences {
    file: PathBuf,
    values: Mutex<Values>,
}

impl Preferences {
    /// Reads them from `dir`; a missing or damaged file gives the defaults.
    pub fn load(dir: &Path) -> Self {
        let file = dir.join(FILE);
        let values = match std::fs::read(&file) {
            Ok(bytes) => serde_json::from_slice(&bytes).unwrap_or_else(|e| {
                tracing::warn!("{} is damaged, the defaults are used: {e}", file.display());
                Values::default()
            }),
            Err(e) => {
                if e.kind() != std::io::ErrorKind::NotFound {
                    tracing::warn!("{}: {e}", file.display());
                }
                Values::default()
            }
        };
        Self {
            file,
            values: Mutex::new(values),
        }
    }

    pub fn get(&self) -> Values {
        self.values.lock().unwrap_or_else(PoisonError::into_inner).clone()
    }

    /// Changes them once they are on the disk.
    pub fn change(&self, f: impl FnOnce(&mut Values)) -> Result<(), AppError> {
        let failed = |e: std::io::Error| AppError::new(ErrorCode::Io, format!("{}: {e}", self.file.display()));
        let mut values = self.values.lock().unwrap_or_else(PoisonError::into_inner);
        let mut next = values.clone();
        f(&mut next);
        let json = serde_json::to_vec_pretty(&next).map_err(|e| AppError::internal(e.to_string()))?;
        if let Some(dir) = self.file.parent() {
            std::fs::create_dir_all(dir).map_err(failed)?;
        }
        // Whole or not at all.
        let part = self.file.with_extension("part");
        std::fs::write(&part, json).map_err(failed)?;
        std::fs::rename(&part, &self.file).map_err(failed)?;
        *values = next;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn they_are_kept_and_a_damaged_file_gives_the_defaults() {
        let dir = tempfile::tempdir().unwrap();
        let folder = dir.path().join("not there yet");
        let preferences = Preferences::load(&folder);
        assert_eq!(preferences.get(), Values::default());
        preferences.change(|v| v.smooth_animations = true).unwrap();
        preferences
            .change(|v| v.recordings_folder = Some("D:\\Clips".into()))
            .unwrap();
        let kept = Preferences::load(&folder).get();
        assert!(kept.smooth_animations);
        assert_eq!(kept.recordings_folder.as_deref(), Some(Path::new("D:\\Clips")));

        std::fs::write(folder.join(FILE), "{").unwrap();
        assert_eq!(Preferences::load(&folder).get(), Values::default());
    }
}

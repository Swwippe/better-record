//! The clips and screenshots on disk, for the Clips page.

use std::path::{Path, PathBuf};
use std::time::UNIX_EPOCH;

use br_core::ErrorCode;
use serde::Serialize;
use tauri::{AppHandle, Manager};

use crate::error::AppError;

/// One clip or screenshot.
#[derive(Debug, Serialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct MediaItem {
    pub path: String,
    /// The file name without its ending.
    pub name: String,
    pub screenshot: bool,
    /// When it was last written, in milliseconds since 1970.
    pub modified_ms: f64,
}

fn failed(what: &str, e: impl std::fmt::Display) -> AppError {
    AppError::new(ErrorCode::Io, format!("{what}: {e}"))
}

/// The folders of clips, screenshots and GIFs, and what each holds.
fn folders(app: &AppHandle) -> Result<[(PathBuf, &'static str); 3], AppError> {
    let clips = crate::recording::new_bundle_path(app)?.with_file_name("Clips");
    let pictures = app.path().picture_dir().map_err(|e| failed("no pictures folder", e))?;
    Ok([
        (clips, "mp4"),
        (pictures.join("Better Record").join("Screenshots"), "png"),
        (pictures.join("Better Record").join("GIFs"), "gif"),
    ])
}

/// Everything in both folders, newest first. The page may show what is in them.
pub(crate) fn list(app: &AppHandle) -> Result<Vec<MediaItem>, AppError> {
    let mut items = Vec::new();
    for (folder, ending) in folders(app)? {
        if let Err(e) = app.asset_protocol_scope().allow_directory(&folder, false) {
            tracing::warn!("cannot show {}: {e}", folder.display());
        }
        // A folder that is not there yet holds nothing.
        let Ok(entries) = std::fs::read_dir(&folder) else {
            continue;
        };
        for entry in entries.flatten() {
            let path = entry.path();
            if !path.extension().is_some_and(|x| x.eq_ignore_ascii_case(ending)) {
                continue;
            }
            let modified = entry.metadata().and_then(|m| m.modified()).ok();
            let since = modified.and_then(|t| t.duration_since(UNIX_EPOCH).ok());
            items.push(MediaItem {
                name: path
                    .file_stem()
                    .map(|s| s.to_string_lossy().into_owned())
                    .unwrap_or_default(),
                path: path.display().to_string(),
                screenshot: ending != "mp4",
                modified_ms: since.map_or(0.0, |d| d.as_secs_f64() * 1000.0),
            });
        }
    }
    items.sort_by(|a, b| b.modified_ms.total_cmp(&a.modified_ms));
    Ok(items)
}

/// Saves a GIF made from the clip called `name`; never over another.
pub(crate) fn save_gif(app: &AppHandle, name: &str, bytes: &[u8]) -> Result<(), AppError> {
    let [_, _, (folder, _)] = folders(app)?;
    // Only the last part, whatever was asked for.
    let name = Path::new(name)
        .file_name()
        .map_or_else(|| "clip".into(), |n| n.to_string_lossy().into_owned());
    std::fs::create_dir_all(&folder).map_err(|e| failed("cannot make the folder", e))?;
    let mut to = folder.join(format!("{name}.gif"));
    let mut again = 2;
    while to.exists() {
        to = folder.join(format!("{name} ({again}).gif"));
        again += 1;
    }
    std::fs::write(to, bytes).map_err(|e| failed("cannot save the GIF", e))
}

/// `path` if it is a file of ours: nothing else is renamed or deleted from here.
fn ours(app: &AppHandle, path: &Path) -> Result<PathBuf, AppError> {
    let inside = folders(app)?.iter().any(|(folder, ending)| {
        path.parent() == Some(folder.as_path()) && path.extension().is_some_and(|x| x.eq_ignore_ascii_case(ending))
    });
    if inside && path.is_file() {
        Ok(path.to_owned())
    } else {
        Err(AppError::new(ErrorCode::InvalidData, "not a clip, screenshot or GIF"))
    }
}

pub(crate) fn rename(app: &AppHandle, path: &Path, name: &str) -> Result<(), AppError> {
    let from = ours(app, path)?;
    let name = name.trim();
    let bad = |c: char| c.is_control() || r#"<>:"/\|?*"#.contains(c);
    if name.is_empty() || name.ends_with('.') || name.chars().any(bad) {
        return Err(AppError::new(ErrorCode::InvalidData, "that name cannot be used"));
    }
    let ending = from
        .extension()
        .map(|x| x.to_string_lossy().into_owned())
        .unwrap_or_default();
    let to = from.with_file_name(format!("{name}.{ending}"));
    if to.exists() {
        return Err(AppError::new(ErrorCode::InvalidData, "that name is already taken"));
    }
    std::fs::rename(&from, &to).map_err(|e| failed("cannot rename", e))
}

/// To the Recycle Bin.
pub(crate) fn delete(app: &AppHandle, path: &Path) -> Result<(), AppError> {
    crate::library::recycle(&ours(app, path)?)
}

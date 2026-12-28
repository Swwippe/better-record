//! The recordings folder, as the library shows it.

use std::path::{Path, PathBuf};

use br_core::ErrorCode;
use br_project::Bundle;
use br_project::schema::RecordingStatus;
use tauri::{AppHandle, Manager};

use crate::dto::{Appearance, ProjectStatus, ProjectSummary, ms};
use crate::error::AppError;

/// `Videos\Better Record`, where new recordings go.
pub fn recordings_dir(app: &AppHandle) -> Result<PathBuf, AppError> {
    match app.state::<crate::preferences::Preferences>().get().recordings_folder {
        Some(chosen) => Ok(chosen),
        None => {
            // A Linux system without "user directories" does not say.
            let videos = app
                .path()
                .video_dir()
                .or_else(|_| app.path().home_dir().map(|home| home.join("Videos")))?;
            Ok(videos.join("Better Record"))
        }
    }
}

/// Every readable bundle directly inside `dir`, newest first. A missing
/// folder is an empty library; unreadable bundles are skipped (and logged).
pub fn list(dir: &Path) -> Result<Vec<ProjectSummary>, AppError> {
    let entries = match std::fs::read_dir(dir) {
        Ok(e) => e,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(Vec::new()),
        Err(e) => return Err(AppError::new(ErrorCode::Io, format!("{}: {e}", dir.display()))),
    };
    let mut projects: Vec<(time::OffsetDateTime, ProjectSummary)> = entries
        .filter_map(Result::ok)
        .map(|e| e.path())
        .filter(|p| p.is_dir() && p.extension().is_some_and(|x| x.eq_ignore_ascii_case("brec")))
        .filter_map(|p| match summary(&p) {
            Ok(s) => Some(s),
            Err(e) => {
                tracing::warn!("skipping {}: {e}", p.display());
                None
            }
        })
        .collect();
    projects.sort_by_key(|p| std::cmp::Reverse(p.0));
    Ok(projects.into_iter().map(|(_, s)| s).collect())
}

/// What the library shows of one bundle (reads `project.json` only).
pub fn summary(path: &Path) -> Result<(time::OffsetDateTime, ProjectSummary), AppError> {
    let (_, project) = Bundle::open(path)?;
    let segment = project.segments.first();
    let status = match project.status {
        RecordingStatus::Complete => ProjectStatus::Complete,
        RecordingStatus::Recovered => ProjectStatus::Recovered,
        RecordingStatus::Recording if br_engine::lock::is_held(path) => ProjectStatus::Recording,
        RecordingStatus::Recording => ProjectStatus::Interrupted,
    };
    let created = project
        .created_at
        .format(&time::format_description::well_known::Rfc3339)
        .map_err(|e| AppError::internal(e.to_string()))?;
    Ok((
        project.created_at,
        ProjectSummary {
            path: path.display().to_string(),
            id: project.id.to_string(),
            title: title_of(path),
            created_at: created,
            duration_ms: segment
                .and_then(|s| Some((s.id, s.duration?)))
                .map_or(0, |(id, duration)| {
                    ms(crate::editing::timeline(&project.edit, id, duration).duration())
                }),
            width: segment.map_or(0, |s| s.screen.width),
            height: segment.map_or(0, |s| s.screen.height),
            status,
            appearance: Appearance::of(&project.edit),
        },
    ))
}

/// The bundle's folder name without `.brec`.
pub fn title_of(path: &Path) -> String {
    path.file_stem()
        .map_or_else(|| path.display().to_string(), |s| s.to_string_lossy().into_owned())
}

/// Shows `path` selected in the file manager.
pub fn reveal(path: &Path) -> Result<(), AppError> {
    if !path.exists() {
        return Err(AppError::new(
            ErrorCode::SourceNotFound,
            format!("{} does not exist", path.display()),
        ));
    }
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        // Explorer parses its own command line: the path is quoted after `/select,`.
        std::process::Command::new("explorer")
            .raw_arg(format!("/select,\"{}\"", path.display()))
            .spawn()
            .map_err(|e| AppError::new(ErrorCode::Os, format!("cannot open File Explorer: {e}")))?;
    }
    #[cfg(target_os = "macos")]
    run(std::process::Command::new("open").arg("-R").arg(path))?;
    #[cfg(target_os = "linux")]
    {
        // Not every file manager can select something.
        let uri = tauri::Url::from_file_path(path).map_err(|()| AppError::internal("not a whole path"))?;
        let selected = run(std::process::Command::new("dbus-send").args([
            "--session",
            "--print-reply",
            "--reply-timeout=3000",
            "--dest=org.freedesktop.FileManager1",
            "/org/freedesktop/FileManager1",
            "org.freedesktop.FileManager1.ShowItems",
            &format!("array:string:{}", uri.as_str().replace(',', "%2C")),
            "string:",
        ]));
        if selected.is_err() {
            run(std::process::Command::new("xdg-open").arg(path.parent().unwrap_or(path)))?;
        }
    }
    Ok(())
}

/// Runs a program of the system that ends at once.
#[cfg(not(windows))]
fn run(command: &mut std::process::Command) -> Result<(), AppError> {
    let failed = |detail: String| AppError::new(ErrorCode::Os, format!("cannot open the file manager: {detail}"));
    let output = command.output().map_err(|e| failed(e.to_string()))?;
    if output.status.success() {
        Ok(())
    } else {
        Err(failed(String::from_utf8_lossy(&output.stderr).trim().to_owned()))
    }
}

/// Renames the bundle at `path` to `title` in the same folder; returns its
/// new path. Refused while the bundle is open or being recorded.
pub fn rename(path: &Path, title: &str) -> Result<PathBuf, AppError> {
    let title = title.trim();
    check_title(title)?;
    let path = unused_bundle(path)?;
    let target = path.with_file_name(format!("{title}.brec"));
    if target == path {
        return Ok(target);
    }
    // Changing only the case names the same folder on Windows.
    let same = title_of(&path).to_lowercase() == title.to_lowercase();
    if !same && target.exists() {
        return Err(AppError::new(
            ErrorCode::InvalidData,
            format!("a recording named \"{title}\" already exists"),
        ));
    }
    std::fs::rename(&path, &target)
        .map_err(|e| AppError::new(ErrorCode::Io, format!("cannot rename the recording: {e}")))?;
    Ok(target)
}

/// Moves the bundle at `path` to the Recycle Bin. Refused while it is open or
/// being recorded.
pub fn delete(path: &Path) -> Result<(), AppError> {
    recycle(&unused_bundle(path)?)
}

/// The absolute path of a readable bundle that nobody holds.
fn unused_bundle(path: &Path) -> Result<PathBuf, AppError> {
    let path =
        std::path::absolute(path).map_err(|e| AppError::new(ErrorCode::Io, format!("{}: {e}", path.display())))?;
    if !path.extension().is_some_and(|x| x.eq_ignore_ascii_case("brec")) {
        return Err(AppError::new(ErrorCode::InvalidData, "not a recording"));
    }
    Bundle::open(&path)?;
    if br_engine::lock::is_held(&path) {
        return Err(AppError::new(ErrorCode::PermissionDenied, "the recording is in use"));
    }
    Ok(path)
}

/// Whether `title` can be a folder name on every system.
fn check_title(title: &str) -> Result<(), AppError> {
    const RESERVED: [&str; 4] = ["CON", "PRN", "AUX", "NUL"];
    let invalid = |message: &str| Err(AppError::new(ErrorCode::InvalidData, message));
    if title.is_empty() {
        return invalid("the name is empty");
    }
    if title.chars().count() > 120 {
        return invalid("the name is too long");
    }
    if title.chars().any(|c| c.is_control() || r#"<>:"/\|?*"#.contains(c)) {
        return invalid(r#"a name cannot contain < > : " / \ | ? *"#);
    }
    // Windows reserves device names whatever follows the first dot.
    let stem = title.split('.').next().unwrap_or(title).trim_end().to_uppercase();
    let numbered = (stem.starts_with("COM") || stem.starts_with("LPT"))
        && stem.len() == 4
        && stem.ends_with(|c: char| c.is_ascii_digit());
    if title.starts_with('.') || numbered || RESERVED.contains(&stem.as_str()) {
        return invalid("Windows does not allow this name");
    }
    Ok(())
}

#[cfg(target_os = "linux")]
pub(crate) fn recycle(path: &Path) -> Result<(), AppError> {
    use gtk::gio::prelude::FileExt;
    gtk::gio::File::for_path(path)
        .trash(gtk::gio::Cancellable::NONE)
        .map_err(|e| {
            AppError::new(
                ErrorCode::Os,
                format!("the recording could not be moved to the trash: {e}"),
            )
        })
}

#[cfg(target_os = "macos")]
pub(crate) fn recycle(path: &Path) -> Result<(), AppError> {
    use objc2_foundation::{NSFileManager, NSURL};
    let url = NSURL::from_directory_path(path).ok_or_else(|| AppError::internal("not a whole path"))?;
    NSFileManager::defaultManager()
        .trashItemAtURL_resultingItemURL_error(&url, None)
        .map_err(|e| {
            AppError::new(
                ErrorCode::Os,
                format!(
                    "the recording could not be moved to the trash: {}",
                    e.localizedDescription()
                ),
            )
        })
}

#[cfg(windows)]
pub(crate) fn recycle(path: &Path) -> Result<(), AppError> {
    use std::os::windows::ffi::OsStrExt;
    use windows::Win32::UI::Shell::{
        FO_DELETE, FOF_ALLOWUNDO, FOF_NOCONFIRMATION, FOF_NOERRORUI, FOF_SILENT, FOF_WANTNUKEWARNING, SHFILEOPSTRUCTW,
        SHFileOperationW,
    };
    use windows::core::PCWSTR;

    // A list of paths, ended by an empty one.
    let from: Vec<u16> = path.as_os_str().encode_wide().chain([0, 0]).collect();
    let flags = FOF_ALLOWUNDO | FOF_NOCONFIRMATION | FOF_NOERRORUI | FOF_SILENT | FOF_WANTNUKEWARNING;
    let mut operation = SHFILEOPSTRUCTW {
        wFunc: FO_DELETE,
        pFrom: PCWSTR(from.as_ptr()),
        // The flags are 16 bits wide in this structure.
        fFlags: u16::try_from(flags.0).map_err(|e| AppError::internal(e.to_string()))?,
        ..Default::default()
    };
    // SAFETY: `from` is double-null-terminated and outlives the call.
    let code = unsafe { SHFileOperationW(&mut operation) };
    if code != 0 || operation.fAnyOperationsAborted.as_bool() || path.exists() {
        return Err(AppError::new(
            ErrorCode::Os,
            format!("the recording could not be moved to the Recycle Bin (code {code:#x})"),
        ));
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn titles_are_valid_folder_names() {
        for ok in ["Demo", "Été 2026 (v2)", "a.b", "Console", "COM10", "  "] {
            assert_eq!(check_title(ok.trim()).is_ok(), ok != "  ", "{ok}");
        }
        for bad in ["a/b", r"a\b", "a:b", "what?", "nul", "Com1.txt", ".hidden", "a\nb"] {
            check_title(bad).unwrap_err();
        }
        check_title(&"x".repeat(121)).unwrap_err();
    }
}

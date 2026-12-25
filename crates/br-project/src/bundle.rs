//! The `.brec` project bundle: a directory holding `project.json` and one
//! sub-directory per segment.
//!
//! ```text
//! My recording.brec/
//!   project.json
//!   seg_000/screen.mp4  input.bin  geometry.json  cursors/index.json ...
//! ```

use std::fs::{self, File, OpenOptions};
use std::io::{self, Write};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{Duration, SystemTime};

use serde_json::Value;

use crate::error::{ProjectError, at};
use crate::ids::SegmentId;
use crate::path::BundlePath;
use crate::schema::{Project, SCHEMA_VERSION};

pub const EXTENSION: &str = "brec";
pub const MANIFEST: &str = "project.json";

/// Delays between attempts to replace `project.json`. On Windows, antivirus
/// scanners and the search indexer briefly open new files without sharing
/// delete access, which makes the rename fail. About 315 ms in total.
const REPLACE_RETRY_DELAYS: [Duration; 6] = [
    Duration::from_millis(5),
    Duration::from_millis(10),
    Duration::from_millis(20),
    Duration::from_millis(40),
    Duration::from_millis(80),
    Duration::from_millis(160),
];

/// Temporary files older than this are leftovers of a crash.
const STALE_TEMP_AGE: Duration = Duration::from_secs(60);

#[derive(Debug, Clone)]
pub struct Bundle {
    root: PathBuf,
}

impl Bundle {
    /// Creates the bundle directory and writes `project`. The parent directory
    /// must exist; the bundle itself must not.
    pub fn create(path: impl AsRef<Path>, project: &Project) -> Result<Self, ProjectError> {
        let root = absolute(path.as_ref())?;
        check_extension(&root)?;
        fs::create_dir(&root).map_err(|e| match e.kind() {
            io::ErrorKind::AlreadyExists => ProjectError::AlreadyExists(root.clone()),
            _ => ProjectError::Io {
                path: root.clone(),
                source: e,
            },
        })?;
        let bundle = Self { root };
        if let Err(e) = bundle.write_project(project) {
            // Only the directory we just created and the file we tried to write.
            let _ = fs::remove_dir_all(&bundle.root);
            return Err(e);
        }
        Ok(bundle)
    }

    /// Opens an existing bundle and reads its project.
    pub fn open(path: impl AsRef<Path>) -> Result<(Self, Project), ProjectError> {
        let root = absolute(path.as_ref())?;
        check_extension(&root)?;
        if !root.is_dir() {
            return Err(ProjectError::NotABundle {
                path: root,
                reason: "not a directory",
            });
        }
        let bundle = Self { root };
        bundle.remove_stale_temp_files();
        let project = bundle.read_project()?;
        Ok((bundle, project))
    }

    pub fn root(&self) -> &Path {
        &self.root
    }

    pub fn resolve(&self, path: &BundlePath) -> PathBuf {
        path.resolve(&self.root)
    }

    /// Creates `seg_NNN/` (and `seg_NNN/cursors/`) for a new segment.
    pub fn create_segment_dir(&self, id: SegmentId) -> Result<PathBuf, ProjectError> {
        let dir = self.root.join(id.to_string());
        fs::create_dir(&dir).map_err(at(&dir))?;
        let cursors = dir.join("cursors");
        fs::create_dir(&cursors).map_err(at(&cursors))?;
        Ok(dir)
    }

    pub fn read_project(&self) -> Result<Project, ProjectError> {
        let path = self.root.join(MANIFEST);
        let bytes = fs::read(&path).map_err(|e| match e.kind() {
            io::ErrorKind::NotFound => ProjectError::NotABundle {
                path: self.root.clone(),
                reason: "no project.json",
            },
            _ => ProjectError::Io {
                path: path.clone(),
                source: e,
            },
        })?;
        parse_project(&bytes)
    }

    /// Validates `project` and replaces `project.json` atomically: readers see
    /// either the old or the new file, never a partial one, even after a crash.
    pub fn write_project(&self, project: &Project) -> Result<(), ProjectError> {
        project.validate().map_err(ProjectError::Invalid)?;
        let mut json = serde_json::to_vec_pretty(project)?;
        json.push(b'\n');
        write_atomically(&self.root.join(MANIFEST), &json)
    }

    fn remove_stale_temp_files(&self) {
        let Ok(entries) = fs::read_dir(&self.root) else { return };
        let now = SystemTime::now();
        for entry in entries.flatten() {
            let name = entry.file_name();
            let Some(name) = name.to_str() else { continue };
            if !(name.starts_with(MANIFEST) && name.ends_with(".tmp")) {
                continue;
            }
            let old = entry
                .metadata()
                .and_then(|m| m.modified())
                .is_ok_and(|t| now.duration_since(t).is_ok_and(|age| age > STALE_TEMP_AGE));
            if old {
                // Best effort: a file still held open by someone is left alone.
                let _ = fs::remove_file(entry.path());
            }
        }
    }
}

/// Parses `project.json`, refusing files from a newer app version, migrating
/// older schemas, then validating.
pub fn parse_project(bytes: &[u8]) -> Result<Project, ProjectError> {
    let value: Value = serde_json::from_slice(bytes)?;
    let version = value
        .get("schema_version")
        .and_then(Value::as_u64)
        .ok_or(ProjectError::MissingSchemaVersion)?;
    if version > u64::from(SCHEMA_VERSION) {
        return Err(ProjectError::TooNew {
            found: version,
            supported: SCHEMA_VERSION,
        });
    }
    let value = migrate(value, version)?;
    let project: Project = serde_json::from_value(value)?;
    project.validate().map_err(ProjectError::Invalid)?;
    Ok(project)
}

/// Upgrades an older document to [`SCHEMA_VERSION`], one version at a time.
fn migrate(value: Value, version: u64) -> Result<Value, ProjectError> {
    match version {
        1 => Ok(value),
        other => Err(ProjectError::UnsupportedVersion(other)),
    }
}

fn check_extension(root: &Path) -> Result<(), ProjectError> {
    let ok = root
        .extension()
        .and_then(|e| e.to_str())
        .is_some_and(|e| e.eq_ignore_ascii_case(EXTENSION));
    if ok {
        Ok(())
    } else {
        Err(ProjectError::NotABundle {
            path: root.to_path_buf(),
            reason: "extension must be .brec",
        })
    }
}

/// Absolute without resolving symlinks or adding a `\\?\` prefix, so paths
/// shown to the user look like the ones they chose.
fn absolute(path: &Path) -> Result<PathBuf, ProjectError> {
    std::path::absolute(path).map_err(at(path))
}

/// Writes `bytes` to a unique temporary file next to `target`, flushes it to
/// disk, then renames it over `target` (retrying briefly on Windows sharing
/// violations). Readers see the old or the new content, never a mix.
pub fn write_atomically(target: &Path, bytes: &[u8]) -> Result<(), ProjectError> {
    static COUNTER: AtomicU64 = AtomicU64::new(0);
    let dir = target.parent().ok_or_else(|| ProjectError::Io {
        path: target.to_path_buf(),
        source: io::Error::new(io::ErrorKind::InvalidInput, "no parent directory"),
    })?;
    let name = target.file_name().and_then(|n| n.to_str()).unwrap_or(MANIFEST);
    let tmp = dir.join(format!(
        "{name}.{}.{}.tmp",
        std::process::id(),
        COUNTER.fetch_add(1, Ordering::Relaxed)
    ));

    let written = (|| {
        let mut file = OpenOptions::new().write(true).create_new(true).open(&tmp)?;
        file.write_all(bytes)?;
        file.sync_all()
    })();
    if let Err(e) = written {
        let _ = fs::remove_file(&tmp);
        return Err(ProjectError::Io { path: tmp, source: e });
    }

    if let Err(e) = with_transient_retry(|| fs::rename(&tmp, target)) {
        let _ = fs::remove_file(&tmp);
        return Err(ProjectError::Io {
            path: target.to_path_buf(),
            source: e,
        });
    }
    sync_dir(dir);
    Ok(())
}

fn with_transient_retry(mut op: impl FnMut() -> io::Result<()>) -> io::Result<()> {
    for delay in REPLACE_RETRY_DELAYS {
        match op() {
            Err(e) if is_transient(&e) => std::thread::sleep(delay),
            other => return other,
        }
    }
    op()
}

/// Sharing and lock violations that a scanner or indexer holding the file
/// open would cause. Never retried elsewhere: there, these errors are final.
fn is_transient(e: &io::Error) -> bool {
    const ERROR_ACCESS_DENIED: i32 = 5;
    const ERROR_SHARING_VIOLATION: i32 = 32;
    const ERROR_LOCK_VIOLATION: i32 = 33;
    cfg!(windows)
        && matches!(
            e.raw_os_error(),
            Some(ERROR_ACCESS_DENIED | ERROR_SHARING_VIOLATION | ERROR_LOCK_VIOLATION)
        )
}

/// Persists the rename itself. Directories cannot be opened this way on
/// Windows, where NTFS journals the rename instead.
fn sync_dir(dir: &Path) {
    if cfg!(unix)
        && let Ok(d) = File::open(dir)
    {
        let _ = d.sync_all();
    }
}

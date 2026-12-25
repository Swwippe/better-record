//! Exclusive access to a bundle.
//!
//! `.lock` in the bundle is locked with the OS file lock (`LockFileEx` on
//! Windows, `flock` elsewhere). The OS releases it when the process ends, even
//! on `kill -9`, so a crashed owner can never block the bundle. The file is
//! removed on a clean release: finding it at acquisition time means the
//! previous owner died (an orphan), which is reported. Owner details live in
//! `.lock-owner`, a separate file, because a locked region cannot be read by
//! other processes on Windows.

use std::fs::{self, File, OpenOptions, TryLockError};
use std::io::Write;
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

use crate::EngineError;

const LOCK_FILE: &str = ".lock";
const OWNER_FILE: &str = ".lock-owner";

/// Who holds (or held) a bundle.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct LockOwner {
    pub pid: u32,
    /// RFC 3339.
    pub since: String,
}

/// How the lock was obtained.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum LockOutcome {
    Fresh,
    /// A previous owner died without releasing it; its details if known.
    Orphaned(Option<LockOwner>),
}

#[derive(Debug)]
pub struct BundleLock {
    file: Option<File>,
    lock_path: PathBuf,
    owner_path: PathBuf,
}

impl BundleLock {
    /// Locks `bundle_root`, or fails with [`EngineError::Locked`] if another
    /// live process holds it.
    pub fn acquire(bundle_root: &Path) -> Result<(Self, LockOutcome), EngineError> {
        let lock_path = bundle_root.join(LOCK_FILE);
        let owner_path = bundle_root.join(OWNER_FILE);
        let existed = lock_path.exists();
        let file = OpenOptions::new()
            .read(true)
            .write(true)
            .create(true)
            .truncate(false)
            .open(&lock_path)
            .map_err(|e| EngineError::io(&lock_path, e))?;
        match file.try_lock() {
            Ok(()) => {}
            Err(TryLockError::WouldBlock) => return Err(EngineError::Locked(read_owner(&owner_path))),
            Err(TryLockError::Error(e)) => return Err(EngineError::io(&lock_path, e)),
        }
        let outcome = if existed {
            LockOutcome::Orphaned(read_owner(&owner_path))
        } else {
            LockOutcome::Fresh
        };

        let owner = LockOwner {
            pid: std::process::id(),
            since: now_rfc3339(),
        };
        let json = serde_json::to_vec(&owner).map_err(|e| EngineError::Internal(e.to_string()))?;
        let mut f = File::create(&owner_path).map_err(|e| EngineError::io(&owner_path, e))?;
        f.write_all(&json)
            .and_then(|()| f.sync_all())
            .map_err(|e| EngineError::io(&owner_path, e))?;
        Ok((
            Self {
                file: Some(file),
                lock_path,
                owner_path,
            },
            outcome,
        ))
    }

    /// Releases the lock and removes its files.
    pub fn release(mut self) {
        self.release_inner();
    }

    fn release_inner(&mut self) {
        if let Some(file) = self.file.take() {
            // Remove first: a crash between the two steps leaves an orphan,
            // never a lock file that looks clean.
            let _ = fs::remove_file(&self.owner_path);
            let _ = fs::remove_file(&self.lock_path);
            let _ = file.unlock();
        }
    }
}

impl Drop for BundleLock {
    fn drop(&mut self) {
        self.release_inner();
    }
}

/// Whether a live process holds `bundle_root`'s lock (a recording in
/// progress, or the bundle open in an editor). Read-only: unlike
/// [`BundleLock::acquire`] it neither creates nor removes any file, and a
/// lock left by a dead process does not count.
pub fn is_held(bundle_root: &Path) -> bool {
    let Ok(file) = File::open(bundle_root.join(LOCK_FILE)) else {
        return false;
    };
    match file.try_lock() {
        Ok(()) => {
            let _ = file.unlock();
            false
        }
        Err(TryLockError::WouldBlock) => true,
        Err(TryLockError::Error(e)) => {
            tracing::warn!("cannot check the lock of {}: {e}", bundle_root.display());
            false
        }
    }
}

fn read_owner(path: &Path) -> Option<LockOwner> {
    serde_json::from_slice(&fs::read(path).ok()?).ok()
}

fn now_rfc3339() -> String {
    time::OffsetDateTime::now_utc()
        .format(&time::format_description::well_known::Rfc3339)
        .unwrap_or_default()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn second_holder_is_refused_until_release() {
        let tmp = tempfile::tempdir().unwrap();
        let (lock, outcome) = BundleLock::acquire(tmp.path()).unwrap();
        assert_eq!(outcome, LockOutcome::Fresh);
        // Another handle (as another process would have) cannot take it.
        match BundleLock::acquire(tmp.path()) {
            Err(EngineError::Locked(Some(owner))) => assert_eq!(owner.pid, std::process::id()),
            other => panic!("expected Locked, got {other:?}"),
        }
        lock.release();
        assert!(!tmp.path().join(LOCK_FILE).exists());
        let (_again, outcome) = BundleLock::acquire(tmp.path()).unwrap();
        assert_eq!(outcome, LockOutcome::Fresh);
    }

    #[test]
    fn checking_a_lock_changes_nothing() {
        let tmp = tempfile::tempdir().unwrap();
        assert!(!is_held(tmp.path()));
        let (lock, _) = BundleLock::acquire(tmp.path()).unwrap();
        assert!(is_held(tmp.path()));
        // The holder keeps it after the check.
        assert!(matches!(BundleLock::acquire(tmp.path()), Err(EngineError::Locked(_))));
        lock.release();
        assert!(!is_held(tmp.path()));
        // A dead owner's leftover file is not a live lock, and stays as it was.
        fs::write(tmp.path().join(LOCK_FILE), b"").unwrap();
        assert!(!is_held(tmp.path()));
        assert!(tmp.path().join(LOCK_FILE).exists());
    }

    #[test]
    fn leftover_lock_files_are_an_orphan_not_a_blocker() {
        let tmp = tempfile::tempdir().unwrap();
        // What a killed owner leaves behind: both files, no OS lock.
        fs::write(tmp.path().join(LOCK_FILE), b"").unwrap();
        fs::write(
            tmp.path().join(OWNER_FILE),
            br#"{"pid":4242,"since":"2026-12-21T10:00:00Z"}"#,
        )
        .unwrap();
        let (_lock, outcome) = BundleLock::acquire(tmp.path()).unwrap();
        match outcome {
            LockOutcome::Orphaned(Some(owner)) => assert_eq!(owner.pid, 4242),
            other => panic!("expected an orphan, got {other:?}"),
        }
    }
}

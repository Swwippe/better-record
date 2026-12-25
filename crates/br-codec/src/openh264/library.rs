//! Cisco's own build of OpenH264, which its H.264 patent licence covers under
//! the conditions of `LICENSE-CISCO.txt`: it is downloaded from Cisco to the
//! user's computer, never shipped with the app; the user can turn it off; and
//! the app shows [`NOTICE`] there.

use std::fmt::Write as _;
use std::fs::File;
use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, PoisonError};
use std::time::Duration;

use openh264::OpenH264API;
use sha2::{Digest, Sha256};
use ureq::tls::TlsConfig;

use crate::CodecError;

pub const NOTICE: &str = "OpenH264 Video Codec provided by Cisco Systems, Inc.";

const FROM: &str = "https://ciscobinary.openh264.org/";
#[cfg(target_arch = "x86_64")]
const FILE: (&str, &str) = (
    "libopenh264-2.7.0-linux64.8.so",
    "1522f873a482923c5ec018a4415e1866898197528828c50f90fd300c94620df3",
);
#[cfg(target_arch = "aarch64")]
const FILE: (&str, &str) = (
    "libopenh264-2.7.0-linux-arm64.8.so",
    "9ac664b0154fd0868491c2a904397b8a05779874c0603b8b1f16ad15de1ffd82",
);
/// There while the user does not want it.
const OFF: &str = "off";
/// Far more than the real one takes.
const MAX_BYTES: u64 = 32 << 20;
const TIMEOUT: Duration = Duration::from_secs(20);
const WHOLE_TIMEOUT: Duration = Duration::from_mins(5);

/// One download at a time.
static DOWNLOAD: Mutex<()> = Mutex::new(());

/// The codec to encode or decode with; downloaded the first time.
pub(super) fn api() -> Result<OpenH264API, CodecError> {
    let dir = dir()?;
    prepare_in(&dir, download)?;
    // Checks the file again: it is about to run in this process.
    OpenH264API::from_blob_path(dir.join(FILE.0)).map_err(|e| CodecError::NoEncoder(format!("OpenH264: {e}")))
}

/// Downloads the codec if it is wanted and not there yet.
pub fn prepare() -> Result<(), CodecError> {
    prepare_in(&dir()?, download)
}

/// Whether the user wants it.
pub fn is_enabled() -> bool {
    dir().is_ok_and(|dir| !dir.join(OFF).exists())
}

/// Turned off, it is also deleted.
pub fn set_enabled(on: bool) -> Result<(), CodecError> {
    set_enabled_in(&dir()?, on)?;
    if on { prepare() } else { Ok(()) }
}

fn set_enabled_in(dir: &Path, on: bool) -> Result<(), CodecError> {
    let off = dir.join(OFF);
    if on {
        return remove(&off);
    }
    std::fs::create_dir_all(dir).map_err(|e| failed(&e))?;
    File::create(&off).map_err(|e| failed(&e))?;
    // What still uses it keeps it until it ends.
    remove(&dir.join(FILE.0))
}

fn remove(path: &Path) -> Result<(), CodecError> {
    match std::fs::remove_file(path) {
        Err(e) if e.kind() != std::io::ErrorKind::NotFound => Err(failed(&e)),
        _ => Ok(()),
    }
}

fn prepare_in(dir: &Path, fetch: impl FnOnce() -> Result<Vec<u8>, CodecError>) -> Result<(), CodecError> {
    let path = dir.join(FILE.0);
    let _one = DOWNLOAD.lock().unwrap_or_else(PoisonError::into_inner);
    if dir.join(OFF).exists() {
        return Err(CodecError::VideoCodecOff);
    }
    if is_whole(&path) {
        return Ok(());
    }
    let library = fetch()?;
    if sum(&library) != FILE.1 {
        return Err(CodecError::VideoCodecMissing("the file is damaged".into()));
    }
    std::fs::create_dir_all(dir).map_err(|e| failed(&e))?;
    // Another process may be doing the same: whole files only, under its name.
    let part = dir.join(format!("{}.{}.part", FILE.0, std::process::id()));
    let written = File::create(&part)
        .and_then(|mut file| {
            file.write_all(&library)?;
            file.sync_all()
        })
        .and_then(|()| std::fs::rename(&part, &path));
    if let Err(e) = written {
        let _ = std::fs::remove_file(&part);
        return Err(failed(&e));
    }
    tracing::info!("OpenH264 was downloaded from Cisco");
    Ok(())
}

fn is_whole(path: &Path) -> bool {
    std::fs::read(path).is_ok_and(|bytes| sum(&bytes) == FILE.1)
}

fn download() -> Result<Vec<u8>, CodecError> {
    #[expect(deprecated, reason = "ring is maintained; it only lacks post-quantum key exchange")]
    let encryption = rustls::crypto::ring::default_provider();
    let agent: ureq::Agent = ureq::Agent::config_builder()
        .https_only(true)
        .tls_config(
            TlsConfig::builder()
                .unversioned_rustls_crypto_provider(Arc::new(encryption))
                .build(),
        )
        .timeout_connect(Some(TIMEOUT))
        .timeout_recv_response(Some(TIMEOUT))
        .timeout_global(Some(WHOLE_TIMEOUT))
        .build()
        .into();
    let mut response = agent
        .get(format!("{FROM}{}.bz2", FILE.0))
        .call()
        .map_err(|e| failed(&e))?;
    let packed = response.body_mut().as_reader().take(MAX_BYTES);
    let mut library = Vec::new();
    bzip2::read::BzDecoder::new(packed)
        .take(MAX_BYTES)
        .read_to_end(&mut library)
        .map_err(|e| failed(&e))?;
    Ok(library)
}

fn failed(e: &dyn std::error::Error) -> CodecError {
    CodecError::VideoCodecMissing(e.to_string())
}

fn sum(bytes: &[u8]) -> String {
    Sha256::digest(bytes).iter().fold(String::new(), |mut s, b| {
        let _ = write!(s, "{b:02x}");
        s
    })
}

/// `~/.local/share/better-record`
fn dir() -> Result<PathBuf, CodecError> {
    let absolute = |name| std::env::var_os(name).map(PathBuf::from).filter(|p| p.is_absolute());
    absolute("XDG_DATA_HOME")
        .or_else(|| absolute("HOME").map(|home| home.join(".local/share")))
        .map(|data| data.join("better-record"))
        .ok_or_else(|| CodecError::VideoCodecMissing("this user has no home folder".into()))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn names(dir: &Path) -> Vec<String> {
        std::fs::read_dir(dir)
            .map(|files| files.map(|f| f.unwrap().file_name().into_string().unwrap()).collect())
            .unwrap_or_default()
    }

    #[test]
    fn only_the_file_cisco_published_is_kept() {
        let dir = tempfile::tempdir().unwrap();
        let wrong = prepare_in(dir.path(), || Ok(b"something else".to_vec()));
        assert!(matches!(wrong, Err(CodecError::VideoCodecMissing(_))));
        assert!(names(dir.path()).is_empty());
    }

    #[test]
    fn it_is_downloaded_once_and_again_if_damaged() {
        let dir = tempfile::tempdir().unwrap();
        let library = download().unwrap();
        prepare_in(dir.path(), || Ok(library.clone())).unwrap();
        prepare_in(dir.path(), || panic!("it is already there")).unwrap();
        std::fs::write(dir.path().join(FILE.0), b"cut").unwrap();
        prepare_in(dir.path(), || Ok(library)).unwrap();
        assert_eq!(names(dir.path()), [FILE.0]);
    }

    #[test]
    fn turned_off_it_is_gone_and_never_downloaded() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::write(dir.path().join(FILE.0), b"library").unwrap();
        set_enabled_in(dir.path(), false).unwrap();
        assert_eq!(names(dir.path()), [OFF]);
        let off = prepare_in(dir.path(), || panic!("it is off"));
        assert!(matches!(off, Err(CodecError::VideoCodecOff)));
        set_enabled_in(dir.path(), true).unwrap();
        set_enabled_in(dir.path(), true).unwrap();
        assert!(names(dir.path()).is_empty());
    }
}

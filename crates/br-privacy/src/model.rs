//! The models that read on Linux: Ocrs models
//! (<https://github.com/robertknight/ocrs-models>), trained on the `HierText`
//! dataset by Google Research, licensed under CC BY-SA 4.0. They are
//! downloaded from their author the first time, never shipped with the app.

use std::fmt::Write as _;
use std::fs::File;
use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;

use sha2::{Digest, Sha256};
use ureq::tls::TlsConfig;

use crate::PrivacyError;

const FROM: &str = "https://huggingface.co/robertknight/ocrs/resolve/main/";
const TIMEOUT: Duration = Duration::from_secs(20);
const WHOLE_TIMEOUT: Duration = Duration::from_mins(5);

struct Model {
    file: &'static str,
    bytes: u64,
    sha256: &'static str,
}

/// Finds the words.
const DETECTION: Model = Model {
    file: "text-detection-ssfbcj81.rten",
    bytes: 2_523_564,
    sha256: "614aafabf27c94d386f7aa036c967c2e47e4b9938fa11531ca8f5698c1ca4c36",
};
/// Reads them.
const RECOGNITION: Model = Model {
    file: "text-rec-checkpoint-s52qdbqt.rten",
    bytes: 9_716_444,
    sha256: "606d9a0414c6b73c99df75b707c11c70d1c8b12e1d4f900922e185fc37bfca65",
};
/// Both, in megabytes.
pub(crate) const DOWNLOAD_MB: u32 = (DETECTION.bytes + RECOGNITION.bytes).div_ceil(1_000_000) as u32;

pub(crate) fn load() -> Result<(Vec<u8>, Vec<u8>), PrivacyError> {
    let dir = dir()?;
    Ok((get(&DETECTION, &dir, download)?, get(&RECOGNITION, &dir, download)?))
}

/// The model kept in `dir`, or a new one if it is missing or damaged.
fn get(
    model: &Model,
    dir: &Path,
    fetch: impl FnOnce(&Model) -> Result<Vec<u8>, PrivacyError>,
) -> Result<Vec<u8>, PrivacyError> {
    let path = dir.join(model.file);
    if let Ok(kept) = std::fs::read(&path)
        && sum(&kept) == model.sha256
    {
        return Ok(kept);
    }
    let new = fetch(model)?;
    if sum(&new) != model.sha256 {
        return Err(PrivacyError::Model("the file is damaged".into()));
    }
    std::fs::create_dir_all(dir).map_err(|e| failed(&e))?;
    // Whole files only under its name.
    let part = dir.join(format!("{}.{}.part", model.file, std::process::id()));
    let written = File::create(&part)
        .and_then(|mut file| {
            file.write_all(&new)?;
            file.sync_all()
        })
        .and_then(|()| std::fs::rename(&part, &path));
    if let Err(e) = written {
        let _ = std::fs::remove_file(&part);
        return Err(failed(&e));
    }
    Ok(new)
}

fn download(model: &Model) -> Result<Vec<u8>, PrivacyError> {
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
        .get(format!("{FROM}{}", model.file))
        .call()
        .map_err(|e| failed(&e))?;
    let mut bytes = Vec::new();
    response
        .body_mut()
        .as_reader()
        .take(model.bytes + 1)
        .read_to_end(&mut bytes)
        .map_err(|e| failed(&e))?;
    Ok(bytes)
}

fn failed(e: &dyn std::error::Error) -> PrivacyError {
    PrivacyError::Model(e.to_string())
}

fn sum(bytes: &[u8]) -> String {
    Sha256::digest(bytes).iter().fold(String::new(), |mut s, b| {
        let _ = write!(s, "{b:02x}");
        s
    })
}

/// `~/.local/share/better-record`
fn dir() -> Result<PathBuf, PrivacyError> {
    let absolute = |name| std::env::var_os(name).map(PathBuf::from).filter(|p| p.is_absolute());
    absolute("XDG_DATA_HOME")
        .or_else(|| absolute("HOME").map(|home| home.join(".local/share")))
        .map(|data| data.join("better-record"))
        .ok_or_else(|| PrivacyError::Model("this user has no home folder".into()))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_the_right_file_is_kept_and_it_comes_once() {
        let dir = tempfile::tempdir().unwrap();
        // The sum of "model".
        let model = Model {
            file: "m.rten",
            bytes: 5,
            sha256: "9372c470eeadd5ecd9c3c74c2b3cb633f8e2f2fad799250a0f70d652b6b825e4",
        };
        let wrong = get(&model, dir.path(), |_| Ok(b"other".to_vec()));
        assert!(matches!(wrong, Err(PrivacyError::Model(_))));
        assert_eq!(std::fs::read_dir(dir.path()).unwrap().count(), 0);
        get(&model, dir.path(), |_| Ok(b"model".to_vec())).unwrap();
        get(&model, dir.path(), |_| panic!("it is already there")).unwrap();
        std::fs::write(dir.path().join("m.rten"), b"cut").unwrap();
        get(&model, dir.path(), |_| Ok(b"model".to_vec())).unwrap();
        assert_eq!(std::fs::read(dir.path().join("m.rten")).unwrap(), b"model");
    }
}

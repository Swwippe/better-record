//! The voice models (OpenAI's Whisper, MIT licence), as whisper.cpp's authors
//! publish them.

use std::fmt::Write as _;
use std::fs::File;
use std::io::{BufRead, BufReader, Read, Write};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;

use sha2::{Digest, Sha256};
use ureq::tls::TlsConfig;

use crate::{Control, SpeechError};

const FROM: &str = "https://huggingface.co/ggerganov/whisper.cpp/resolve/main/";
const CONNECT_TIMEOUT: Duration = Duration::from_secs(20);

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Model {
    /// Three times faster, with more mistakes.
    Fast,
    Precise,
}

impl Model {
    pub const fn file(self) -> &'static str {
        match self {
            Self::Fast => "ggml-base-q5_1.bin",
            Self::Precise => "ggml-small-q5_1.bin",
        }
    }

    pub const fn bytes(self) -> u64 {
        match self {
            Self::Fast => 59_707_625,
            Self::Precise => 190_085_487,
        }
    }

    const fn sha256(self) -> &'static str {
        match self {
            Self::Fast => "422f1ae452ade6f30a004d7e5c6a43195e4433bc370bf23fac9cc591f01a8898",
            Self::Precise => "ae85e4a935d7a567bd102fe55afc16bb595bdb618e11b2fc7591bc08120411bb",
        }
    }

    /// Its file in `dir`, if it was downloaded.
    pub fn find(self, dir: &Path) -> Option<PathBuf> {
        let path = dir.join(self.file());
        let whole = path.metadata().is_ok_and(|m| m.len() == self.bytes());
        whole.then_some(path)
    }
}

/// Downloads `model` into `dir`, whole or not at all. `None` when cancelled.
pub fn download(model: Model, dir: &Path, control: &Control) -> Result<Option<PathBuf>, SpeechError> {
    let failed = |e: ureq::Error| SpeechError::Download(e.to_string());
    #[expect(deprecated, reason = "ring is maintained; it only lacks post-quantum key exchange")]
    let encryption = rustls::crypto::ring::default_provider();
    let agent: ureq::Agent = ureq::Agent::config_builder()
        .https_only(true)
        .tls_config(
            TlsConfig::builder()
                .unversioned_rustls_crypto_provider(Arc::new(encryption))
                .build(),
        )
        .timeout_connect(Some(CONNECT_TIMEOUT))
        .timeout_recv_response(Some(CONNECT_TIMEOUT))
        .build()
        .into();
    let mut response = agent.get(format!("{FROM}{}", model.file())).call().map_err(failed)?;
    receive(model, response.body_mut().as_reader(), dir, control)
}

/// Keeps what `from` gives if it is the model.
fn receive(model: Model, mut from: impl Read, dir: &Path, control: &Control) -> Result<Option<PathBuf>, SpeechError> {
    std::fs::create_dir_all(dir).map_err(SpeechError::io(dir))?;
    let part = Part(dir.join(format!("{}.part", model.file())));
    let mut file = File::create(&part.0).map_err(SpeechError::io(&part.0))?;
    let mut sum = Sha256::new();
    let mut buffer = vec![0; 256 * 1024];
    let mut received = 0;
    loop {
        if control.is_cancelled() {
            return Ok(None);
        }
        let n = from
            .read(&mut buffer)
            .map_err(|e| SpeechError::Download(e.to_string()))?;
        if n == 0 {
            break;
        }
        received += n as u64;
        if received > model.bytes() {
            return Err(SpeechError::Damaged);
        }
        sum.update(&buffer[..n]);
        file.write_all(&buffer[..n]).map_err(SpeechError::io(&part.0))?;
        control.progress(received, model.bytes());
    }
    if hex(&sum.finalize()) != model.sha256() {
        return Err(SpeechError::Damaged);
    }
    file.sync_all().map_err(SpeechError::io(&part.0))?;
    drop(file);
    let path = dir.join(model.file());
    std::fs::rename(&part.0, &path).map_err(SpeechError::io(&path))?;
    Ok(Some(path))
}

/// Whether the file at `path` still is `model`: whisper.cpp trusts it.
pub fn check(model: Model, path: &Path) -> Result<(), SpeechError> {
    let mut file = BufReader::with_capacity(1 << 20, File::open(path).map_err(SpeechError::io(path))?);
    let mut sum = Sha256::new();
    loop {
        let bytes = file.fill_buf().map_err(SpeechError::io(path))?;
        if bytes.is_empty() {
            break;
        }
        sum.update(bytes);
        let read = bytes.len();
        file.consume(read);
    }
    if hex(&sum.finalize()) == model.sha256() {
        Ok(())
    } else {
        Err(SpeechError::Damaged)
    }
}

fn hex(bytes: &[u8]) -> String {
    bytes.iter().fold(String::new(), |mut s, b| {
        let _ = write!(s, "{b:02x}");
        s
    })
}

/// An unfinished file, gone if it is not renamed.
struct Part(PathBuf);

impl Drop for Part {
    fn drop(&mut self) {
        let _ = std::fs::remove_file(&self.0);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    #[ignore = "needs the network, and 60 MB of it"]
    fn the_fast_model_downloads() {
        let dir = tempfile::tempdir().unwrap();
        let path = download(Model::Fast, dir.path(), &Control::default()).unwrap().unwrap();
        check(Model::Fast, &path).unwrap();
        assert_eq!(Model::Fast.find(dir.path()), Some(path));
    }

    #[test]
    fn only_the_whole_model_is_kept() {
        let dir = tempfile::tempdir().unwrap();
        let control = Control::default();
        let wrong = receive(Model::Fast, &b"not a model"[..], dir.path(), &control);
        assert!(matches!(wrong, Err(SpeechError::Damaged)));
        control.cancel();
        let cancelled = receive(Model::Fast, std::io::repeat(0), dir.path(), &control);
        assert!(cancelled.unwrap().is_none());
        assert_eq!(std::fs::read_dir(dir.path()).unwrap().count(), 0);
        assert!(Model::Fast.find(dir.path()).is_none());
    }
}

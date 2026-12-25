//! Requests and their answers.

use std::fs::File;
use std::io::{Read, Seek, SeekFrom};
use std::path::Path;
use std::sync::Arc;
use std::sync::atomic::Ordering;
use std::time::Duration;

use serde_json::Value;
use ureq::tls::TlsConfig;
use ureq::{Agent, Body, SendBody};

use crate::{Client, Control, ShareError};

const CONNECT: Duration = Duration::from_secs(20);
const ANSWER: Duration = Duration::from_secs(60);
/// Sent at once: what is lost when the connection breaks. Both services want
/// a multiple of 4 MiB or less.
pub(crate) const PART: u64 = 16 * 1024 * 1024;
/// How often a broken connection is tried again, and after how long; the
/// wait doubles each time.
const TRIES: u32 = 6;
const WAIT: Duration = Duration::from_secs(1);
const NOTICE: Duration = Duration::from_millis(50);

#[derive(Debug)]
pub(crate) struct Http(Agent);

impl Default for Http {
    fn default() -> Self {
        // The updater brings ring too: a second library would only add weight.
        #[expect(deprecated, reason = "ring is maintained; it only lacks post-quantum key exchange")]
        let encryption = rustls::crypto::ring::default_provider();
        let config = Agent::config_builder()
            .timeout_connect(Some(CONNECT))
            .timeout_recv_response(Some(ANSWER))
            .tls_config(
                TlsConfig::builder()
                    .unversioned_rustls_crypto_provider(Arc::new(encryption))
                    .build(),
            )
            // An answer that says no is read like any other.
            .http_status_as_error(false)
            // Google answers "308" for "go on".
            .max_redirects(0)
            .max_redirects_will_error(false);
        Self(config.build().into())
    }
}

#[derive(Debug)]
pub(crate) struct Answer {
    pub(crate) status: u16,
    /// The address to send to, and what has arrived.
    pub(crate) location: Option<String>,
    pub(crate) range: Option<String>,
    pub(crate) text: String,
}

impl Answer {
    pub(crate) fn ok(&self) -> bool {
        (200..300).contains(&self.status)
    }

    pub(crate) fn json(&self) -> Value {
        serde_json::from_str(&self.text).unwrap_or(Value::Null)
    }

    /// Worth trying again.
    pub(crate) fn is_passing(&self) -> bool {
        self.status == 429 || self.status >= 500
    }
}

pub(crate) type Headers<'a> = &'a [(&'a str, &'a str)];

impl Http {
    pub(crate) fn send(
        &self,
        method: &str,
        address: &str,
        headers: Headers<'_>,
        body: SendBody<'_>,
    ) -> Result<Answer, ShareError> {
        let mut request = ureq::http::Request::builder().method(method).uri(address);
        for (name, value) in headers {
            request = request.header(*name, *value);
        }
        let request = request.body(body).map_err(|e| ShareError::System(e.to_string()))?;
        let mut response = self.0.run(request).map_err(|e| ShareError::Network(e.to_string()))?;
        let header = |name: &str| {
            let value = response.headers().get(name)?;
            value.to_str().ok().map(str::to_owned)
        };
        let (location, range) = (header("location"), header("range"));
        Ok(Answer {
            status: response.status().as_u16(),
            location,
            range,
            text: Body::read_to_string(response.body_mut()).map_err(|e| ShareError::Network(e.to_string()))?,
        })
    }

    pub(crate) fn json(&self, address: &str, token: &str, value: &Value) -> Result<Answer, ShareError> {
        let bearer = format!("Bearer {token}");
        let text = value.to_string();
        self.send(
            "POST",
            address,
            &[("Authorization", &bearer), ("Content-Type", "application/json")],
            SendBody::from_reader(&mut text.as_bytes()),
        )
    }

    pub(crate) fn form(&self, address: &str, fields: &[(&str, &str)]) -> Result<Answer, ShareError> {
        let text = url::form_urlencoded::Serializer::new(String::new())
            .extend_pairs(fields)
            .finish();
        let headers = [("Content-Type", "application/x-www-form-urlencoded")];
        self.send("POST", address, &headers, SendBody::from_reader(&mut text.as_bytes()))
    }
}

impl Client {
    /// A token for the next hours, from the one that was kept.
    pub(crate) fn access(&self, token: &str) -> Result<String, ShareError> {
        let mut fields = vec![
            ("grant_type", "refresh_token"),
            ("refresh_token", token),
            ("client_id", &self.app.id),
        ];
        if let Some(secret) = &self.app.secret {
            fields.push(("client_secret", secret));
        }
        let answer = self.http.form(&self.at.token, &fields)?;
        let json = answer.json();
        if let Some(access) = json["access_token"].as_str().filter(|_| answer.ok()) {
            return Ok(access.to_owned());
        }
        if json["error"] == "invalid_grant" {
            return Err(ShareError::SignedOut);
        }
        Err(refused(&answer))
    }
}

/// What the service says, short enough to be shown.
pub(crate) fn refused(answer: &Answer) -> ShareError {
    let json = answer.json();
    let said = [
        &json["error"]["message"],
        &json["error_description"],
        &json["error_summary"],
        &json["error"],
    ]
    .into_iter()
    .find_map(Value::as_str)
    .unwrap_or(&answer.text);
    let said: String = said.chars().take(200).collect();
    ShareError::Refused(format!("{said} ({})", answer.status))
}

/// The file being sent.
pub(crate) struct Upload<'a> {
    file: File,
    path: &'a Path,
    pub(crate) size: u64,
    control: &'a Control,
}

impl<'a> Upload<'a> {
    pub(crate) fn new(path: &'a Path, control: &'a Control) -> Result<Self, ShareError> {
        let failed = |source| ShareError::Io {
            path: path.to_path_buf(),
            source,
        };
        let file = File::open(path).map_err(failed)?;
        let size = file.metadata().map_err(failed)?.len();
        control.total.store(size, Ordering::Relaxed);
        Ok(Self {
            file,
            path,
            size,
            control,
        })
    }

    /// Sends the file part by part. `send` is given where a part starts, its
    /// length and its content; it says how far the service is, or a result
    /// when it has everything. After a broken connection, `ask` says how far
    /// the service is.
    pub(crate) fn run<T>(
        &mut self,
        mut send: impl FnMut(u64, u64, SendBody<'_>) -> Result<Step<T>, ShareError>,
        mut ask: impl FnMut() -> Result<Step<T>, ShareError>,
    ) -> Result<T, ShareError> {
        let mut at = 0;
        let mut tries = 0;
        loop {
            self.control.sent.store(at, Ordering::Relaxed);
            let length = PART.min(self.size - at);
            self.file.seek(SeekFrom::Start(at)).map_err(|source| ShareError::Io {
                path: self.path.to_path_buf(),
                source,
            })?;
            let mut content = Watched {
                file: (&self.file).take(length),
                control: self.control,
            };
            let mut step = send(at, length, SendBody::from_reader(&mut content));
            while let Ok(Step::Again) | Err(ShareError::Network(_)) = &step {
                tries += 1;
                if tries >= TRIES {
                    return Err(match step {
                        Err(e) => e,
                        Ok(_) => ShareError::Network("the service is busy".into()),
                    });
                }
                self.wait(WAIT * 2u32.pow(tries - 1))?;
                step = ask();
            }
            match step? {
                Step::Done(result) => return Ok(result),
                Step::At(next) if next <= self.size => {
                    if next > at {
                        tries = 0;
                    } else {
                        tries += 1;
                        if tries >= TRIES {
                            return Err(ShareError::Refused("it does not take the file".into()));
                        }
                    }
                    at = next;
                }
                Step::At(_) | Step::Again => return Err(ShareError::Refused("it lost the file".into())),
            }
        }
    }

    fn wait(&self, time: Duration) -> Result<(), ShareError> {
        let mut left = time;
        while !left.is_zero() {
            if self.control.is_cancelled() {
                return Err(ShareError::Network("cancelled".into()));
            }
            std::thread::sleep(NOTICE.min(left));
            left = left.saturating_sub(NOTICE);
        }
        Ok(())
    }
}

pub(crate) enum Step<T> {
    /// The service has this many bytes.
    At(u64),
    /// It has a passing problem.
    Again,
    Done(T),
}

/// Counts what is read, and stops when cancelled.
struct Watched<'a> {
    file: std::io::Take<&'a File>,
    control: &'a Control,
}

impl Read for Watched<'_> {
    fn read(&mut self, buffer: &mut [u8]) -> std::io::Result<usize> {
        if self.control.is_cancelled() {
            return Err(std::io::Error::other("cancelled"));
        }
        let n = self.file.read(buffer)?;
        self.control.sent.fetch_add(n as u64, Ordering::Relaxed);
        Ok(n)
    }
}

//! Sends a video to the user's own Google Drive or Dropbox, and makes a link
//! to it. There is no server of ours in between: the app talks to the
//! service, with the right to touch only the files it put there itself.
//!
//! The user signs in with their browser ([`Client::sign_in`]), which gives a
//! token to keep somewhere safe; [`Client::send`] works with it until the
//! user takes it back, here ([`Client::sign_out`]) or at the service.

mod dropbox;
mod google;
mod http;
mod sign_in;

use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};

use br_core::ErrorCode;

use crate::http::Http;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Service {
    GoogleDrive,
    Dropbox,
}

/// How the service knows this app. Neither part is a secret: they are in
/// every copy of the app, and PKCE protects the sign-in.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AppId {
    pub id: String,
    /// Google gives one to desktop apps too, and wants it back.
    pub secret: Option<String>,
}

/// Where the service is; elsewhere only in tests.
#[derive(Debug, Clone)]
pub struct Addresses {
    pub sign_in: String,
    pub token: String,
    pub api: String,
    pub upload: String,
}

/// Follows and cancels work from another thread.
#[derive(Debug, Default)]
pub struct Control {
    cancelled: AtomicBool,
    sent: AtomicU64,
    total: AtomicU64,
}

impl Control {
    pub fn cancel(&self) {
        self.cancelled.store(true, Ordering::Release);
    }

    pub fn is_cancelled(&self) -> bool {
        self.cancelled.load(Ordering::Acquire)
    }

    /// Bytes sent and to send; 0 of 0 before it starts.
    pub fn progress(&self) -> (u64, u64) {
        (self.sent.load(Ordering::Relaxed), self.total.load(Ordering::Relaxed))
    }
}

#[derive(Debug, thiserror::Error)]
#[non_exhaustive]
pub enum ShareError {
    #[error("{}: {source}", path.display())]
    Io {
        path: PathBuf,
        #[source]
        source: std::io::Error,
    },
    #[error("the browser could not be opened: {0}")]
    Browser(String),
    #[error("signing in took too long")]
    TooLong,
    #[error("access was refused")]
    Denied,
    #[error("the account must be connected again")]
    SignedOut,
    #[error("there is no room left in the account")]
    Full,
    #[error("no connection to the service: {0}")]
    Network(String),
    #[error("the service refused: {0}")]
    Refused(String),
    #[error("{0}")]
    System(String),
}

impl ShareError {
    pub fn code(&self) -> ErrorCode {
        match self {
            Self::Denied | Self::SignedOut => ErrorCode::PermissionDenied,
            Self::System(_) => ErrorCode::Internal,
            _ => ErrorCode::Io,
        }
    }
}

#[derive(Debug)]
pub struct Client {
    service: Service,
    app: AppId,
    at: Addresses,
    http: Http,
}

impl Client {
    pub fn new(service: Service, app: AppId) -> Self {
        let at = match service {
            Service::GoogleDrive => google::addresses(),
            Service::Dropbox => dropbox::addresses(),
        };
        Self::at(service, app, at)
    }

    pub fn at(service: Service, app: AppId, at: Addresses) -> Self {
        Self {
            service,
            app,
            at,
            http: Http::default(),
        }
    }

    /// Asks the user in their browser (`open` shows an address in it), which
    /// then shows `done`. Gives the token to keep; `None` when cancelled.
    pub fn sign_in(
        &self,
        open: impl FnOnce(&str) -> std::io::Result<()>,
        done: &str,
        control: &Control,
    ) -> Result<Option<String>, ShareError> {
        sign_in::sign_in(self, open, done, control)
    }

    /// Sends `file` as `name` and gives a link that anyone can watch it with.
    /// `None` when cancelled.
    pub fn send(&self, token: &str, file: &Path, name: &str, control: &Control) -> Result<Option<String>, ShareError> {
        let sent = match self.service {
            Service::GoogleDrive => google::send(self, token, file, name, control),
            Service::Dropbox => dropbox::send(self, token, file, name, control),
        };
        match sent {
            // Cutting the connection is how it is cancelled.
            _ if control.is_cancelled() => Ok(None),
            sent => sent.map(Some),
        }
    }

    /// Makes `token` useless.
    pub fn sign_out(&self, token: &str) -> Result<(), ShareError> {
        match self.service {
            Service::GoogleDrive => google::sign_out(self, token),
            Service::Dropbox => dropbox::sign_out(self, token),
        }
    }
}

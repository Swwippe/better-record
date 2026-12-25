//! `org.freedesktop.portal.ScreenCast`: the dialog where the user chooses.

use std::collections::HashMap;
use std::sync::Arc;
use std::sync::atomic::{AtomicU32, Ordering};

use br_platform::PlatformError;
use zbus::blocking::{Connection, Proxy};
use zbus::zvariant::{OwnedFd, OwnedObjectPath, OwnedValue, Value};

use crate::CaptureError;

const SERVICE: &str = "org.freedesktop.portal.Desktop";
const PATH: &str = "/org/freedesktop/portal/desktop";
const SCREEN_CAST: &str = "org.freedesktop.portal.ScreenCast";
/// Pointer modes of the portal: in the picture, or beside it.
const POINTER_HIDDEN: u32 = 1;
const POINTER_IN_PICTURE: u32 = 2;
const POINTER_APART: u32 = 4;

/// What the dialog offers.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum What {
    Display,
    Window,
}

/// What the user allowed, until the last copy of it is dropped.
#[derive(Debug, Clone)]
pub struct Picked(Arc<Session>);

#[derive(Debug)]
struct Session {
    connection: Connection,
    path: OwnedObjectPath,
    node: u32,
    what: What,
    pointer_apart: bool,
}

impl PartialEq for Picked {
    fn eq(&self, other: &Self) -> bool {
        Arc::ptr_eq(&self.0, &other.0)
    }
}

impl Eq for Picked {}

impl Picked {
    pub fn what(&self) -> What {
        self.0.what
    }

    /// The portal does not tell the name of what was chosen.
    pub fn name(&self) -> &'static str {
        match self.0.what {
            What::Display => "Display",
            What::Window => "Window",
        }
    }

    /// The pointer comes beside the picture. Some desktops can only draw it in.
    pub fn pointer_apart(&self) -> bool {
        self.0.pointer_apart
    }

    pub(super) fn node(&self) -> u32 {
        self.0.node
    }

    /// A connection to PipeWire that sees only this stream.
    pub(super) fn open_remote(&self) -> Result<std::os::fd::OwnedFd, CaptureError> {
        let options: HashMap<&str, Value<'_>> = HashMap::new();
        let fd: OwnedFd = screen_cast(&self.0.connection)?
            .call("OpenPipeWireRemote", &(&self.0.path, options))
            .map_err(failed("ScreenCast.OpenPipeWireRemote"))?;
        Ok(fd.into())
    }
}

impl Drop for Session {
    fn drop(&mut self) {
        close_session(&self.connection, &self.path);
    }
}

pub(super) fn close_session(connection: &Connection, path: &OwnedObjectPath) {
    let closed = Proxy::new(connection, SERVICE, path, "org.freedesktop.portal.Session")
        .and_then(|session| session.call_method("Close", &()));
    if let Err(e) = closed {
        // The desktop may have closed it first.
        tracing::debug!("closing a session of the desktop portal: {e}");
    }
}

/// Whether displays and windows can only be reached through the portal.
pub fn is_needed() -> bool {
    std::env::var_os("WAYLAND_DISPLAY").is_some_and(|v| !v.is_empty())
        || std::env::var("XDG_SESSION_TYPE").is_ok_and(|v| v == "wayland")
}

pub(super) fn failed(operation: &'static str) -> impl FnOnce(zbus::Error) -> CaptureError {
    move |e| {
        CaptureError::Platform(PlatformError::System {
            operation,
            detail: e.to_string(),
        })
    }
}

/// One of the things that the portal does.
pub(super) fn open(connection: &Connection, interface: &'static str) -> Result<Proxy<'static>, CaptureError> {
    Proxy::new(connection, SERVICE, PATH, interface).map_err(failed("opening the desktop portal"))
}

fn screen_cast(connection: &Connection) -> Result<Proxy<'static>, CaptureError> {
    open(connection, SCREEN_CAST)
}

/// Starts a session, which the caller has to close.
pub(super) fn create_session(connection: &Connection, portal: &Proxy<'_>) -> Result<OwnedObjectPath, CaptureError> {
    let session = token();
    let created = request(connection, |handle| {
        let options = HashMap::from([
            ("handle_token", Value::from(handle)),
            ("session_handle_token", Value::from(session.as_str())),
        ]);
        portal.call_method("CreateSession", &(options,))
    })?;
    created
        .get("session_handle")
        .and_then(|v| v.downcast_ref::<&str>().ok())
        .and_then(|p| OwnedObjectPath::try_from(p).ok())
        .ok_or(CaptureError::Unsupported("the desktop portal gave no session"))
}

/// Shows the dialog of the desktop, and waits for the answer.
pub fn pick(what: What) -> Result<Picked, CaptureError> {
    let connection = Connection::session().map_err(failed("connecting to the session bus"))?;
    let portal = screen_cast(&connection)?;
    let modes: u32 = portal
        .get_property("AvailableCursorModes")
        .map_err(|_| CaptureError::Unsupported("this desktop has no screen recording portal"))?;
    let pointer = [POINTER_APART, POINTER_IN_PICTURE, POINTER_HIDDEN]
        .into_iter()
        .find(|mode| modes & mode != 0)
        .unwrap_or(POINTER_HIDDEN);

    let path = create_session(&connection, &portal)?;
    // From here on, a failure closes the session.
    let mut session = Session {
        connection: connection.clone(),
        path,
        node: 0,
        what,
        pointer_apart: pointer != POINTER_IN_PICTURE,
    };
    let types: u32 = match what {
        What::Display => 1,
        What::Window => 2,
    };
    request(&connection, |handle| {
        let options = HashMap::from([
            ("handle_token", Value::from(handle)),
            ("types", Value::from(types)),
            ("multiple", Value::from(false)),
            ("cursor_mode", Value::from(pointer)),
        ]);
        portal.call_method("SelectSources", &(&session.path, options))
    })?;
    let started = request(&connection, |handle| {
        let options = HashMap::from([("handle_token", Value::from(handle))]);
        portal.call_method("Start", &(&session.path, "", options))
    })?;
    session.node = started
        .get("streams")
        .and_then(first_stream)
        .ok_or(CaptureError::Unsupported("the desktop portal gave no picture"))?;
    Ok(Picked(Arc::new(session)))
}

/// `streams` is a list of (PipeWire node, properties).
fn first_stream(streams: &OwnedValue) -> Option<u32> {
    let Value::Array(streams) = &**streams else {
        return None;
    };
    let Value::Structure(stream) = streams.iter().next()? else {
        return None;
    };
    stream.fields().first()?.downcast_ref::<u32>().ok()
}

fn token() -> String {
    static NEXT: AtomicU32 = AtomicU32::new(0);
    format!(
        "better_record_{}_{}",
        std::process::id(),
        NEXT.fetch_add(1, Ordering::Relaxed)
    )
}

/// Calls the portal, which answers later with a signal: the user may have to
/// decide first.
pub(super) fn request(
    connection: &Connection,
    call: impl FnOnce(&str) -> zbus::Result<zbus::Message>,
) -> Result<HashMap<String, OwnedValue>, CaptureError> {
    let failed = || failed("asking the desktop portal");
    let handle = token();
    let sender = connection
        .unique_name()
        .map(|n| n.trim_start_matches(':').replace('.', "_"))
        .unwrap_or_default();
    // Listened to before the call: the answer can be immediate.
    let answers = Proxy::new(
        connection,
        SERVICE,
        format!("{PATH}/request/{sender}/{handle}"),
        "org.freedesktop.portal.Request",
    )
    .map_err(failed())?;
    let mut answers = answers.receive_signal("Response").map_err(failed())?;
    call(&handle).map_err(failed())?;
    let answer = answers.next().ok_or(CaptureError::SourceLost)?;
    let (code, results): (u32, HashMap<String, OwnedValue>) = answer.body().deserialize().map_err(failed())?;
    match code {
        0 => Ok(results),
        1 => Err(CaptureError::Cancelled),
        _ => Err(CaptureError::Unsupported("the desktop refused")),
    }
}

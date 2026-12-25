//! The text caret on an X11 desktop, told by the applications themselves
//! through AT-SPI, the accessibility bus. GTK applications are always on it;
//! browsers and Qt ones when the desktop's accessibility is turned on. We do
//! not turn it on: it slows them down.
//!
//! Not under Wayland, where no application knows its place on the screen.

use std::sync::atomic::AtomicBool;
use std::sync::mpsc::Sender;
use std::sync::{Arc, Mutex, PoisonError};
use std::time::{Duration, Instant};

use br_core::PhysicalPoint;
use zbus::blocking::connection::Builder;
use zbus::blocking::{Connection, MessageIterator};
use zbus::names::OwnedUniqueName;
use zbus::zvariant::{OwnedObjectPath, Structure, Value};

use crate::GeometrySource;
use crate::caret::{follow, is_recorded};
use crate::raw::RawEvent;

/// An application that takes longer to answer is left alone.
const PATIENCE: Duration = Duration::from_millis(300);
/// Typing moves the caret: one that has not moved for this long is elsewhere.
const FRESH: Duration = Duration::from_millis(1000);
/// A field without a readable caret stands for it up to this height.
const MAX_FIELD_HEIGHT: i32 = 120;
const EVENTS: &str = "org.a11y.atspi.Event.Object";
/// `ATSPI_ROLE_PASSWORD_TEXT`.
const PASSWORD: u32 = 40;
/// `ATSPI_COORD_TYPE_SCREEN`.
const ON_SCREEN: u32 = 0;

/// Runs until `stop`.
pub(crate) fn run(typed: &AtomicBool, stop: &AtomicBool, source: Option<&GeometrySource>, out: &Sender<RawEvent>) {
    let finder = match CaretFinder::open() {
        Ok(f) => f,
        Err(e) => {
            tracing::info!("the place of typed text is not recorded: {e}");
            return;
        }
    };
    follow(typed, stop, out, || finder.find().filter(|&at| is_recorded(source, at)));
}

/// A caret that moved.
#[derive(Clone)]
struct Moved {
    application: OwnedUniqueName,
    text: OwnedObjectPath,
    offset: i32,
    at: Instant,
}

struct CaretFinder {
    bus: Connection,
    last: Arc<Mutex<Option<Moved>>>,
}

impl CaretFinder {
    fn open() -> zbus::Result<Self> {
        let session = Connection::session()?;
        // Asking would start the service where nothing uses it.
        let running: bool = session
            .call_method(
                Some("org.freedesktop.DBus"),
                "/org/freedesktop/DBus",
                Some("org.freedesktop.DBus"),
                "NameHasOwner",
                &"org.a11y.Bus",
            )?
            .body()
            .deserialize()?;
        if !running {
            return Err(zbus::Error::Unsupported);
        }
        let address: String = session
            .call_method(
                Some("org.a11y.Bus"),
                "/org/a11y/bus",
                Some("org.a11y.Bus"),
                "GetAddress",
                &(),
            )?
            .body()
            .deserialize()?;
        let bus = Builder::address(address.as_str())?.method_timeout(PATIENCE).build()?;
        // Applications send what somebody asked for.
        bus.call_method(
            Some("org.a11y.atspi.Registry"),
            "/org/a11y/atspi/registry",
            Some("org.a11y.atspi.Registry"),
            "RegisterEvent",
            &"object:text-caret-moved",
        )?;
        let rule = zbus::MatchRule::builder()
            .msg_type(zbus::message::Type::Signal)
            .interface(EVENTS)?
            .member("TextCaretMoved")?
            .build();
        let events = MessageIterator::for_match_rule(rule, &bus, None)?;
        let last = Arc::new(Mutex::new(None));
        let seen = Arc::clone(&last);
        // Ends with the connection.
        std::thread::Builder::new()
            .name("input-caret-events".into())
            .spawn(move || {
                for message in events.flatten() {
                    if let Some(moved) = moved(&message) {
                        *seen.lock().unwrap_or_else(PoisonError::into_inner) = Some(moved);
                    }
                }
            })
            .map_err(|e| zbus::Error::InputOutput(e.into()))?;
        Ok(Self { bus, last })
    }

    /// The centre of the caret that moved last, if that was just now.
    fn find(&self) -> Option<PhysicalPoint> {
        let moved = self.last.lock().unwrap_or_else(PoisonError::into_inner).clone()?;
        if moved.at.elapsed() > FRESH {
            return None;
        }
        // Unknown counts as a password.
        let role: u32 = self.ask(&moved, "Accessible", "GetRole", &())?;
        if role == PASSWORD {
            return None;
        }
        let of = |offset: i32| -> Option<[i32; 4]> {
            let (x, y, w, h) = self.ask(&moved, "Text", "GetCharacterExtents", &(offset, ON_SCREEN))?;
            (h >= 2).then_some([x, y, w, h])
        };
        if let Some([x, y, _, h]) = of(moved.offset) {
            return Some(PhysicalPoint::new(x, y + h / 2));
        }
        // Nothing is after the caret at the end of a text: what is before.
        if let Some([x, y, w, h]) = (moved.offset > 0).then(|| of(moved.offset - 1)).flatten() {
            return Some(PhysicalPoint::new(x + w, y + h / 2));
        }
        let (x, y, w, h): (i32, i32, i32, i32) = self.ask(&moved, "Component", "GetExtents", &ON_SCREEN)?;
        (2..=MAX_FIELD_HEIGHT)
            .contains(&h)
            .then(|| PhysicalPoint::new(x + w / 2, y + h / 2))
    }

    fn ask<T>(
        &self,
        moved: &Moved,
        interface: &str,
        method: &str,
        body: &(impl serde::Serialize + zbus::zvariant::DynamicType),
    ) -> Option<T>
    where
        T: serde::de::DeserializeOwned + zbus::zvariant::Type,
    {
        let interface = format!("org.a11y.atspi.{interface}");
        let answer = self
            .bus
            .call_method(
                Some(&moved.application),
                &moved.text,
                Some(interface.as_str()),
                method,
                body,
            )
            .ok()?;
        answer.body().deserialize().ok()
    }
}

impl Drop for CaretFinder {
    fn drop(&mut self) {
        // Ends the thread that waits for events.
        let _ = self.bus.clone().close();
    }
}

/// Reads an event: what it is about, then the new place of the caret.
fn moved(message: &zbus::Message) -> Option<Moved> {
    let header = message.header();
    let body = message.body();
    // What comes after differs between versions.
    let fields: Structure<'_> = body.deserialize().ok()?;
    let Some(Value::I32(offset)) = fields.fields().get(1) else {
        return None;
    };
    Some(Moved {
        application: header.sender()?.to_owned().into(),
        text: header.path()?.to_owned().into(),
        offset: *offset,
        at: Instant::now(),
    })
}

//! The shortcut of a Wayland desktop, with a stand-in for the desktop. Needs a
//! session bus of its own:
//!
//! `BR_TEST_PORTAL=1 dbus-run-session -- cargo test -p br-capture --test portal_shortcut`

#![cfg(target_os = "linux")]
#![allow(clippy::unwrap_used, clippy::print_stderr)]
#![allow(clippy::needless_pass_by_value, reason = "the signatures that zbus asks for")]

use std::collections::HashMap;
use std::sync::mpsc::{Sender, channel};
use std::time::Duration;

use br_capture::CaptureError;
use br_capture::portal::DesktopShortcut;
use zbus::blocking::{Connection, connection};
use zbus::interface;
use zbus::message::Header;
use zbus::zvariant::{ObjectPath, OwnedObjectPath, OwnedValue, Value};

const PATH: &str = "/org/freedesktop/portal/desktop";
const SHORTCUTS: &str = "org.freedesktop.portal.GlobalShortcuts";
const SECOND: Duration = Duration::from_secs(1);

type Options = HashMap<String, OwnedValue>;

/// What the desktop was asked: the keys, and the end of a session.
struct Desktop {
    asked: Sender<String>,
    refuses: bool,
}

struct Session(Sender<String>);

#[interface(name = "org.freedesktop.portal.Session")]
impl Session {
    fn close(&self) {
        self.0.send("closed".into()).unwrap();
    }
}

fn text(options: &Options, name: &str) -> String {
    options[name].downcast_ref::<String>().unwrap()
}

/// Where the program listens to the answer, as the portal's rules say.
fn answer(
    bus: &zbus::Connection,
    header: &Header<'_>,
    options: &Options,
    code: u32,
    results: HashMap<&'static str, Value<'static>>,
) -> OwnedObjectPath {
    let sender = header.sender().unwrap().trim_start_matches(':').replace('.', "_");
    let path = format!("{PATH}/request/{sender}/{}", text(options, "handle_token"));
    let to = path.clone();
    // Programs only listen to the portal itself.
    let bus = Connection::from(bus.clone());
    std::thread::spawn(move || {
        bus.emit_signal(
            None::<&str>,
            to,
            "org.freedesktop.portal.Request",
            "Response",
            &(code, results),
        )
        .unwrap();
    });
    ObjectPath::try_from(path).unwrap().into()
}

#[interface(name = "org.freedesktop.portal.GlobalShortcuts")]
impl Desktop {
    #[zbus(property, name = "version")]
    fn version(&self) -> u32 {
        1
    }

    async fn create_session(
        &self,
        options: Options,
        #[zbus(header)] header: Header<'_>,
        #[zbus(connection)] bus: &zbus::Connection,
        #[zbus(object_server)] server: &zbus::ObjectServer,
    ) -> OwnedObjectPath {
        let path = format!("{PATH}/session/{}", text(&options, "session_handle_token"));
        server.at(path.as_str(), Session(self.asked.clone())).await.unwrap();
        answer(
            bus,
            &header,
            &options,
            0,
            HashMap::from([("session_handle", Value::from(path))]),
        )
    }

    fn bind_shortcuts(
        &self,
        session: OwnedObjectPath,
        shortcuts: Vec<(String, Options)>,
        _parent: &str,
        options: Options,
        #[zbus(header)] header: Header<'_>,
        #[zbus(connection)] bus: &zbus::Connection,
    ) -> OwnedObjectPath {
        let (id, wanted) = &shortcuts[0];
        self.asked
            .send(format!("{session} {id} {}", text(wanted, "preferred_trigger")))
            .unwrap();
        answer(bus, &header, &options, u32::from(self.refuses), HashMap::new())
    }
}

#[test]
fn a_desktop_shares_a_shortcut_until_it_is_dropped() {
    if std::env::var_os("BR_TEST_PORTAL").is_none() {
        eprintln!("skipped: BR_TEST_PORTAL is not set");
        return;
    }
    let (asked, questions) = channel();
    let desktop = |refuses| {
        let desktop = Desktop {
            asked: asked.clone(),
            refuses,
        };
        connection::Builder::session()
            .unwrap()
            .name("org.freedesktop.portal.Desktop")
            .unwrap()
            .serve_at(PATH, desktop)
            .unwrap()
            .build()
            .unwrap()
    };

    let bus = desktop(false);
    let (press, presses) = channel();
    let shortcut = DesktopShortcut::bind("Start", "CTRL+SHIFT+F9", move || press.send(()).unwrap()).unwrap();
    let question = questions.recv_timeout(SECOND).unwrap();
    let session = question.strip_suffix(" record CTRL+SHIFT+F9").unwrap().to_owned();
    let activate = |session: &str, id: &str| {
        let session = ObjectPath::try_from(session.to_owned()).unwrap();
        let options: HashMap<&str, Value<'_>> = HashMap::new();
        bus.emit_signal(
            None::<&str>,
            PATH,
            SHORTCUTS,
            "Activated",
            &(session, id, 0_u64, options),
        )
        .unwrap();
    };
    activate(&session, "record");
    presses.recv_timeout(SECOND).unwrap();
    // Of another program, or another shortcut.
    activate(&format!("{PATH}/session/other"), "record");
    activate(&session, "other");
    presses.recv_timeout(SECOND / 4).unwrap_err();

    drop(shortcut);
    assert_eq!(questions.recv_timeout(SECOND).unwrap(), "closed");
    // The thread is over: nobody holds the other end.
    assert_eq!(
        presses.recv_timeout(SECOND),
        Err(std::sync::mpsc::RecvTimeoutError::Disconnected)
    );
    drop(bus);

    // The user says no.
    let _bus = desktop(true);
    let refused = DesktopShortcut::bind("Start", "CTRL+r", || ()).unwrap_err();
    assert!(matches!(refused, CaptureError::Cancelled), "{refused}");
    assert!(questions.recv_timeout(SECOND).unwrap().ends_with(" record CTRL+r"));
    assert_eq!(questions.recv_timeout(SECOND).unwrap(), "closed");
}

//! `org.freedesktop.portal.GlobalShortcuts`: a Wayland desktop shares no key
//! with a program, unless the user lets it have one shortcut. The desktop may
//! ask, and the user may choose other keys there.

use std::collections::HashMap;

use zbus::blocking::Connection;
use zbus::zvariant::{OwnedObjectPath, OwnedValue, Value};

use super::dialog::{close_session, create_session, failed, open, request};
use crate::CaptureError;

const GLOBAL_SHORTCUTS: &str = "org.freedesktop.portal.GlobalShortcuts";
const ID: &str = "record";

/// Keys that the desktop listens to for this program, until it is dropped.
#[derive(Debug)]
pub struct DesktopShortcut {
    connection: Connection,
    session: OwnedObjectPath,
}

impl DesktopShortcut {
    /// Asks for `keys`, as the desktop writes them (`CTRL+SHIFT+F9`), and calls
    /// `pressed` on a thread of its own. Waits for the user's answer.
    pub fn bind(
        description: &str,
        keys: &str,
        mut pressed: impl FnMut() + Send + 'static,
    ) -> Result<Self, CaptureError> {
        // Its own connection: closing it ends the thread.
        let connection = Connection::session().map_err(failed("connecting to the session bus"))?;
        let portal = open(&connection, GLOBAL_SHORTCUTS)?;
        portal
            .get_property::<u32>("version")
            .map_err(|_| CaptureError::Unsupported("this desktop shares no shortcuts"))?;
        let session = create_session(&connection, &portal)?;
        // From here on, a failure closes the session.
        let shortcut = Self { connection, session };
        let activations = portal
            .receive_signal("Activated")
            .map_err(failed("listening to the desktop portal"))?;
        let bound = request(&shortcut.connection, |handle| {
            let wanted = HashMap::from([
                ("description", Value::from(description)),
                ("preferred_trigger", Value::from(keys)),
            ]);
            let options = HashMap::from([("handle_token", Value::from(handle))]);
            portal.call_method("BindShortcuts", &(&shortcut.session, vec![(ID, wanted)], "", options))
        })?;
        if !has_one(&bound) {
            return Err(CaptureError::Cancelled);
        }
        let session = shortcut.session.clone();
        std::thread::Builder::new()
            .name("desktop-shortcut".into())
            .spawn(move || {
                // Ends with the connection.
                for message in activations {
                    let body = message.body();
                    let activated: Result<(OwnedObjectPath, String, u64, HashMap<String, OwnedValue>), _> =
                        body.deserialize();
                    if activated.is_ok_and(|(from, id, ..)| from == session && id == ID) {
                        pressed();
                    }
                }
            })
            .map_err(|_| CaptureError::Unsupported("could not start the shortcut thread"))?;
        Ok(shortcut)
    }
}

impl Drop for DesktopShortcut {
    fn drop(&mut self) {
        close_session(&self.connection, &self.session);
        if let Err(e) = self.connection.clone().close() {
            tracing::debug!("closing the shortcut's connection: {e}");
        }
    }
}

/// Whether the user kept the shortcut. A desktop that does not say has it.
fn has_one(bound: &HashMap<String, OwnedValue>) -> bool {
    match bound.get("shortcuts").map(|v| &**v) {
        Some(Value::Array(shortcuts)) => !shortcuts.is_empty(),
        _ => true,
    }
}

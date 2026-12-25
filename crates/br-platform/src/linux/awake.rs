use x11rb::connection::Connection;
use x11rb::protocol::screensaver::ConnectionExt;
use x11rb::rust_connection::RustConnection;

use super::failed;
use crate::PlatformError;

/// The X server neither blanks the screen nor counts the session as idle
/// while this connection is open.
pub(crate) struct KeptAwake {
    _connection: RustConnection,
}

pub(crate) fn keep_awake() -> Result<KeptAwake, PlatformError> {
    let (connection, _) = x11rb::connect(None).map_err(failed("connecting to the X server"))?;
    // The extension must be greeted before it takes requests.
    connection
        .screensaver_query_version(1, 1)
        .map_err(failed("ScreenSaver::QueryVersion"))?
        .reply()
        .map_err(failed("ScreenSaver::QueryVersion"))?;
    connection
        .screensaver_suspend(1)
        .map_err(failed("ScreenSaver::Suspend"))?
        .check()
        .map_err(failed("ScreenSaver::Suspend"))?;
    connection.flush().map_err(failed("ScreenSaver::Suspend"))?;
    Ok(KeptAwake {
        _connection: connection,
    })
}

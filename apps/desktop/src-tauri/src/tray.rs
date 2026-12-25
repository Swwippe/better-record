//! Pause and stop in the desktop's panel. Linux cannot leave the controls out
//! of the picture of a display: with a single one, they are here.

use br_core::MediaTime;
use tauri::menu::{Menu, MenuItem};
use tauri::tray::TrayIconBuilder;
use tauri::{AppHandle, Manager};

use crate::dto::ControlLabels;
use crate::recording::Recorder;

const ID: &str = "recording";
const PAUSE: &str = "pause";
const STOP: &str = "stop";
/// Time to click on the icon, then on its menu: those clicks are recorded.
const MENU: MediaTime = MediaTime::from_nanos(2_000_000_000);

/// A desktop without a panel shows nothing: the shortcut and the window of
/// the app stop the recording too.
pub(crate) fn show(app: &AppHandle, labels: &ControlLabels) {
    // The library that shows it stops the app when it is missing.
    if !br_platform::x11::has_library(&[c"libayatana-appindicator3.so.1", c"libappindicator3.so.1"]) {
        tracing::warn!("no library to show the controls in the panel");
        return;
    }
    let (handle, labels) = (app.clone(), labels.clone());
    let asked = app.run_on_main_thread(move || {
        if let Err(e) = open(&handle, labels) {
            tracing::warn!("the controls are not in the panel: {e}");
        }
    });
    if let Err(e) = asked {
        tracing::warn!("the controls are not in the panel: {e}");
    }
}

pub(crate) fn hide(app: &AppHandle) {
    let handle = app.clone();
    if let Err(e) = app.run_on_main_thread(move || drop(handle.remove_tray_by_id(ID))) {
        tracing::warn!("removing the controls from the panel: {e}");
    }
}

fn open(app: &AppHandle, labels: ControlLabels) -> tauri::Result<()> {
    // Already over, or shown.
    if !app.state::<Recorder>().is_recording() || app.tray_by_id(ID).is_some() {
        return Ok(());
    }
    let pause = MenuItem::with_id(app, PAUSE, &labels.pause, true, None::<&str>)?;
    let stop = MenuItem::with_id(app, STOP, &labels.stop, true, None::<&str>)?;
    let mut tray = TrayIconBuilder::with_id(ID)
        .title("Better Record")
        .menu(&Menu::with_items(app, &[&stop, &pause])?)
        .on_menu_event(move |app, event| {
            let recorder = app.state::<Recorder>();
            if event.id() == STOP {
                stop_apart(app);
            } else if event.id() == PAUSE {
                let paused = !recorder.is_paused();
                let next = if paused { &labels.resume } else { &labels.pause };
                if let Err(e) = recorder.set_paused(paused) {
                    tracing::warn!("pausing from the panel: {e:?}");
                } else if let Err(e) = pause.set_text(next) {
                    tracing::warn!("the controls in the panel: {e}");
                }
            }
        });
    if let Some(icon) = app.default_window_icon() {
        tray = tray.icon(icon.clone());
    }
    tray.build(app)?;
    Ok(())
}

/// Stopping takes a moment, and closes windows: not on the main thread.
fn stop_apart(app: &AppHandle) {
    let app = app.clone();
    let stopping = std::thread::Builder::new().name("stop".into()).spawn(move || {
        // The end is reported by its event.
        if let Err(e) = app.state::<Recorder>().stop_after(&app, MENU) {
            tracing::warn!("stopping from the panel: {e:?}");
        }
    });
    if let Err(e) = stopping {
        tracing::error!("stopping from the panel: {e}");
    }
}

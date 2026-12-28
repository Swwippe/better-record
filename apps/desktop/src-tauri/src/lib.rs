//! Better Record: the desktop app.
//!
//! The web UI (React, `apps/desktop/src`) drives recording, the library and
//! playback through typed commands (`ipc`); the preview is a native child
//! window rendered by `br-render` on the process's single GPU device
//! (`viewport`). The binary only calls [`run`]; the modules are a library so
//! that integration tests can exercise them without a window.

pub mod appearance;
pub mod captions;
mod clips;
pub mod commands;
pub mod countdown;
mod discord;
mod game;
pub mod dto;
pub mod editing;
pub mod error;
pub mod events;
pub mod export;
pub mod ipc;
pub mod library;
#[cfg(target_os = "linux")]
mod linux;
pub mod log;
mod media;
pub mod picture;
pub mod pill;
pub mod preferences;
pub mod privacy;
pub mod project;
pub mod recording;
mod screenshot;
pub mod sharing;
pub mod shortcut;
pub mod sources;
mod taskbar;
pub mod thumbnail;
#[cfg(target_os = "linux")]
mod tray;
pub mod updates;
pub mod viewport;
pub mod webview;
pub mod zooms;

/// Scene changes are written once they pause for this long.
const SAVE_AFTER: std::time::Duration = std::time::Duration::from_millis(400);

/// Brings the window back from wherever it is.
pub(crate) fn show_main_window(app: &tauri::AppHandle) {
    use tauri::Manager;
    if let Some(window) = app.get_webview_window("main") {
        for shown in [window.unminimize(), window.show(), window.set_focus()] {
            if let Err(e) = shown {
                tracing::warn!("showing the window: {e}");
            }
        }
        #[cfg(target_os = "linux")]
        linux::activate(&window);
    }
}

/// Finishes and saves everything, before the app closes.
pub(crate) fn close_down(app: &tauri::AppHandle) {
    use tauri::Manager;
    app.state::<countdown::Countdown>().cancel();
    let recorder = app.state::<recording::Recorder>();
    if recorder.is_recording()
        && let Err(e) = recorder.stop(app)
    {
        tracing::error!("stopping the recording on close: {e}");
    }
    app.state::<captions::Captioner>().cancel();
    app.state::<privacy::Searcher>().cancel();
    app.state::<sharing::Sharer>().cancel();
    app.state::<export::Exporter>().stop();
    if let Err(e) = app.state::<appearance::Saver>().flush() {
        tracing::error!("saving the project on close: {e}");
    }
    app.state::<viewport::Viewport>().shutdown();
}

/// Runs the app until its window closes.
#[allow(
    clippy::exit,
    reason = "the exit code reports a failed start; tauri's context macro exits too"
)]
pub fn run() {
    use tauri::Manager;
    use tauri_specta::Event;

    log::start();
    tracing::info!("Better Record {}", env!("CARGO_PKG_VERSION"));
    #[cfg(target_os = "linux")]
    linux::prepare();
    // Before it is needed: the first recording then starts at once.
    #[cfg(target_os = "linux")]
    std::thread::spawn(|| match br_codec::openh264::library::prepare() {
        Ok(()) | Err(br_codec::CodecError::VideoCodecOff) => {}
        Err(e) => tracing::warn!("{e}"),
    });
    if let Err(e) = br_platform::ensure_dpi_awareness() {
        tracing::warn!("DPI awareness: {e}");
    }

    let ipc = ipc::builder();
    let app = tauri::Builder::default()
        // First: a second launch shows the running app and ends there.
        .plugin(tauri_plugin_single_instance::init(|app, _, _| {
            show_main_window(app);
        }))
        .plugin(tauri_plugin_dialog::init())
        .plugin(tauri_plugin_updater::Builder::new().build())
        .plugin(tauri_plugin_global_shortcut::Builder::new().build())
        .manage(recording::Recorder::default())
        .manage(recording::Background::default())
        .manage(discord::Presence::default())
        .manage(export::Exporter::default())
        .manage(captions::Captioner::default())
        .manage(privacy::Searcher::default())
        .manage(sharing::Sharer::default())
        .manage(countdown::Countdown::default())
        .invoke_handler(ipc.invoke_handler())
        .setup(move |app| {
            ipc.mount_events(app)?;
            let preferences = preferences::Preferences::load(&app.path().app_config_dir()?);
            let config = app
                .config()
                .app
                .windows
                .first()
                .ok_or("the main window is missing from tauri.conf.json")?;
            let window = tauri::WebviewWindowBuilder::from_config(app.handle(), config)?
                .additional_browser_args(&webview::arguments(preferences.get().smooth_animations))
                .build()?;
            // What this run started with: a change applies to the next one.
            taskbar::set_icon(&window);
            app.manage(webview::Gpu(preferences.get().smooth_animations));
            app.manage(preferences);
            #[cfg(target_os = "linux")]
            app.manage(shortcut::desktop::Shared::default());
            shortcut::start(app.handle());
            let viewport = viewport::Viewport::attach(app.handle(), &window)?;
            app.manage(viewport);
            let handle = app.handle().clone();
            app.manage(appearance::Saver::spawn(SAVE_AFTER, move |error| {
                if let Err(e) = (dto::SaveFailed { error }).emit(&handle) {
                    tracing::warn!("could not report a failed save: {e}");
                }
            })?);
            Ok(())
        })
        .on_window_event(|window, event| {
            if window.label() == "main"
                && let tauri::WindowEvent::Focused(focused) = event
                && let Some(window) = window.app_handle().get_webview_window("main")
            {
                webview::set_low_memory(&window, !focused);
            }
            if window.label() == "main"
                && let tauri::WindowEvent::Resized(_) | tauri::WindowEvent::ScaleFactorChanged { .. } = event
                && let Some(viewport) = window.try_state::<viewport::Viewport>()
            {
                viewport.follow();
            }
            // Closing the window while recording finishes the bundle cleanly
            // (bounded, see `RecordingSession::stop`) instead of leaving it
            // to crash recovery.
            if window.label() == "main"
                && let tauri::WindowEvent::CloseRequested { .. } = event
            {
                close_down(window.app_handle());
            }
        })
        .build(tauri::generate_context!());

    match app {
        Ok(app) => app.run(|_, event| {
            // Everything was stopped and saved when the window closed.
            if let tauri::RunEvent::Exit = event {
                tracing::info!("closed");
                #[cfg(windows)]
                br_platform::terminate(0);
            }
        }),
        Err(e) => {
            tracing::error!("application error: {e}");
            std::process::exit(1);
        }
    }
}

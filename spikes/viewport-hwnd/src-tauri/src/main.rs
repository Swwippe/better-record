// Release builds are GUI apps; keep the console in debug for tracing output.
#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

#[cfg(windows)]
mod viewport;

#[cfg(windows)]
fn main() {
    use tauri::Manager;

    tracing_subscriber::fmt()
        .with_env_filter(
            tracing_subscriber::EnvFilter::try_from_default_env()
                .unwrap_or_else(|_| "info,wgpu_core=warn,wgpu_hal=warn".into()),
        )
        .init();

    let result = tauri::Builder::default()
        .setup(|app| {
            let window = app
                .get_webview_window("main")
                .ok_or("main window is missing from tauri.conf.json")?;
            let viewport = viewport::Viewport::attach(app.handle(), window.hwnd()?)?;
            app.manage(viewport);
            Ok(())
        })
        .invoke_handler(tauri::generate_handler![commands::viewport_set_insets, commands::viewport_set_sync_resize])
        .run(tauri::generate_context!());

    if let Err(e) = result {
        tracing::error!("application error: {e}");
        std::process::exit(1);
    }
}

#[cfg(windows)]
mod commands {
    use tauri::{AppHandle, State};

    use crate::viewport::{Insets, Viewport, ViewportError};

    #[tauri::command]
    pub fn viewport_set_insets(app: AppHandle, viewport: State<'_, Viewport>, insets: Insets) -> Result<(), ViewportError> {
        viewport.set_insets(&app, insets)
    }

    #[tauri::command]
    pub fn viewport_set_sync_resize(app: AppHandle, viewport: State<'_, Viewport>, enabled: bool) -> Result<(), ViewportError> {
        viewport.set_sync_resize(&app, enabled)
    }
}

#[cfg(not(windows))]
fn main() {
    eprintln!("viewport-spike targets Windows only (child HWND hosting).");
    std::process::exit(1);
}

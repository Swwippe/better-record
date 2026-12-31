//! What a replay clip is called, and the pop-up saying it was saved.

use std::path::Path;
use std::sync::OnceLock;
use std::sync::atomic::{AtomicU32, Ordering};
use std::time::Duration;

use tauri::{AppHandle, Manager, PhysicalPosition, WebviewUrl, WebviewWindowBuilder};

/// Each pop-up has its own label: closing one takes a moment, and its name is
/// not free until then.
static COUNT: AtomicU32 = AtomicU32::new(0);
static APP: OnceLock<AppHandle> = OnceLock::new();

/// Pops up after each clip from now on.
pub(crate) fn watch(app: &AppHandle) {
    let _ = APP.set(app.clone());
    br_engine::on_clip_saved(saved);
}

/// "Game 2026-12-27 14-05-33", from the window in front.
pub(crate) fn name() -> String {
    let (title, time) = front_window_and_time();
    let kept: String = title
        .chars()
        .filter(|c| c.is_alphanumeric() || " -_.()'".contains(*c))
        .collect();
    let game: String = kept.split_whitespace().collect::<Vec<_>>().join(" ");
    let game: String = game.chars().take(40).collect();
    let game = game.trim_matches([' ', '.', '-']);
    let game = if game.is_empty() { "Clip" } else { game };
    format!("{game} {time}").trim().to_owned()
}

#[cfg(windows)]
fn front_window_and_time() -> (String, String) {
    #[repr(C)]
    #[derive(Default)]
    struct SystemTime {
        year: u16,
        month: u16,
        weekday: u16,
        day: u16,
        hour: u16,
        minute: u16,
        second: u16,
        millisecond: u16,
    }
    #[link(name = "user32")]
    unsafe extern "system" {
        fn GetForegroundWindow() -> isize;
        fn GetWindowTextW(window: isize, text: *mut u16, room: i32) -> i32;
    }
    #[link(name = "kernel32")]
    unsafe extern "system" {
        fn GetLocalTime(time: *mut SystemTime);
    }
    let mut text = [0_u16; 256];
    let mut now = SystemTime::default();
    // SAFETY: takes nothing and only reads which window is in front.
    let window = unsafe { GetForegroundWindow() };
    // SAFETY: `text` has the 256 places said, and a window that is gone or
    // absent is answered with 0.
    let length = unsafe { GetWindowTextW(window, text.as_mut_ptr(), 256) };
    // SAFETY: `now` is the structure the call fills.
    unsafe { GetLocalTime(&raw mut now) };
    let length = usize::try_from(length).unwrap_or(0).min(text.len());
    let time = format!(
        "{:04}-{:02}-{:02} {:02}-{:02}-{:02}",
        now.year, now.month, now.day, now.hour, now.minute, now.second
    );
    (String::from_utf16_lossy(&text[..length]), time)
}

#[cfg(not(windows))]
fn front_window_and_time() -> (String, String) {
    let seconds = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| d.as_secs());
    (String::new(), seconds.to_string())
}

/// Shows the pop-up in the top right corner for a few seconds.
fn saved(path: &Path) {
    let Some(app) = APP.get() else { return };
    let name = path
        .file_stem()
        .map(|s| s.to_string_lossy().into_owned())
        .unwrap_or_default();
    popup_named(app, "⚡ Clip saved", &name);
}

/// The same pop-up for another saved file.
pub(crate) fn popup(app: &AppHandle, title: &str, path: &Path) {
    let name = path
        .file_stem()
        .map(|s| s.to_string_lossy().into_owned())
        .unwrap_or_default();
    popup_named(app, title, &name);
}

fn popup_named(app: &AppHandle, title: &str, name: &str) {
    let number = COUNT.fetch_add(1, Ordering::Relaxed);
    let label = format!("toast-{number}");
    // The one before makes way.
    if let Some(old) = number
        .checked_sub(1)
        .and_then(|n| app.get_webview_window(&format!("toast-{n}")))
    {
        let _ = old.destroy();
    }
    if let Err(e) = show(app, &label, title, name) {
        tracing::warn!("the pop-up could not be shown: {e}");
        return;
    }
    std::thread::sleep(Duration::from_secs(5));
    if let Some(window) = app.get_webview_window(&label) {
        let _ = window.destroy();
    }
}

fn show(app: &AppHandle, label: &str, title: &str, name: &str) -> tauri::Result<()> {
    let script = format!(
        "window.clipTitle = {}; window.clipName = {};",
        serde_json::Value::from(title),
        serde_json::Value::from(name)
    );
    let window = WebviewWindowBuilder::new(app, label, WebviewUrl::App("index.html#toast".into()))
        .additional_browser_args(&crate::webview::arguments(app.state::<crate::webview::Gpu>().0))
        .initialization_script(script)
        .title("Clip saved")
        .inner_size(320.0, 76.0)
        .decorations(false)
        .resizable(false)
        .always_on_top(true)
        .skip_taskbar(true)
        // The game keeps the keyboard and the mouse.
        .focused(false)
        .focusable(false)
        // Not in the next clip.
        .content_protected(true)
        .visible(false)
        .build()?;
    if let Some(screen) = window.primary_monitor()? {
        let width = window.outer_size()?.width.cast_signed();
        let at = screen.position();
        let right = at.x + screen.size().width.cast_signed();
        window.set_position(PhysicalPosition::new(right - width - 24, at.y + 24))?;
    }
    window.show()
}

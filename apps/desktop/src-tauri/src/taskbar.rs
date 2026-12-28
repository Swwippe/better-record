//! The picture on the taskbar button, apart from the app's own icon.

use tauri::WebviewWindow;

/// Gives the window its taskbar picture. Failing leaves the app's icon.
#[cfg(windows)]
pub(crate) fn set_icon(window: &WebviewWindow) {
    const PICTURE: &[u8] = include_bytes!("../icons/taskbar.png");
    #[link(name = "user32")]
    unsafe extern "system" {
        fn CreateIconFromResourceEx(
            bits: *const u8,
            size: u32,
            icon: i32,
            version: u32,
            width: i32,
            height: i32,
            flags: u32,
        ) -> isize;
        fn SendMessageW(window: isize, message: u32, kind: usize, icon: isize) -> isize;
    }
    const SET_ICON: u32 = 0x0080;
    const SMALL: usize = 0;
    const BIG: usize = 1;
    let Ok(handle) = window.hwnd() else { return };
    let size = u32::try_from(PICTURE.len()).unwrap_or(0);
    for (kind, side) in [(SMALL, 32), (BIG, 256)] {
        // SAFETY: `PICTURE` is a whole PNG of the size given, which Windows
        // reads and copies. The version is the one the call requires.
        let icon = unsafe { CreateIconFromResourceEx(PICTURE.as_ptr(), size, 1, 0x0003_0000, side, side, 0) };
        if icon == 0 {
            tracing::warn!("the taskbar picture could not be read");
            return;
        }
        // SAFETY: a window of ours and an icon that lasts as long as the app.
        unsafe { SendMessageW(handle.0 as isize, SET_ICON, kind, icon) };
    }
}

#[cfg(not(windows))]
pub(crate) fn set_icon(_window: &WebviewWindow) {}

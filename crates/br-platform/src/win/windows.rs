use std::path::Path;

use br_core::{DisplayId, PhysicalRect, ScaleFactor, WindowId};
use windows::Win32::Foundation::{HWND, LPARAM, RECT};
use windows::Win32::Graphics::Dwm::{DWMWA_CLOAKED, DWMWA_EXTENDED_FRAME_BOUNDS, DwmGetWindowAttribute};
use windows::Win32::Graphics::Gdi::{
    GetMonitorInfoW, MONITOR_DEFAULTTONULL, MONITORINFO, MONITORINFOEXW, MonitorFromWindow,
};
use windows::Win32::System::Threading::{
    GetCurrentProcessId, OpenProcess, PROCESS_NAME_WIN32, PROCESS_QUERY_LIMITED_INFORMATION, QueryFullProcessImageNameW,
};
use windows::Win32::UI::WindowsAndMessaging::{
    EnumWindows, GW_OWNER, GWL_EXSTYLE, GetShellWindow, GetWindow, GetWindowLongPtrW, GetWindowRect,
    GetWindowTextLengthW, GetWindowTextW, GetWindowThreadProcessId, IsIconic, IsWindowVisible, WS_EX_APPWINDOW,
    WS_EX_TOOLWINDOW,
};
use windows::core::{BOOL, PWSTR};

use super::dpi::ThreadDpiScope;
use super::{OwnedHandle, from_wide, win32};
use crate::{PlatformError, WindowInfo};

pub(crate) fn list() -> Result<Vec<WindowInfo>, PlatformError> {
    let _dpi = ThreadDpiScope::per_monitor_v2();

    let mut handles: Vec<HWND> = Vec::new();
    // SAFETY: the callback only pushes into `handles`, which outlives the call.
    unsafe { EnumWindows(Some(collect_window), LPARAM(&raw mut handles as isize)) }.map_err(win32("EnumWindows"))?;

    // SAFETY: no preconditions.
    let own_pid = unsafe { GetCurrentProcessId() };
    // SAFETY: no preconditions; null when no shell is running.
    let shell = unsafe { GetShellWindow() };

    // Windows can close at any point during this loop: every query below
    // tolerates a stale handle by skipping the window.
    Ok(handles
        .into_iter()
        .filter(|&h| h != shell)
        .filter_map(|h| describe(h, own_pid))
        .collect())
}

unsafe extern "system" fn collect_window(hwnd: HWND, data: LPARAM) -> BOOL {
    // SAFETY: `data` is the `&mut Vec<HWND>` passed by `list`, valid for the whole enumeration.
    let handles = unsafe { &mut *(data.0 as *mut Vec<HWND>) };
    handles.push(hwnd);
    true.into()
}

fn describe(hwnd: HWND, own_pid: u32) -> Option<WindowInfo> {
    // SAFETY: any HWND value is accepted; a stale one returns false.
    if !unsafe { IsWindowVisible(hwnd) }.as_bool() || is_cloaked(hwnd) {
        return None;
    }

    // Same rule as the taskbar: tool windows and owned windows are hidden unless
    // they explicitly opt in with WS_EX_APPWINDOW.
    // SAFETY: reading a window long has no preconditions.
    let raw_ex_style = unsafe { GetWindowLongPtrW(hwnd, GWL_EXSTYLE) };
    #[expect(
        clippy::cast_sign_loss,
        clippy::cast_possible_truncation,
        reason = "style flags are the low 32 bits"
    )]
    let ex_style = raw_ex_style as u32;
    // SAFETY: as above; an error means "no owner".
    let owned = unsafe { GetWindow(hwnd, GW_OWNER) }.is_ok_and(|o| !o.is_invalid());
    let is_tool = ex_style & WS_EX_TOOLWINDOW.0 != 0;
    if (is_tool || owned) && ex_style & WS_EX_APPWINDOW.0 == 0 {
        return None;
    }

    let mut process_id = 0u32;
    // SAFETY: `process_id` is a valid, writable u32.
    if unsafe { GetWindowThreadProcessId(hwnd, Some(&mut process_id)) } == 0 || process_id == own_pid {
        return None;
    }

    let title = window_title(hwnd)?;
    // SAFETY: any HWND value is accepted.
    let is_minimized = unsafe { IsIconic(hwnd) }.as_bool();
    // A minimized window is parked off-screen as a small placeholder: report no geometry.
    let bounds = if is_minimized {
        None
    } else {
        Some(frame_bounds(hwnd).filter(|b| !b.is_empty())?)
    };

    Some(WindowInfo {
        id: WindowId::from_raw(hwnd.0 as usize as u64),
        title,
        process_id,
        executable: executable_name(process_id),
        bounds,
        // For a minimized window this is the display it will be restored to.
        display: display_of(hwnd),
        is_minimized,
    })
}

/// Visible frame and DPI scale of a window, or `None` if it is gone or
/// minimized (no on-screen geometry).
pub fn window_geometry(id: WindowId) -> Option<(PhysicalRect, ScaleFactor)> {
    let _dpi = ThreadDpiScope::per_monitor_v2();
    let hwnd = HWND(id.as_raw() as usize as *mut _);
    // SAFETY: any HWND value is accepted; stale handles return false.
    if !unsafe { windows::Win32::UI::WindowsAndMessaging::IsWindow(Some(hwnd)) }.as_bool()
        // SAFETY: as above.
        || unsafe { IsIconic(hwnd) }.as_bool()
    {
        return None;
    }
    let bounds = frame_bounds(hwnd).filter(|b| !b.is_empty())?;
    // SAFETY: as above; 0 for an invalid window.
    let dpi = unsafe { windows::Win32::UI::HiDpi::GetDpiForWindow(hwnd) };
    Some((bounds, ScaleFactor::from_dpi(dpi).unwrap_or(ScaleFactor::IDENTITY)))
}

/// Hidden by DWM although `WS_VISIBLE`: on another virtual desktop, or a suspended UWP app.
fn is_cloaked(hwnd: HWND) -> bool {
    let mut cloaked = 0u32;
    // SAFETY: DWMWA_CLOAKED writes a u32 (DWORD); the size passed matches.
    let ok = unsafe { DwmGetWindowAttribute(hwnd, DWMWA_CLOAKED, (&raw mut cloaked).cast(), size_of::<u32>() as u32) }
        .is_ok();
    ok && cloaked != 0
}

fn window_title(hwnd: HWND) -> Option<String> {
    // SAFETY: any HWND value is accepted.
    let len = usize::try_from(unsafe { GetWindowTextLengthW(hwnd) })
        .ok()
        .filter(|&l| l > 0)?;
    let mut buf = vec![0u16; len + 1];
    // SAFETY: the slice length is passed as the buffer capacity.
    let copied = usize::try_from(unsafe { GetWindowTextW(hwnd, &mut buf) }).ok()?;
    let title = from_wide(&buf[..copied.min(buf.len())]);
    (!title.trim().is_empty()).then_some(title)
}

/// The visible frame. `GetWindowRect` includes the invisible resize borders
/// (about 7 px at 100 %) that Windows 10 and 11 add around top-level windows.
fn frame_bounds(hwnd: HWND) -> Option<PhysicalRect> {
    let mut r = RECT::default();
    // SAFETY: DWMWA_EXTENDED_FRAME_BOUNDS writes a RECT; the size passed matches.
    let dwm = unsafe {
        DwmGetWindowAttribute(
            hwnd,
            DWMWA_EXTENDED_FRAME_BOUNDS,
            (&raw mut r).cast(),
            size_of::<RECT>() as u32,
        )
    };
    if dwm.is_err() {
        // SAFETY: `r` is a valid, writable RECT.
        unsafe { GetWindowRect(hwnd, &mut r) }.ok()?;
    }
    PhysicalRect::from_ltrb(r.left, r.top, r.right, r.bottom)
}

fn executable_name(process_id: u32) -> Option<String> {
    // SAFETY: no preconditions; fails for protected and some elevated processes.
    let process = OwnedHandle(unsafe { OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, false, process_id) }.ok()?);
    // Long-path aware: the image path may exceed MAX_PATH.
    let mut buf = vec![0u16; 32_768];
    let mut len = u32::try_from(buf.len()).ok()?;
    // SAFETY: `buf` holds `len` u16s and `len` is updated to the number written.
    unsafe { QueryFullProcessImageNameW(process.0, PROCESS_NAME_WIN32, PWSTR(buf.as_mut_ptr()), &mut len) }.ok()?;
    let path = String::from_utf16_lossy(buf.get(..len as usize)?);
    Path::new(&path).file_name().map(|n| n.to_string_lossy().into_owned())
}

fn display_of(hwnd: HWND) -> Option<DisplayId> {
    // SAFETY: any HWND value is accepted; returns null for a stale handle.
    let monitor = unsafe { MonitorFromWindow(hwnd, MONITOR_DEFAULTTONULL) };
    if monitor.is_invalid() {
        return None;
    }
    let mut info = MONITORINFOEXW::default();
    info.monitorInfo.cbSize = size_of::<MONITORINFOEXW>() as u32;
    // SAFETY: `info` is a MONITORINFOEXW whose cbSize tells the OS it may write the extended fields.
    unsafe { GetMonitorInfoW(monitor, (&raw mut info).cast::<MONITORINFO>()) }
        .as_bool()
        .then(|| DisplayId::new(from_wide(&info.szDevice)))
}

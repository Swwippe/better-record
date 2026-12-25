//! Small still pictures of a display or a window, for the source picker.
//! Taken with GDI: nothing stays allocated between two of them, and no
//! capture session (with its yellow border) is opened.

use br_core::{DisplayId, PhysicalRect, WindowId};
use windows::Win32::Foundation::{E_FAIL, HWND, RECT};
use windows::Win32::Graphics::Gdi::{
    BI_RGB, BITMAPINFO, BITMAPINFOHEADER, CreateCompatibleBitmap, CreateCompatibleDC, CreateDIBSection, DIB_RGB_COLORS,
    DeleteDC, DeleteObject, GdiFlush, GetDC, HALFTONE, HBITMAP, HDC, ReleaseDC, SRCCOPY, SelectObject,
    SetStretchBltMode, StretchBlt,
};
use windows::Win32::Storage::Xps::{PRINT_WINDOW_FLAGS, PrintWindow};
use windows::Win32::UI::WindowsAndMessaging::{GetWindowRect, IsHungAppWindow};

use super::displays::display_geometry;
use super::dpi::ThreadDpiScope;
use super::win32;
use super::windows::window_geometry;
use crate::{PlatformError, Preview};

/// Also draws what the window shows with the GPU (`PW_RENDERFULLCONTENT`).
const RENDER_FULL_CONTENT: PRINT_WINDOW_FLAGS = PRINT_WINDOW_FLAGS(2);

pub(crate) fn display(id: &DisplayId, max_width: u32) -> Result<Preview, PlatformError> {
    let _dpi = ThreadDpiScope::per_monitor_v2();
    let (bounds, _) = display_geometry(id).ok_or_else(|| PlatformError::DisplayNotFound(id.clone()))?;
    let screen = ScreenDc::get()?;
    shrink(&screen, screen.0, bounds, max_width)
}

pub(crate) fn window(id: WindowId, max_width: u32) -> Result<Preview, PlatformError> {
    let _dpi = ThreadDpiScope::per_monitor_v2();
    let hwnd = HWND(id.as_raw() as usize as *mut _);
    let (frame, _) = window_geometry(id).ok_or(PlatformError::WindowNotFound(id))?;
    // A window that no longer answers would block the call below.
    // SAFETY: any HWND value is accepted.
    if unsafe { IsHungAppWindow(hwnd) }.as_bool() {
        return Err(PlatformError::WindowNotFound(id));
    }
    let mut outer = RECT::default();
    // SAFETY: a valid out pointer; a stale handle is an error.
    unsafe { GetWindowRect(hwnd, &raw mut outer) }.map_err(win32("GetWindowRect"))?;
    let screen = ScreenDc::get()?;
    let (w, h) = (outer.right - outer.left, outer.bottom - outer.top);
    // SAFETY: a valid device context; the size is checked by GDI.
    let bitmap = unsafe { CreateCompatibleBitmap(screen.0, w, h) };
    let whole = Surface::new(&screen, bitmap, "CreateCompatibleBitmap")?;
    // SAFETY: a valid window and device context.
    if !unsafe { PrintWindow(hwnd, whole.dc, RENDER_FULL_CONTENT) }.as_bool() {
        return Err(last_error("PrintWindow"));
    }
    // Without the invisible borders used to resize the window.
    let visible = PhysicalRect {
        x: frame.x - outer.left,
        y: frame.y - outer.top,
        ..frame
    };
    shrink(&screen, whole.dc, visible, max_width)
}

/// `area` of `source`, at most `max_width` pixels wide.
fn shrink(screen: &ScreenDc, source: HDC, area: PhysicalRect, max_width: u32) -> Result<Preview, PlatformError> {
    let width = area.width.min(max_width).max(1);
    let height = u32::try_from(u64::from(area.height) * u64::from(width) / u64::from(area.width.max(1)))
        .unwrap_or(1)
        .max(1);
    let size = |v: u32| i32::try_from(v).map_err(|_| last_error("the size of a preview"));
    let (w, h) = (size(width)?, size(height)?);
    let info = BITMAPINFO {
        bmiHeader: BITMAPINFOHEADER {
            biSize: size_of::<BITMAPINFOHEADER>() as u32,
            biWidth: w,
            // Negative: the first row is the top one.
            biHeight: -h,
            biPlanes: 1,
            biBitCount: 32,
            biCompression: BI_RGB.0,
            ..BITMAPINFOHEADER::default()
        },
        ..BITMAPINFO::default()
    };
    let mut bits = std::ptr::null_mut();
    // SAFETY: the header describes a 32-bit bitmap; `bits` receives its pixels.
    let bitmap = unsafe { CreateDIBSection(Some(screen.0), &raw const info, DIB_RGB_COLORS, &raw mut bits, None, 0) }
        .map_err(win32("CreateDIBSection"))?;
    let small = Surface::new(screen, bitmap, "CreateDIBSection")?;
    // SAFETY: a valid device context. HALFTONE averages the pixels.
    unsafe { SetStretchBltMode(small.dc, HALFTONE) };
    let (from_w, from_h) = (size(area.width)?, size(area.height)?);
    // SAFETY: two valid device contexts.
    let copied = unsafe {
        StretchBlt(
            small.dc,
            0,
            0,
            w,
            h,
            Some(source),
            area.x,
            area.y,
            from_w,
            from_h,
            SRCCOPY,
        )
    };
    if !copied.as_bool() {
        return Err(last_error("StretchBlt"));
    }
    // GDI batches its calls: the pixels are only there after this one.
    // SAFETY: no argument.
    let _ = unsafe { GdiFlush() };
    let len = width as usize * height as usize * 4;
    // SAFETY: a 32-bit bitmap of `width` × `height` holds `len` bytes; it
    // lives until `small` is dropped, and nothing draws in it any more.
    let mut rgba = unsafe { std::slice::from_raw_parts(bits.cast::<u8>(), len) }.to_vec();
    for pixel in rgba.chunks_exact_mut(4) {
        pixel.swap(0, 2);
        pixel[3] = u8::MAX;
    }
    Ok(Preview { width, height, rgba })
}

fn last_error(operation: &'static str) -> PlatformError {
    let last = windows::core::Error::from_thread();
    let source = if last.code().is_ok() { E_FAIL.into() } else { last };
    PlatformError::Win32 { operation, source }
}

/// The device context of the whole desktop.
struct ScreenDc(HDC);

impl ScreenDc {
    fn get() -> Result<Self, PlatformError> {
        // SAFETY: no window means the desktop.
        let dc = unsafe { GetDC(None) };
        if dc.is_invalid() {
            Err(last_error("GetDC"))
        } else {
            Ok(Self(dc))
        }
    }
}

impl Drop for ScreenDc {
    fn drop(&mut self) {
        // SAFETY: obtained by `GetDC(None)` on this thread, released once.
        unsafe { ReleaseDC(None, self.0) };
    }
}

/// A bitmap and the device context that draws in it.
struct Surface {
    dc: HDC,
    bitmap: HBITMAP,
}

impl Surface {
    /// Takes `bitmap`, made by `operation`.
    fn new(screen: &ScreenDc, bitmap: HBITMAP, operation: &'static str) -> Result<Self, PlatformError> {
        if bitmap.is_invalid() {
            return Err(last_error(operation));
        }
        // SAFETY: a valid device context.
        let dc = unsafe { CreateCompatibleDC(Some(screen.0)) };
        let surface = Self { dc, bitmap };
        if dc.is_invalid() {
            return Err(last_error("CreateCompatibleDC"));
        }
        // SAFETY: both were just made and are used nowhere else.
        unsafe { SelectObject(dc, bitmap.into()) };
        Ok(surface)
    }
}

impl Drop for Surface {
    fn drop(&mut self) {
        // The context first: a bitmap cannot be deleted while selected.
        // SAFETY: owned by this value (an invalid one is refused).
        let _ = unsafe { DeleteDC(self.dc) };
        // SAFETY: as above.
        let _ = unsafe { DeleteObject(self.bitmap.into()) };
    }
}

#[cfg(test)]
mod tests {
    use std::time::{Duration, Instant};

    use windows::Win32::Graphics::Gdi::UpdateWindow;
    use windows::Win32::UI::WindowsAndMessaging::{
        CreateWindowExW, DestroyWindow, WINDOW_EX_STYLE, WINDOW_STYLE, WS_POPUP, WS_VISIBLE,
    };
    use windows::core::w;

    use super::*;

    /// `SS_WHITERECT`: a static control that is only a white rectangle.
    const WHITE: WINDOW_STYLE = WINDOW_STYLE(6);

    #[test]
    fn a_window_is_pictured_small_and_whole() {
        let _dpi = ThreadDpiScope::per_monitor_v2();
        // SAFETY: a system class, no parent, no parameter.
        let hwnd = unsafe {
            CreateWindowExW(
                WINDOW_EX_STYLE::default(),
                w!("STATIC"),
                w!("br preview test"),
                WS_POPUP | WS_VISIBLE | WHITE,
                40,
                40,
                400,
                200,
                None,
                None,
                None,
                None,
            )
        }
        .unwrap();
        let id = WindowId::from_raw(hwnd.0 as usize as u64);
        // SAFETY: made above, on this thread: draws it now.
        assert!(unsafe { UpdateWindow(hwnd) }.as_bool());
        // The desktop shows what was drawn from its next image on.
        let deadline = Instant::now() + Duration::from_secs(5);
        let small = loop {
            let small = window(id, 100).unwrap();
            if small.rgba.iter().all(|&v| v == 255) {
                break small;
            }
            assert!(Instant::now() < deadline, "not a white picture");
            std::thread::sleep(Duration::from_millis(20));
        };
        assert_eq!((small.width, small.height, small.rgba.len()), (100, 50, 100 * 50 * 4));
        // Never enlarged.
        assert_eq!(window(id, 4000).unwrap().width, 400);
        // SAFETY: made above, on this thread.
        unsafe { DestroyWindow(hwnd) }.unwrap();
        assert!(matches!(window(id, 100), Err(PlatformError::WindowNotFound(_))));
    }

    #[test]
    fn a_display_is_pictured_in_its_own_shape() {
        let Some(first) = crate::list_displays().unwrap().into_iter().next() else {
            return;
        };
        let small = display(&first.id, 64).unwrap();
        assert_eq!(small.width, 64);
        assert_eq!(small.height, 64 * first.bounds.height / first.bounds.width);
        assert!(matches!(
            display(&DisplayId::new("no such display"), 64),
            Err(PlatformError::DisplayNotFound(_))
        ));
    }
}

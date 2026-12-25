//! The lines are in a layered window over the display, which mouse and
//! captures go through.

use windows::Win32::Foundation::{HWND, POINT, RECT, SIZE};
use windows::Win32::Graphics::Gdi::{
    AC_SRC_ALPHA, AC_SRC_OVER, BI_RGB, BITMAPINFO, BITMAPINFOHEADER, BLENDFUNCTION, CreateCompatibleDC,
    CreateDIBSection, DIB_RGB_COLORS, DeleteDC, DeleteObject, HBITMAP, HDC, HGDIOBJ, SelectObject,
};
use windows::Win32::UI::WindowsAndMessaging::{
    CreateWindowExW, DestroyWindow, DispatchMessageW, MSG, PM_REMOVE, PeekMessageW, SW_SHOWNOACTIVATE,
    SetWindowDisplayAffinity, ShowWindow, ULW_ALPHA, UPDATELAYEREDWINDOWINFO, UpdateLayeredWindowIndirect,
    WDA_EXCLUDEFROMCAPTURE, WS_EX_LAYERED, WS_EX_NOACTIVATE, WS_EX_TOOLWINDOW, WS_EX_TOPMOST, WS_EX_TRANSPARENT,
    WS_POPUP,
};
use windows::core::w;

use br_core::{PhysicalPoint, PhysicalRect};

use crate::PlatformError;
use crate::ink::{Canvas, InkStyle, inside};
use crate::win::win32;

/// A transparent window over one display.
pub(crate) struct Board {
    window: HWND,
    context: HDC,
    bitmap: HBITMAP,
    before: HGDIOBJ,
    /// The bitmap's: premultiplied BGRA rows.
    pixels: *mut u32,
    /// How many there are.
    count: usize,
    area: PhysicalRect,
    color: [u8; 3],
    radius: f32,
    /// What changed since it was last shown.
    changed: Option<RECT>,
    faded: bool,
}

impl Canvas for Board {
    fn over(x: i32, y: i32, style: InkStyle) -> Result<Self, PlatformError> {
        let _ = crate::ensure_dpi_awareness();
        let displays = crate::list_displays()?;
        let holds = |r: &PhysicalRect| inside(r, x, y);
        let area = displays
            .iter()
            .map(|d| d.bounds)
            .find(holds)
            .ok_or(PlatformError::Unsupported("the pointer is on no display"))?;
        let (width, height) = (area.width.cast_signed(), area.height.cast_signed());
        let info = BITMAPINFO {
            bmiHeader: BITMAPINFOHEADER {
                biSize: size_of::<BITMAPINFOHEADER>() as u32,
                biWidth: width,
                // Negative: the first row is the top one.
                biHeight: -height,
                biPlanes: 1,
                biBitCount: 32,
                biCompression: BI_RGB.0,
                ..Default::default()
            },
            ..Default::default()
        };
        // SAFETY: a window of a system class, which needs no procedure of ours.
        let window = unsafe {
            CreateWindowExW(
                WS_EX_LAYERED | WS_EX_TRANSPARENT | WS_EX_TOPMOST | WS_EX_TOOLWINDOW | WS_EX_NOACTIVATE,
                w!("STATIC"),
                w!("Better Record ink"),
                WS_POPUP,
                area.x,
                area.y,
                width,
                height,
                None,
                None,
                None,
                None,
            )
        }
        .map_err(win32("CreateWindowExW"))?;
        // From here on, dropping it closes everything.
        let mut board = Self {
            window,
            // SAFETY: plain call, for a context like the screen's.
            context: unsafe { CreateCompatibleDC(None) },
            bitmap: HBITMAP::default(),
            before: HGDIOBJ::default(),
            pixels: std::ptr::null_mut(),
            count: area.width as usize * area.height as usize,
            area,
            color: style.color,
            radius: (style.width / 2.0 * crate::win::displays::scale_at(PhysicalPoint::new(x, y)).get()) as f32,
            changed: None,
            faded: false,
        };
        // SAFETY: the window is ours. Without this, it would be recorded.
        unsafe { SetWindowDisplayAffinity(window, WDA_EXCLUDEFROMCAPTURE) }
            .map_err(win32("SetWindowDisplayAffinity"))?;
        let mut pixels = std::ptr::null_mut();
        // SAFETY: `info` describes a 32-bit bitmap; `pixels` receives its memory.
        board.bitmap = unsafe { CreateDIBSection(None, &info, DIB_RGB_COLORS, &mut pixels, None, 0) }
            .map_err(win32("CreateDIBSection"))?;
        board.pixels = pixels.cast();
        // SAFETY: both are ours and of the same kind.
        board.before = unsafe { SelectObject(board.context, board.bitmap.into()) };
        board.changed = Some(RECT {
            left: 0,
            top: 0,
            right: width,
            bottom: height,
        });
        board.show(1.0)?;
        // SAFETY: the window is ours.
        let _ = unsafe { ShowWindow(window, SW_SHOWNOACTIVATE) };
        Ok(board)
    }

    fn holds(&self, x: i32, y: i32) -> bool {
        inside(&self.area, x, y)
    }

    fn is_fading(&self) -> bool {
        self.faded
    }

    /// What is outside the display is left out.
    fn line(&mut self, from: (i32, i32), to: (i32, i32)) {
        let place = |p: (i32, i32)| ((p.0 - self.area.x) as f32 + 0.5, (p.1 - self.area.y) as f32 + 0.5);
        let (a, b) = (place(from), place(to));
        let reach = self.radius + 1.0;
        let (width, height) = (self.area.width.cast_signed(), self.area.height.cast_signed());
        let rect = RECT {
            left: ((a.0.min(b.0) - reach).floor() as i32).clamp(0, width),
            top: ((a.1.min(b.1) - reach).floor() as i32).clamp(0, height),
            right: ((a.0.max(b.0) + reach).ceil() as i32).clamp(0, width),
            bottom: ((a.1.max(b.1) + reach).ceil() as i32).clamp(0, height),
        };
        if rect.left >= rect.right || rect.top >= rect.bottom || self.pixels.is_null() {
            return;
        }
        // SAFETY: the bitmap has `count` pixels of 32 bits, lives as long as
        // `self`, and only this thread uses it.
        let pixels = unsafe { std::slice::from_raw_parts_mut(self.pixels, self.count) };
        let along = (b.0 - a.0, b.1 - a.1);
        let long = (along.0 * along.0 + along.1 * along.1).max(1e-6);
        for y in rect.top..rect.bottom {
            for x in rect.left..rect.right {
                let p = (x as f32 + 0.5 - a.0, y as f32 + 0.5 - a.1);
                let part = ((p.0 * along.0 + p.1 * along.1) / long).clamp(0.0, 1.0);
                let far = (p.0 - along.0 * part).hypot(p.1 - along.1 * part);
                #[expect(clippy::cast_sign_loss, reason = "0 to 255, and places inside the display")]
                let (alpha, at) = (
                    ((0.5 - (far - self.radius)).clamp(0.0, 1.0) * 255.0) as u32,
                    (y * width + x) as usize,
                );
                let Some(pixel) = pixels.get_mut(at) else { continue };
                // The lines never get darker where they cross.
                if alpha > *pixel >> 24 {
                    let [r, g, b] = self.color.map(|c| u32::from(c) * alpha / 255);
                    *pixel = alpha << 24 | r << 16 | g << 8 | b;
                }
            }
        }
        let all = self.changed.unwrap_or(rect);
        self.changed = Some(RECT {
            left: all.left.min(rect.left),
            top: all.top.min(rect.top),
            right: all.right.max(rect.right),
            bottom: all.bottom.max(rect.bottom),
        });
    }

    fn show(&mut self, opacity: f64) -> Result<(), PlatformError> {
        let mut msg = MSG::default();
        // SAFETY: the messages of this thread's window, which Windows expects
        // to be taken.
        while unsafe { PeekMessageW(&mut msg, None, 0, 0, PM_REMOVE) }.as_bool() {
            // SAFETY: as above.
            unsafe { DispatchMessageW(&msg) };
        }
        let fading = opacity < 1.0;
        if self.changed.is_none() && !fading && !self.faded {
            return Ok(());
        }
        self.faded = fading;
        let blend = BLENDFUNCTION {
            BlendOp: AC_SRC_OVER as u8,
            #[expect(clippy::cast_sign_loss, reason = "0 to 255")]
            SourceConstantAlpha: (opacity.clamp(0.0, 1.0) * 255.0) as u8,
            AlphaFormat: AC_SRC_ALPHA as u8,
            ..Default::default()
        };
        let changed = self.changed.take().unwrap_or_default();
        let size = SIZE {
            cx: self.area.width.cast_signed(),
            cy: self.area.height.cast_signed(),
        };
        let start = POINT::default();
        let update = UPDATELAYEREDWINDOWINFO {
            cbSize: size_of::<UPDATELAYEREDWINDOWINFO>() as u32,
            psize: &raw const size,
            hdcSrc: self.context,
            pptSrc: &raw const start,
            pblend: &raw const blend,
            dwFlags: ULW_ALPHA,
            prcDirty: &raw const changed,
            ..Default::default()
        };
        // SAFETY: everything `update` points to outlives the call.
        unsafe { UpdateLayeredWindowIndirect(self.window, &raw const update) }
            .ok()
            .map_err(win32("UpdateLayeredWindowIndirect"))
    }
}

impl Drop for Board {
    fn drop(&mut self) {
        // SAFETY: the window is ours, made by this thread and closed once.
        let _ = unsafe { DestroyWindow(self.window) };
        if !self.before.is_invalid() {
            // SAFETY: the bitmap that came with the context goes back in it.
            unsafe { SelectObject(self.context, self.before) };
        }
        if !self.bitmap.is_invalid() {
            // SAFETY: ours, no longer in the context, deleted once.
            let _ = unsafe { DeleteObject(self.bitmap.into()) };
        }
        // SAFETY: ours, deleted once.
        let _ = unsafe { DeleteDC(self.context) };
    }
}

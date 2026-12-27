//! A picture of the screen being looked at, saved as a PNG.

use std::path::PathBuf;

use tauri::{AppHandle, Manager};

/// Takes it, on its own thread: writing a large picture takes a moment.
pub(crate) fn take(app: &AppHandle) {
    let app = app.clone();
    let spawned = std::thread::Builder::new()
        .name("screenshot".into())
        .spawn(move || match save(&app) {
            Ok(path) => {
                tracing::info!("screenshot saved: {}", path.display());
                br_engine::play_chime();
                crate::clips::popup(&app, "📸 Screenshot saved", &path);
            }
            Err(e) => tracing::warn!("no screenshot: {e}"),
        });
    if let Err(e) = spawned {
        tracing::warn!("no screenshot: {e}");
    }
}

fn save(app: &AppHandle) -> Result<PathBuf, String> {
    // Named before the picture, while the window looked at is still in front.
    let name = crate::clips::name();
    let (width, height, pixels) = grab()?;
    let pictures = app.path().picture_dir().map_err(|e| e.to_string())?;
    let folder = pictures.join("Better Record").join("Screenshots");
    std::fs::create_dir_all(&folder).map_err(|e| e.to_string())?;
    let mut path = folder.join(format!("{name}.png"));
    let mut again = 2;
    while path.exists() {
        path = folder.join(format!("{name} ({again}).png"));
        again += 1;
    }
    let file = std::io::BufWriter::new(std::fs::File::create(&path).map_err(|e| e.to_string())?);
    let mut encoder = png::Encoder::new(file, width, height);
    encoder.set_color(png::ColorType::Rgb);
    encoder.set_depth(png::BitDepth::Eight);
    let mut writer = encoder.write_header().map_err(|e| e.to_string())?;
    writer.write_image_data(&pixels).map_err(|e| e.to_string())?;
    writer.finish().map_err(|e| e.to_string())?;
    Ok(path)
}

/// The monitor of the window in front: its width, height and RGB pixels.
#[cfg(windows)]
fn grab() -> Result<(u32, u32, Vec<u8>), String> {
    #[repr(C)]
    #[derive(Default)]
    struct Rect {
        left: i32,
        top: i32,
        right: i32,
        bottom: i32,
    }
    #[repr(C)]
    #[derive(Default)]
    struct MonitorInfo {
        size: u32,
        monitor: Rect,
        work: Rect,
        flags: u32,
    }
    #[repr(C)]
    #[derive(Default)]
    struct Header {
        size: u32,
        width: i32,
        height: i32,
        planes: u16,
        bits: u16,
        compression: u32,
        image_size: u32,
        x_per_metre: i32,
        y_per_metre: i32,
        colours_used: u32,
        colours_important: u32,
    }
    #[link(name = "user32")]
    unsafe extern "system" {
        fn GetForegroundWindow() -> isize;
        fn MonitorFromWindow(window: isize, flags: u32) -> isize;
        fn GetMonitorInfoW(monitor: isize, info: *mut MonitorInfo) -> i32;
        fn GetDC(window: isize) -> isize;
        fn ReleaseDC(window: isize, dc: isize) -> i32;
    }
    #[link(name = "gdi32")]
    unsafe extern "system" {
        fn CreateCompatibleDC(dc: isize) -> isize;
        fn CreateCompatibleBitmap(dc: isize, width: i32, height: i32) -> isize;
        fn SelectObject(dc: isize, object: isize) -> isize;
        fn BitBlt(to: isize, x: i32, y: i32, w: i32, h: i32, from: isize, fx: i32, fy: i32, op: u32) -> i32;
        fn GetDIBits(
            dc: isize,
            bitmap: isize,
            start: u32,
            lines: u32,
            bits: *mut u8,
            info: *mut Header,
            usage: u32,
        ) -> i32;
        fn DeleteObject(object: isize) -> i32;
        fn DeleteDC(dc: isize) -> i32;
    }
    /// The nearest monitor, when the window is on none.
    const NEAREST: u32 = 2;
    /// A plain copy that includes overlaid windows.
    const COPY: u32 = 0x00CC_0020 | 0x4000_0000;

    let mut info = MonitorInfo {
        size: 40,
        ..MonitorInfo::default()
    };
    // SAFETY: takes nothing and only reads which window is in front.
    let window = unsafe { GetForegroundWindow() };
    // SAFETY: any window, or none, is accepted.
    let monitor = unsafe { MonitorFromWindow(window, NEAREST) };
    // SAFETY: `info` is the 40-byte structure it says it is.
    if unsafe { GetMonitorInfoW(monitor, &raw mut info) } == 0 {
        return Err("the screen could not be found".into());
    }
    let (width, height) = (
        info.monitor.right - info.monitor.left,
        info.monitor.bottom - info.monitor.top,
    );
    let size = usize::try_from(i64::from(width) * i64::from(height) * 4).map_err(|e| e.to_string())?;
    // Four bytes a pixel, the first line at the top (a negative height).
    let mut header = Header {
        size: 40,
        width,
        height: -height,
        planes: 1,
        bits: 32,
        ..Header::default()
    };
    let mut bgra = vec![0_u8; size];
    // SAFETY: the drawing context of the whole desktop, released below.
    let screen = unsafe { GetDC(0) };
    // SAFETY: a context like the screen's, deleted below.
    let memory = unsafe { CreateCompatibleDC(screen) };
    // SAFETY: a bitmap of the monitor's size, deleted below.
    let bitmap = unsafe { CreateCompatibleBitmap(screen, width, height) };
    // SAFETY: both were just made; a failed one makes the calls below fail.
    let before = unsafe { SelectObject(memory, bitmap) };
    // SAFETY: copies only within the two contexts.
    let copied = unsafe {
        BitBlt(
            memory,
            0,
            0,
            width,
            height,
            screen,
            info.monitor.left,
            info.monitor.top,
            COPY,
        )
    };
    // SAFETY: the bitmap must not be selected while its bits are read.
    unsafe { SelectObject(memory, before) };
    // SAFETY: `bgra` holds `height` lines of `width` four-byte pixels, which is
    // what `header` asks for.
    let lines = unsafe {
        GetDIBits(
            screen,
            bitmap,
            0,
            height.unsigned_abs(),
            bgra.as_mut_ptr(),
            &raw mut header,
            0,
        )
    };
    // SAFETY: made above and no longer used.
    unsafe { DeleteObject(bitmap) };
    // SAFETY: made above and no longer used.
    unsafe { DeleteDC(memory) };
    // SAFETY: the context taken with `GetDC(0)`.
    unsafe { ReleaseDC(0, screen) };
    if copied == 0 || lines == 0 {
        return Err("the screen could not be copied".into());
    }
    let rgb = bgra.chunks_exact(4).flat_map(|p| [p[2], p[1], p[0]]).collect();
    Ok((width.unsigned_abs(), height.unsigned_abs(), rgb))
}

#[cfg(not(windows))]
fn grab() -> Result<(u32, u32, Vec<u8>), String> {
    Err("screenshots are only taken on Windows".into())
}

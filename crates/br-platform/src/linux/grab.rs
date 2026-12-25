//! Pixels of the X server, through shared memory when it can.

use std::os::fd::AsRawFd;

use br_core::{PhysicalRect, PhysicalSize};
use x11rb::connection::{Connection, RequestConnection as _};
use x11rb::protocol::shm::{self, ConnectionExt as _};
use x11rb::protocol::xproto::{ConnectionExt as _, Drawable, ImageFormat};

use super::{Desktop, failed};
use crate::{PlatformError, Preview};

const ALL_PLANES: u32 = !0;

/// Memory that the X server writes pictures into.
struct Segment {
    id: shm::Seg,
    address: *mut libc::c_void,
    len: usize,
}

// SAFETY: the mapping belongs to this value alone and can be used, and
// released, from any thread.
unsafe impl Send for Segment {}

impl Segment {
    fn new(desktop: &Desktop, len: usize) -> Result<Self, PlatformError> {
        let connection = desktop.connection();
        let id = connection
            .generate_id()
            .map_err(failed("allocating a shared memory id"))?;
        let size = u32::try_from(len).map_err(failed("sizing the shared memory"))?;
        let reply = connection
            .shm_create_segment(id, size, false)
            .map_err(failed("Shm::CreateSegment"))?
            .reply()
            .map_err(failed("Shm::CreateSegment"))?;
        // SAFETY: a new shared mapping of the `len` bytes the server made;
        // the file can be closed once mapped.
        let address = unsafe {
            libc::mmap(
                std::ptr::null_mut(),
                len,
                libc::PROT_READ,
                libc::MAP_SHARED,
                reply.shm_fd.as_raw_fd(),
                0,
            )
        };
        if address == libc::MAP_FAILED {
            let error = std::io::Error::last_os_error();
            // The server forgets it with the connection otherwise.
            let _ = connection.shm_detach(id);
            return Err(failed("mapping the shared memory")(error));
        }
        Ok(Self { id, address, len })
    }

    fn bytes(&self) -> &[u8] {
        // SAFETY: `len` readable bytes until `drop`. The server writes them
        // only during a request, whose reply is waited for before reading.
        unsafe { std::slice::from_raw_parts(self.address.cast::<u8>(), self.len) }
    }
}

impl Drop for Segment {
    fn drop(&mut self) {
        // SAFETY: mapped in `new` with this length, and not used after.
        let _ = unsafe { libc::munmap(self.address, self.len) };
    }
}

/// A picture, valid until the next one: BGRX rows without padding.
#[derive(Debug, Clone, Copy)]
pub struct Picture<'a> {
    pub size: PhysicalSize,
    pub bgrx: &'a [u8],
}

impl Picture<'_> {
    /// Averages the pixels down to at most `max_width`.
    pub(super) fn preview(&self, max_width: u32) -> Preview {
        let (w, h) = (self.size.width as usize, self.size.height as usize);
        let to_w = w.min(max_width.max(1) as usize).max(1);
        let to_h = (h * to_w / w.max(1)).max(1);
        let mut rgba = Vec::with_capacity(to_w * to_h * 4);
        for y in 0..to_h {
            let rows = y * h / to_h..((y + 1) * h / to_h).max(y * h / to_h + 1);
            for x in 0..to_w {
                let columns = x * w / to_w..((x + 1) * w / to_w).max(x * w / to_w + 1);
                let (mut sum, mut count) = ([0u32; 3], 0u32);
                for row in rows.clone() {
                    for column in columns.clone() {
                        let i = (row * w + column) * 4;
                        if let Some(&[b, g, r]) = self.bgrx.get(i..i + 3) {
                            sum = [sum[0] + u32::from(r), sum[1] + u32::from(g), sum[2] + u32::from(b)];
                            count += 1;
                        }
                    }
                }
                rgba.extend(sum.map(|s| u8::try_from(s / count.max(1)).unwrap_or(u8::MAX)));
                rgba.push(u8::MAX);
            }
        }
        Preview {
            width: u32::try_from(to_w).unwrap_or(0),
            height: u32::try_from(to_h).unwrap_or(0),
            rgba,
        }
    }
}

/// Reads pictures one after the other, always into the same memory.
pub struct Grabber {
    /// `None`: this server has no shared memory (another computer).
    segment: Option<Segment>,
    shared: bool,
    copied: Vec<u8>,
}

impl std::fmt::Debug for Grabber {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Grabber")
            .field("shared", &self.shared)
            .finish_non_exhaustive()
    }
}

impl Grabber {
    pub fn new(desktop: &Desktop) -> Result<Self, PlatformError> {
        let connection = desktop.connection();
        let known = connection
            .extension_information(shm::X11_EXTENSION_NAME)
            .map_err(failed("asking for shared memory"))?
            .is_some();
        // Memory made by the server came with version 1.2.
        let shared = known
            && connection
                .shm_query_version()
                .map_err(failed("Shm::QueryVersion"))?
                .reply()
                .is_ok_and(|v| (v.major_version, v.minor_version) >= (1, 2));
        Ok(Self {
            segment: None,
            shared,
            copied: Vec::new(),
        })
    }

    /// The part `rect` of `drawable`, in its own coordinates. It must be
    /// inside: the X server refuses anything else.
    pub fn grab(
        &mut self,
        desktop: &Desktop,
        drawable: Drawable,
        rect: PhysicalRect,
    ) -> Result<Picture<'_>, PlatformError> {
        let len = rect.width as usize * rect.height as usize * 4;
        let outside = |_| PlatformError::Unsupported("a picture this large on X11");
        let (x, y) = (
            i16::try_from(rect.x).map_err(outside)?,
            i16::try_from(rect.y).map_err(outside)?,
        );
        let (width, height) = (
            u16::try_from(rect.width).map_err(outside)?,
            u16::try_from(rect.height).map_err(outside)?,
        );
        if self.shared && self.segment.as_ref().is_none_or(|s| s.len < len) {
            if let Some(old) = self.segment.take() {
                desktop.connection().shm_detach(old.id).map_err(failed("Shm::Detach"))?;
            }
            match Segment::new(desktop, len) {
                Ok(segment) => self.segment = Some(segment),
                // For example through SSH: the memory is not the same.
                Err(_) => self.shared = false,
            }
        }
        let connection = desktop.connection();
        let bgrx = if let Some(segment) = &self.segment {
            connection
                .shm_get_image(
                    drawable,
                    x,
                    y,
                    width,
                    height,
                    ALL_PLANES,
                    ImageFormat::Z_PIXMAP.into(),
                    segment.id,
                    0,
                )
                .map_err(failed("Shm::GetImage"))?
                .reply()
                .map_err(failed("Shm::GetImage"))?;
            segment.bytes()
        } else {
            self.copied = connection
                .get_image(ImageFormat::Z_PIXMAP, drawable, x, y, width, height, ALL_PLANES)
                .map_err(failed("GetImage"))?
                .reply()
                .map_err(failed("GetImage"))?
                .data;
            &self.copied
        };
        Ok(Picture {
            size: rect.size(),
            bgrx: bgrx
                .get(..len)
                .ok_or_else(|| failed("reading the picture")("too few bytes"))?,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_preview_averages_the_pixels() {
        // Four columns: two blue, two red, on two rows.
        let row = [[200u8, 0, 0, 0], [200, 0, 0, 0], [0, 0, 100, 0], [0, 0, 100, 0]].concat();
        let picture = Picture {
            size: PhysicalSize::new(4, 2),
            bgrx: &[row.clone(), row].concat(),
        };
        let small = picture.preview(2);
        assert_eq!((small.width, small.height), (2, 1));
        assert_eq!(small.rgba, [0, 0, 200, 255, 100, 0, 0, 255]);
        // Never larger than it is.
        assert_eq!(picture.preview(100).width, 4);
    }
}

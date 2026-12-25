//! Library thumbnails: one decoded frame of a recording, scaled down, as a
//! PNG cached per project.
//!
//! The frame goes through the playback pipeline (DXVA decode, shared GPU
//! device, colour from `colr`), is read back once and scaled on the CPU.
//! Generation is serialized: a library of many recordings never opens many
//! decoders at once.

use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, PoisonError};

use br_core::{ErrorCode, MediaTime};
use br_engine::playback::VideoPlayback;
use br_gpu::{AdapterRequest, GpuContext, wgpu};
use br_project::Bundle;
use br_project::schema::RecordingStatus;

use crate::dto::Filmstrip;
use crate::error::AppError;

/// Width of a thumbnail (height follows the video).
pub const WIDTH: u32 = 480;

static GENERATING: Mutex<()> = Mutex::new(());

/// A `data:image/png;base64,...` URL of `bundle`'s thumbnail, generated into
/// `cache_dir` on first use.
pub fn data_url(bundle: &Path, cache_dir: &Path) -> Result<String, AppError> {
    let png = cached_png(bundle, cache_dir)?;
    Ok(format!("data:image/png;base64,{}", base64(&png)))
}

fn cached_png(bundle: &Path, cache_dir: &Path) -> Result<Vec<u8>, AppError> {
    let (root, project) = Bundle::open(bundle)?;
    // A finished bundle may be held by the editor: reading it is fine.
    if project.status == RecordingStatus::Recording && br_engine::lock::is_held(bundle) {
        return Err(AppError::new(
            ErrorCode::PermissionDenied,
            "the recording is in progress",
        ));
    }
    let segment = project
        .segments
        .first()
        .ok_or_else(|| AppError::new(ErrorCode::InvalidData, "the recording holds no video"))?;
    // Keyed by project and length: a recovered bundle gets a new one.
    let duration = segment.duration.unwrap_or(MediaTime::ZERO);
    let file = cache_dir.join(format!("{}-{}.png", project.id, duration.as_nanos()));
    if let Ok(bytes) = std::fs::read(&file) {
        return Ok(bytes);
    }
    let _one_at_a_time = GENERATING.lock().unwrap_or_else(PoisonError::into_inner);
    let at = MediaTime::from_nanos((duration.as_nanos() / 3).min(3_000_000_000));
    let png = render(&root.resolve(&segment.screen.path), at)?;
    store(&file, &png);
    Ok(png)
}

/// Tiles of a filmstrip, and the width of each.
const TILES: u32 = 16;
const TILE_WIDTH: u32 = 192;

/// Evenly spaced frames of `bundle` side by side, for the timeline. The
/// caller has the bundle open, so its lock is not checked.
pub fn filmstrip(bundle: &Path, cache_dir: &Path) -> Result<Filmstrip, AppError> {
    let (root, project) = Bundle::open(bundle)?;
    let segment = project
        .segments
        .first()
        .ok_or_else(|| AppError::new(ErrorCode::InvalidData, "the recording holds no video"))?;
    let duration = segment.duration.unwrap_or(MediaTime::ZERO).as_nanos();
    let file = cache_dir.join(format!("{}-{duration}-strip{TILES}.png", project.id));
    let png = match std::fs::read(&file) {
        Ok(bytes) => bytes,
        Err(_) => {
            let _one_at_a_time = GENERATING.lock().unwrap_or_else(PoisonError::into_inner);
            let png = render_strip(&root.resolve(&segment.screen.path), duration)?;
            store(&file, &png);
            png
        }
    };
    Ok(Filmstrip {
        url: format!("data:image/png;base64,{}", base64(&png)),
        frames: TILES,
    })
}

fn render_strip(video: &Path, duration: i64) -> Result<Vec<u8>, AppError> {
    let mut playback = VideoPlayback::open(video, AdapterRequest::Any)?;
    let mut strip: Vec<u8> = Vec::new();
    let mut height = 0;
    for tile in 0..TILES {
        // The middle of the time span the tile covers.
        let at = MediaTime::from_nanos(duration / i64::from(TILES * 2) * i64::from(tile * 2 + 1));
        let (rgba, w, h) = frame_rgba(&mut playback, at)?;
        if tile == 0 {
            height = (h * TILE_WIDTH / w.max(1)).max(1);
            strip = vec![0; (TILES * TILE_WIDTH * height * 4) as usize];
        }
        let small = downscale(&rgba, w, h, TILE_WIDTH, height);
        let row = (TILE_WIDTH * 4) as usize;
        for (y, line) in small.chunks_exact(row).enumerate() {
            let start = (y * TILES as usize + tile as usize) * row;
            strip[start..start + row].copy_from_slice(line);
        }
    }
    encode_png(&strip, TILES * TILE_WIDTH, height)
}

pub(crate) fn frame_rgba(playback: &mut VideoPlayback, at: MediaTime) -> Result<(Vec<u8>, u32, u32), AppError> {
    let texture = playback.frame_at(at)?.clone();
    let gpu = Arc::clone(
        playback
            .gpu()
            .ok_or_else(|| AppError::internal("the playback has no GPU device"))?,
    );
    Ok((read_back(&gpu, &texture)?, texture.width(), texture.height()))
}

/// Caching is best effort: a failure only costs time later.
fn store(file: &Path, png: &[u8]) {
    let dir = file.parent().unwrap_or(file);
    if let Err(e) = std::fs::create_dir_all(dir)
        .and_then(|()| br_project::write_atomically(file, png).map_err(std::io::Error::other))
    {
        tracing::warn!("cannot cache {}: {e}", file.display());
    }
}

/// PNG of the frame shown at `at`, `WIDTH` pixels wide.
pub fn render(video: &Path, at: MediaTime) -> Result<Vec<u8>, AppError> {
    let mut playback = VideoPlayback::open(video, AdapterRequest::Any)?;
    let (rgba, w, h) = frame_rgba(&mut playback, at)?;
    let (tw, th) = (
        WIDTH.min(w),
        (u64::from(h) * u64::from(WIDTH.min(w)) / u64::from(w.max(1))).max(1),
    );
    let th = u32::try_from(th).unwrap_or(1);
    encode_png(&downscale(&rgba, w, h, tw, th), tw, th)
}

fn read_back(gpu: &GpuContext, texture: &wgpu::Texture) -> Result<Vec<u8>, AppError> {
    let (w, h) = (texture.width(), texture.height());
    let row = w * 4;
    let padded = row.div_ceil(wgpu::COPY_BYTES_PER_ROW_ALIGNMENT) * wgpu::COPY_BYTES_PER_ROW_ALIGNMENT;
    let buffer = gpu.device().create_buffer(&wgpu::BufferDescriptor {
        label: Some("thumbnail read-back"),
        size: u64::from(padded) * u64::from(h),
        usage: wgpu::BufferUsages::COPY_DST | wgpu::BufferUsages::MAP_READ,
        mapped_at_creation: false,
    });
    let mut encoder = gpu.device().create_command_encoder(&wgpu::CommandEncoderDescriptor {
        label: Some("thumbnail"),
    });
    encoder.copy_texture_to_buffer(
        texture.as_image_copy(),
        wgpu::TexelCopyBufferInfo {
            buffer: &buffer,
            layout: wgpu::TexelCopyBufferLayout {
                offset: 0,
                bytes_per_row: Some(padded),
                rows_per_image: Some(h),
            },
        },
        texture.size(),
    );
    gpu.submit(encoder.finish());
    let (tx, rx) = std::sync::mpsc::channel();
    buffer.slice(..).map_async(wgpu::MapMode::Read, move |r| {
        let _ = tx.send(r);
    });
    gpu.device()
        .poll(wgpu::PollType::wait_indefinitely())
        .map_err(|e| AppError::internal(format!("waiting for the thumbnail: {e}")))?;
    rx.recv()
        .map_err(|_| AppError::internal("the thumbnail read-back was dropped"))?
        .map_err(|e| AppError::internal(format!("mapping the thumbnail: {e}")))?;
    gpu.check()?;
    let data = buffer
        .slice(..)
        .get_mapped_range()
        .map_err(|e| AppError::internal(format!("mapping the thumbnail: {e}")))?;
    let mut out = Vec::with_capacity((row * h) as usize);
    for line in data.chunks(padded as usize).take(h as usize) {
        out.extend_from_slice(&line[..row as usize]);
    }
    Ok(out)
}

/// Box filter: every output pixel is the mean of the source pixels it covers.
pub fn downscale(rgba: &[u8], w: u32, h: u32, tw: u32, th: u32) -> Vec<u8> {
    let (w, h, tw, th) = (w as usize, h as usize, tw.max(1) as usize, th.max(1) as usize);
    let mut out = vec![0u8; tw * th * 4];
    for ty in 0..th {
        let (y0, y1) = (ty * h / th, ((ty + 1) * h / th).max(ty * h / th + 1).min(h));
        for tx in 0..tw {
            let (x0, x1) = (tx * w / tw, ((tx + 1) * w / tw).max(tx * w / tw + 1).min(w));
            let mut sum = [0u32; 4];
            for y in y0..y1 {
                for x in x0..x1 {
                    let i = (y * w + x) * 4;
                    for (c, s) in sum.iter_mut().enumerate() {
                        *s += u32::from(rgba[i + c]);
                    }
                }
            }
            let n = u32::try_from((y1 - y0) * (x1 - x0)).unwrap_or(1).max(1);
            let o = (ty * tw + tx) * 4;
            for c in 0..4 {
                out[o + c] = u8::try_from(sum[c] / n).unwrap_or(u8::MAX);
            }
        }
    }
    out
}

pub fn encode_png(rgba: &[u8], w: u32, h: u32) -> Result<Vec<u8>, AppError> {
    let mut bytes = Vec::new();
    let mut encoder = png::Encoder::new(&mut bytes, w, h);
    encoder.set_color(png::ColorType::Rgba);
    encoder.set_depth(png::BitDepth::Eight);
    encoder.set_source_srgb(png::SrgbRenderingIntent::Perceptual);
    encoder
        .write_header()
        .and_then(|mut writer| writer.write_image_data(rgba))
        .map_err(|e| AppError::internal(format!("encoding the thumbnail: {e}")))?;
    Ok(bytes)
}

/// Standard base64 with padding.
pub fn base64(bytes: &[u8]) -> String {
    const ALPHABET: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut out = String::with_capacity(bytes.len().div_ceil(3) * 4);
    for chunk in bytes.chunks(3) {
        let b = [chunk[0], *chunk.get(1).unwrap_or(&0), *chunk.get(2).unwrap_or(&0)];
        let n = (u32::from(b[0]) << 16) | (u32::from(b[1]) << 8) | u32::from(b[2]);
        for (i, shift) in [18, 12, 6, 0].into_iter().enumerate() {
            if i <= chunk.len() {
                out.push(char::from(ALPHABET[((n >> shift) & 63) as usize]));
            } else {
                out.push('=');
            }
        }
    }
    out
}

/// Where thumbnails are cached.
pub fn cache_dir(app: &tauri::AppHandle) -> Result<PathBuf, AppError> {
    use tauri::Manager;
    Ok(app.path().app_cache_dir()?.join("thumbnails"))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn base64_matches_rfc_4648() {
        assert_eq!(base64(b""), "");
        assert_eq!(base64(b"f"), "Zg==");
        assert_eq!(base64(b"fo"), "Zm8=");
        assert_eq!(base64(b"foo"), "Zm9v");
        assert_eq!(base64(b"foobar"), "Zm9vYmFy");
    }

    #[test]
    fn downscale_averages_blocks() {
        // 4x2 -> 2x1: each output pixel averages a 2x2 block.
        let mut px = Vec::new();
        for v in [0u8, 100, 200, 200, 0, 100, 200, 200] {
            px.extend_from_slice(&[v, v, v, 255]);
        }
        let out = downscale(&px, 4, 2, 2, 1);
        assert_eq!(out, vec![50, 50, 50, 255, 200, 200, 200, 255]);
    }
}

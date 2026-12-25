//! The compositor off-screen, read back pixel by pixel: cursor alignment,
//! colour, premultiplied edges, background and shadow.
//!
//! Runs on any wgpu adapter (WARP on CI); skipped when there is none.

// Test helpers outside `#[test]` functions are not covered by clippy.toml's test exemptions.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic, clippy::print_stderr)]
// Small known pixel values and coordinates.
#![allow(
    clippy::cast_possible_truncation,
    clippy::cast_sign_loss,
    clippy::cast_possible_wrap,
    clippy::cast_precision_loss
)]

use std::path::Path;
use std::sync::{Arc, Mutex, PoisonError};

use br_core::{MediaTime, PhysicalRect, PhysicalSize, ScaleFactor};
use br_gpu::{AdapterRequest, GpuContext, wgpu};
use br_project::BundlePath;
use br_project::color::Color;
use br_project::input_log::{Buttons, InputEvent, InputKind, Modifiers};
use br_project::schema::{Background, CaptureGeometry, CursorPack, CursorStyle, Frame, GradientStop, Shadow};
use br_project::tracks::{CursorIndex, CursorKind, CursorShape, GeometryChange, GeometryTrack};
use br_render::compositor::{BlurDraw, LensDraw, Region};
use br_render::cursor::CursorTrack;
use br_render::cursors::{CursorSet, cursor_at};
use br_render::ink::InkDraw;
use br_render::layout::Layout;
use br_render::mapping::CaptureMapping;
use br_render::{ClickDraw, Compositor, CursorDraw, Extras, Scene};

const TARGET: wgpu::TextureFormat = wgpu::TextureFormat::Rgba8UnormSrgb;

/// One test at a time on the shared device.
static GPU_LOCK: Mutex<()> = Mutex::new(());

fn gpu() -> Option<Arc<GpuContext>> {
    match GpuContext::acquire(AdapterRequest::Any) {
        Ok(gpu) => Some(gpu),
        Err(e) => {
            eprintln!("skipped: no GPU adapter ({e})");
            None
        }
    }
}

fn ms(v: i64) -> MediaTime {
    MediaTime::from_nanos(v * 1_000_000)
}

/// An RGBA video frame (sRGB values) with an sRGB-decoding view, as the
/// playback pipeline provides.
fn video(gpu: &GpuContext, size: PhysicalSize, rgba: &[u8]) -> wgpu::TextureView {
    let texture = gpu.device().create_texture(&wgpu::TextureDescriptor {
        label: Some("test video"),
        size: wgpu::Extent3d {
            width: size.width,
            height: size.height,
            depth_or_array_layers: 1,
        },
        mip_level_count: 1,
        sample_count: 1,
        dimension: wgpu::TextureDimension::D2,
        format: wgpu::TextureFormat::Rgba8Unorm,
        usage: wgpu::TextureUsages::TEXTURE_BINDING | wgpu::TextureUsages::COPY_DST,
        view_formats: &[wgpu::TextureFormat::Rgba8UnormSrgb],
        texture_binding_view_dimension: None,
    });
    gpu.queue().write_texture(
        texture.as_image_copy(),
        rgba,
        wgpu::TexelCopyBufferLayout {
            offset: 0,
            bytes_per_row: Some(size.width * 4),
            rows_per_image: Some(size.height),
        },
        texture.size(),
    );
    texture.create_view(&wgpu::TextureViewDescriptor {
        format: Some(wgpu::TextureFormat::Rgba8UnormSrgb),
        ..Default::default()
    })
}

fn solid_video(gpu: &GpuContext, size: PhysicalSize, rgb: [u8; 3]) -> wgpu::TextureView {
    let px = [rgb[0], rgb[1], rgb[2], 255].repeat((size.width * size.height) as usize);
    video(gpu, size, &px)
}

/// Renders `scene` and reads the sRGB target back as RGBA bytes.
fn render(gpu: &GpuContext, compositor: &mut Compositor, scene: &Scene<'_>) -> Vec<u8> {
    render_target(gpu, compositor, scene, scene.layout.canvas, None)
}

/// Renders into a target of `size`, the canvas at `region` (whole target if
/// `None`, cleared to dark grey around it), and reads it back.
fn render_target(
    gpu: &GpuContext,
    compositor: &mut Compositor,
    scene: &Scene<'_>,
    size: PhysicalSize,
    region: Option<Region>,
) -> Vec<u8> {
    let canvas = size;
    let target = gpu.device().create_texture(&wgpu::TextureDescriptor {
        label: Some("test target"),
        size: wgpu::Extent3d {
            width: canvas.width,
            height: canvas.height,
            depth_or_array_layers: 1,
        },
        mip_level_count: 1,
        sample_count: 1,
        dimension: wgpu::TextureDimension::D2,
        format: TARGET,
        usage: wgpu::TextureUsages::RENDER_ATTACHMENT | wgpu::TextureUsages::COPY_SRC,
        view_formats: &[],
        texture_binding_view_dimension: None,
    });
    let view = target.create_view(&wgpu::TextureViewDescriptor::default());
    match region {
        None => compositor.render(gpu, &view, scene).unwrap(),
        Some(region) => {
            // sRGB 64 is about 0.0513 in linear light.
            let clear = wgpu::Color {
                r: 0.0513,
                g: 0.0513,
                b: 0.0513,
                a: 1.0,
            };
            compositor.render_into(gpu, &view, region, clear, scene).unwrap();
        }
    }
    let padded = (canvas.width * 4).div_ceil(wgpu::COPY_BYTES_PER_ROW_ALIGNMENT) * wgpu::COPY_BYTES_PER_ROW_ALIGNMENT;
    let buffer = gpu.device().create_buffer(&wgpu::BufferDescriptor {
        label: Some("test read-back"),
        size: u64::from(padded * canvas.height),
        usage: wgpu::BufferUsages::COPY_DST | wgpu::BufferUsages::MAP_READ,
        mapped_at_creation: false,
    });
    let mut encoder = gpu
        .device()
        .create_command_encoder(&wgpu::CommandEncoderDescriptor::default());
    encoder.copy_texture_to_buffer(
        target.as_image_copy(),
        wgpu::TexelCopyBufferInfo {
            buffer: &buffer,
            layout: wgpu::TexelCopyBufferLayout {
                offset: 0,
                bytes_per_row: Some(padded),
                rows_per_image: Some(canvas.height),
            },
        },
        target.size(),
    );
    gpu.queue().submit([encoder.finish()]);
    buffer.slice(..).map_async(wgpu::MapMode::Read, |r| r.unwrap());
    gpu.device().poll(wgpu::PollType::wait_indefinitely()).unwrap();
    let data = buffer.slice(..).get_mapped_range().unwrap();
    data.chunks(padded as usize)
        .take(canvas.height as usize)
        .flat_map(|row| row[..(canvas.width * 4) as usize].to_vec())
        .collect()
}

fn pixel(rgba: &[u8], canvas: PhysicalSize, x: u32, y: u32) -> [u8; 3] {
    let i = ((y * canvas.width + x) * 4) as usize;
    [rgba[i], rgba[i + 1], rgba[i + 2]]
}

fn plain_frame() -> Frame {
    Frame {
        padding: 0.0,
        corner_radius: 0.0,
        shadow: Shadow {
            opacity: 0.0,
            ..Shadow::default()
        },
        tilt: 0.0,
        motion_blur: 0.0,
    }
}

fn black() -> Background {
    Background::Solid {
        color: Color::rgb(0, 0, 0),
    }
}

/// A PNG of `size` x `size`, transparent except one white pixel at its centre.
fn dot_png(size: u32) -> Vec<u8> {
    let mut px = vec![0u8; (size * size * 4) as usize];
    let c = ((size / 2) * size + size / 2) as usize * 4;
    px[c..c + 4].copy_from_slice(&[255, 255, 255, 255]);
    let mut bytes = Vec::new();
    let mut encoder = png::Encoder::new(&mut bytes, size, size);
    encoder.set_color(png::ColorType::Rgba);
    encoder.set_depth(png::BitDepth::Eight);
    encoder.write_header().unwrap().write_image_data(&px).unwrap();
    bytes
}

/// A bundle directory with one captured cursor, `id` 0, whose hotspot is
/// the white centre pixel of a `size` x `size` image.
fn dot_cursor(root: &Path, size: u32, scale: f64, kind: CursorKind) -> CursorSet {
    std::fs::create_dir_all(root.join("cursors")).unwrap();
    std::fs::write(root.join("cursors/0.png"), dot_png(size)).unwrap();
    let index = CursorIndex {
        cursors: vec![CursorShape {
            id: 0,
            kind,
            hotspot: [size / 2, size / 2],
            image: Some(BundlePath::new("cursors/0.png").unwrap()),
            scale: ScaleFactor::new(scale).unwrap(),
        }],
    };
    CursorSet::load(&index, root)
}

/// Cursors at their own size.
fn natural(pack: CursorPack) -> CursorStyle {
    CursorStyle {
        pack,
        scale: 1.0,
        ..CursorStyle::default()
    }
}

fn pointer(time: MediaTime, x: f32, y: f32) -> Vec<InputEvent> {
    let event = |time, kind| InputEvent {
        time,
        kind,
        buttons: Buttons::default(),
        modifiers: Modifiers::default(),
        cursor_id: 0,
        x,
        y,
        data: 0,
    };
    vec![
        event(MediaTime::ZERO, InputKind::CursorShape),
        event(time, InputKind::Move),
    ]
}

/// Brightness-weighted centre of the lit pixels, in canvas pixels.
fn centroid(rgba: &[u8], canvas: PhysicalSize) -> (f64, f64) {
    let (mut sx, mut sy, mut sum) = (0.0, 0.0, 0.0);
    for y in 0..canvas.height {
        for x in 0..canvas.width {
            let w = f64::from(pixel(rgba, canvas, x, y)[0]);
            if w > 8.0 {
                sx += (f64::from(x) + 0.5) * w;
                sy += (f64::from(y) + 0.5) * w;
                sum += w;
            }
        }
    }
    assert!(sum > 0.0, "no cursor drawn");
    (sx / sum, sy / sum)
}

struct Case {
    name: &'static str,
    initial: (i32, i32, u32, u32, f64),
    changes: Vec<GeometryChange>,
    /// The pointer, physical desktop pixels, at `time`.
    at: (f32, f32),
    time: MediaTime,
    canvas: PhysicalSize,
    padding: f64,
    /// Where the pointer is in the captured area at `time` (source pixels).
    source: (f64, f64),
}

fn change(ms_: i64, x: i32, y: i32, w: u32, h: u32) -> GeometryChange {
    GeometryChange {
        cut: false,
        time: ms(ms_),
        rect: PhysicalRect::new(x, y, w, h),
        scale: ScaleFactor::IDENTITY,
    }
}

#[test]
fn the_cursor_hotspot_lands_within_one_physical_pixel() {
    let _lock = GPU_LOCK.lock().unwrap_or_else(PoisonError::into_inner);
    let Some(gpu) = gpu() else { return };
    let mut compositor = Compositor::new(gpu.device(), TARGET).unwrap();
    let cases = vec![
        Case {
            name: "display, 100 %",
            initial: (0, 0, 640, 360, 1.0),
            changes: vec![],
            at: (123.0, 45.0),
            time: ms(10),
            canvas: PhysicalSize::new(640, 360),
            padding: 0.0,
            source: (123.0, 45.0),
        },
        Case {
            name: "display left of the primary, 150 %",
            initial: (-960, 0, 640, 360, 1.5),
            changes: vec![],
            at: (-960.0 + 301.0, 200.0),
            time: ms(10),
            canvas: PhysicalSize::new(640, 360),
            padding: 0.0,
            source: (301.0, 200.0),
        },
        Case {
            name: "odd window size, last column cropped",
            initial: (37, 21, 641, 361, 1.0),
            changes: vec![],
            at: (37.0 + 600.0, 21.0 + 350.0),
            time: ms(10),
            canvas: PhysicalSize::new(640, 360),
            padding: 0.0,
            source: (600.0, 350.0),
        },
        Case {
            name: "window resized, letterboxed",
            initial: (100, 50, 640, 360, 1.0),
            changes: vec![change(500, 100, 50, 960, 360)],
            at: (100.0 + 300.0, 50.0 + 150.0),
            time: ms(600),
            canvas: PhysicalSize::new(640, 360),
            padding: 0.0,
            source: (300.0, 150.0),
        },
        Case {
            name: "window dragged at 1 px/ms, between samples",
            initial: (100, 50, 640, 360, 1.0),
            changes: (1..=10)
                .map(|i| change(i * 8, 100 + i as i32 * 8, 50, 640, 360))
                .collect(),
            // At 44 ms the window is at x = 144; the pointer holds it 20 px in.
            at: (144.0 + 20.0, 60.0),
            time: ms(44),
            canvas: PhysicalSize::new(640, 360),
            padding: 0.0,
            source: (20.0, 10.0),
        },
        Case {
            name: "canvas twice the video, with padding",
            initial: (0, 0, 640, 360, 1.0),
            changes: vec![],
            at: (321.0, 77.0),
            time: ms(10),
            canvas: PhysicalSize::new(1600, 900),
            padding: 0.05,
            source: (321.0, 77.0),
        },
    ];
    let tmp = tempfile::tempdir().unwrap();
    for case in cases {
        let (x, y, w, h, scale) = case.initial;
        let initial = CaptureGeometry {
            rect: PhysicalRect::new(x, y, w, h),
            scale: ScaleFactor::new(scale).unwrap(),
        };
        let encoded = br_codec::nv12::encoded_size(PhysicalSize::new(w, h));
        let mapping = CaptureMapping::new(
            initial,
            &GeometryTrack {
                changes: case.changes.clone(),
            },
            encoded,
        );
        let frame = Frame {
            padding: case.padding,
            ..plain_frame()
        };
        let layout = Layout::new(case.canvas, encoded, &frame);
        // A cursor captured at the display's scale: 7 px at 100 %, 11 at 150 %.
        let size = if scale > 1.0 { 11 } else { 7 };
        let set = dot_cursor(
            &tmp.path().join(case.name.replace(' ', "_")),
            size,
            scale,
            CursorKind::Custom,
        );
        let track = CursorTrack::new(&pointer(MediaTime::ZERO, case.at.0, case.at.1));
        let cursor =
            cursor_at(case.time, &track, &mapping, &layout, &set, &natural(CursorPack::System)).expect(case.name);
        let video = solid_video(&gpu, encoded, [0, 0, 0]);
        let scene = Scene {
            layout,
            shutter: None,
            clicks: &[],
            background: &black(),
            video: &video,
            cursor: Some(cursor),
            extras: Extras::default(),
        };
        let rgba = render(&gpu, &mut compositor, &scene);

        // Expected: the centre of the source pixel under the pointer, through
        // the encoder's placement and the canvas layout.
        let area = mapping.area_at(case.time);
        let placement = br_codec::nv12::Placement::new(area.size, encoded);
        let (vx, vy) = placement.to_encoded(case.source.0 + 0.5, case.source.1 + 0.5);
        let (ex, ey) = layout.video_to_canvas(vx, vy);
        let (cx, cy) = centroid(&rgba, case.canvas);
        // Canvas pixels per physical pixel.
        let per_physical = placement.scale().0 * layout.scale();
        let error = ((cx - ex).abs().max((cy - ey).abs())) / per_physical;
        eprintln!(
            "{}: expected ({ex:.2}, {ey:.2}), drawn ({cx:.2}, {cy:.2}), error {error:.2} physical px",
            case.name
        );
        assert!(error <= 1.0, "{}: off by {error:.2} physical pixels", case.name);
    }
}

#[test]
fn a_zoomed_video_and_its_cursor_stay_together() {
    let _lock = GPU_LOCK.lock().unwrap_or_else(PoisonError::into_inner);
    let Some(gpu) = gpu() else { return };
    let mut compositor = Compositor::new(gpu.device(), TARGET).unwrap();
    let tmp = tempfile::tempdir().unwrap();
    // A white 8x8 square in the video, centred on (204, 104).
    let size = PhysicalSize::new(320, 200);
    let mut px = Vec::new();
    for y in 0..size.height {
        for x in 0..size.width {
            let lit = (200..208).contains(&x) && (100..108).contains(&y);
            px.extend_from_slice(if lit { &[255; 4] } else { &[0, 0, 0, 255] });
        }
    }
    let video = video(&gpu, size, &px);
    let canvas = PhysicalSize::new(640, 480);
    let mapping = CaptureMapping::new(
        CaptureGeometry {
            rect: PhysicalRect::new(0, 0, size.width, size.height),
            scale: ScaleFactor::new(1.0).unwrap(),
        },
        &GeometryTrack::default(),
        size,
    );
    let track = CursorTrack::new(&pointer(MediaTime::ZERO, 203.5, 103.5));
    let set = dot_cursor(tmp.path(), 7, 1.0, CursorKind::Custom);
    for (scale, pan, tilt) in [
        (1.0, [0.0, 0.0], [0.0, 0.0]),
        (1.37, [0.4, -0.2], [0.0, 0.0]),
        (2.0, [0.5, 0.1], [0.0, 0.0]),
        (2.0, [0.5, 0.1], [0.9, -0.6]),
    ] {
        let frame = Frame {
            padding: 0.05,
            ..plain_frame()
        };
        let layout = Layout::new(canvas, size, &frame).with_view(&br_render::camera::View { scale, pan, tilt });
        let cursor = cursor_at(ms(1), &track, &mapping, &layout, &set, &natural(CursorPack::System)).unwrap();
        let mut centre = |cursor| {
            let scene = Scene {
                layout,
                shutter: None,
                clicks: &[],
                background: &black(),
                video: &video,
                cursor,
                extras: Extras::default(),
            };
            centroid(&render(&gpu, &mut compositor, &scene), canvas)
        };
        let (square, both) = (centre(None), centre(Some(cursor)));
        let expected = layout.video_to_canvas(204.0, 104.0);
        for (got, what) in [(square, "square"), (both, "with the cursor")] {
            let error = (got.0 - expected.0).abs().max((got.1 - expected.1).abs());
            assert!(error < 0.6, "{what} at {scale}: {got:?}, expected {expected:?}");
        }
    }
}

#[test]
fn motion_blur_spreads_light_along_the_movement_only() {
    let _lock = GPU_LOCK.lock().unwrap_or_else(PoisonError::into_inner);
    let Some(gpu) = gpu() else { return };
    let mut compositor = Compositor::new(gpu.device(), TARGET).unwrap();
    let size = PhysicalSize::new(200, 100);
    let mut px = Vec::new();
    for y in 0..size.height {
        for x in 0..size.width {
            let lit = (90..110).contains(&x) && (40..60).contains(&y);
            px.extend_from_slice(if lit { &[255; 4] } else { &[0, 0, 0, 255] });
        }
    }
    let video = video(&gpu, size, &px);
    let layout = Layout::new(size, size, &plain_frame());
    let shifted = |dx: f64| {
        let mut l = layout;
        l.content.x += dx;
        l
    };
    let mut draw = |shutter| {
        let scene = Scene {
            layout,
            shutter,
            clicks: &[],
            background: &black(),
            video: &video,
            cursor: None,
            extras: Extras::default(),
        };
        render(&gpu, &mut compositor, &scene)
    };
    let sharp = draw(None);
    assert_eq!(draw(Some([layout; 2])), sharp);
    let blurred = draw(Some([shifted(-10.0), shifted(10.0)]));
    let red = |rgba: &[u8], x, y| pixel(rgba, size, x, y)[0];
    // Half the light at the edges (188 in sRGB), none beyond the movement.
    assert!((180..196).contains(&red(&blurred, 90, 50)), "{}", red(&blurred, 90, 50));
    assert!((180..196).contains(&red(&blurred, 109, 50)));
    assert_eq!(red(&blurred, 78, 50), 0);
    assert_eq!(
        (red(&blurred, 100, 39), red(&blurred, 100, 40)),
        (0, red(&blurred, 100, 50))
    );
}

#[test]
fn a_moving_cursor_is_blurred_and_a_ring_is_drawn_under_it() {
    let _lock = GPU_LOCK.lock().unwrap_or_else(PoisonError::into_inner);
    let Some(gpu) = gpu() else { return };
    let mut compositor = Compositor::new(gpu.device(), TARGET).unwrap();
    let tmp = tempfile::tempdir().unwrap();
    let size = PhysicalSize::new(200, 100);
    let video = solid_video(&gpu, size, [0, 0, 0]);
    let layout = Layout::new(size, size, &plain_frame());
    let mapping = CaptureMapping::new(
        CaptureGeometry {
            rect: PhysicalRect::new(0, 0, size.width, size.height),
            scale: ScaleFactor::new(1.0).unwrap(),
        },
        &GeometryTrack::default(),
        size,
    );
    let track = CursorTrack::new(&pointer(MediaTime::ZERO, 100.0, 50.0));
    let set = dot_cursor(tmp.path(), 7, 1.0, CursorKind::Custom);
    let still = cursor_at(ms(1), &track, &mapping, &layout, &set, &natural(CursorPack::System)).unwrap();
    let mut draw = |cursor, clicks: &[ClickDraw]| {
        let scene = Scene {
            layout,
            shutter: None,
            clicks,
            background: &black(),
            video: &video,
            cursor,
            extras: Extras::default(),
        };
        render(&gpu, &mut compositor, &scene)
    };
    let moving = CursorDraw {
        motion: [40.0, 0.0],
        snap: false,
        ..still.clone()
    };
    // Turned towards the viewer, the point stays and the shape changes.
    let turned = CursorDraw {
        tilt: [0.7; 2],
        lean: 0.0,
        snap: false,
        ..still.clone()
    };
    let turned = draw(Some(turned), &[]);
    let (sharp, blurred) = (draw(Some(still), &[]), draw(Some(moving), &[]));
    assert_ne!(turned, sharp);
    let (a, b) = (centroid(&sharp, size), centroid(&turned, size));
    assert!((a.0 - b.0).abs() < 4.0 && (a.1 - b.1).abs() < 4.0, "{a:?} {b:?}");
    let lit = |rgba: &[u8]| {
        (0..size.width)
            .filter(|&x| (0..size.height).any(|y| pixel(rgba, size, x, y)[0] > 20))
            .count()
    };
    assert!(lit(&blurred) >= lit(&sharp) + 30, "{} {}", lit(&sharp), lit(&blurred));
    // Blurred evenly to both sides: it stays centred on its place.
    let (a, b) = (centroid(&sharp, size), centroid(&blurred, size));
    assert!((a.0 - b.0).abs() < 1.0 && (a.1 - b.1).abs() < 1.0, "{a:?} {b:?}");

    let ring = ClickDraw {
        x: 100.0,
        y: 50.0,
        radius: 30.0,
        width: 4.0,
        opacity: 1.0,
        fill: 0.22,
    };
    let rgba = draw(None, &[ring]);
    let blue = |x, y| pixel(&rgba, size, x, y)[2];
    assert!(blue(130, 50) > 240 && blue(69, 50) > 240 && blue(100, 20) > 240);
    assert!(blue(100, 50) > 60 && blue(100, 50) < 200);
    assert_eq!(blue(140, 50), 0);
}

#[test]
fn vector_cursors_replace_standard_shapes_at_their_hotspot() {
    let _lock = GPU_LOCK.lock().unwrap_or_else(PoisonError::into_inner);
    let Some(gpu) = gpu() else { return };
    let mut compositor = Compositor::new(gpu.device(), TARGET).unwrap();
    let tmp = tempfile::tempdir().unwrap();
    for scale in [1.0, 1.5] {
        // A captured arrow of 32 px per 100 %, with its tip at (0, 0) as on Windows.
        let index = CursorIndex {
            cursors: vec![CursorShape {
                id: 0,
                kind: CursorKind::Arrow,
                hotspot: [0, 0],
                image: None,
                scale: ScaleFactor::new(scale).unwrap(),
            }],
        };
        let set = CursorSet::load(&index, tmp.path());
        let size = PhysicalSize::new(320, 200);
        let layout = Layout::new(size, size, &plain_frame());
        let mapping = CaptureMapping::new(
            CaptureGeometry {
                rect: PhysicalRect::new(0, 0, 320, 200),
                scale: ScaleFactor::new(scale).unwrap(),
            },
            &GeometryTrack::default(),
            size,
        );
        let track = CursorTrack::new(&pointer(MediaTime::ZERO, 100.0, 60.0));
        let cursor = cursor_at(ms(1), &track, &mapping, &layout, &set, &natural(CursorPack::Graphite)).unwrap();
        // Drawn at 32 x scale pixels, from our vector art, plus its margin.
        assert_eq!(cursor.image.width, (40.0 * scale) as u32);
        let video = solid_video(&gpu, size, [90, 90, 90]);
        let scene = Scene {
            layout,
            shutter: None,
            clicks: &[],
            background: &black(),
            video: &video,
            cursor: Some(cursor),
            extras: Extras::default(),
        };
        let rgba = render(&gpu, &mut compositor, &scene);
        let grey = pixel(&rgba, size, 10, 10);
        let shaded = |x, y| {
            let p = pixel(&rgba, size, x, y);
            p[0] <= grey[0] && grey[0] - p[0] < 25
        };
        // The hotspot pixel is the arrow's tip: covered (outline), while the
        // pixels up and left of it, beyond the white outline, have at most a
        // little of its shadow.
        assert_ne!(
            pixel(&rgba, size, 100, 60),
            grey,
            "scale {scale}: tip not at the hotspot"
        );
        assert!(shaded(97, 57), "scale {scale}");
        assert!(shaded(100, 56), "scale {scale}");
        assert!(shaded(96, 60), "scale {scale}");
        // Body of the arrow, black, below and right of the tip.
        let body = pixel(&rgba, size, 100 + (3.0 * scale) as u32, 60 + (10.0 * scale) as u32);
        assert!(body.iter().all(|&c| c < 20), "scale {scale}: body {body:?}");
    }
}

#[test]
fn video_colours_pass_through_unchanged() {
    let _lock = GPU_LOCK.lock().unwrap_or_else(PoisonError::into_inner);
    let Some(gpu) = gpu() else { return };
    let mut compositor = Compositor::new(gpu.device(), TARGET).unwrap();
    let size = PhysicalSize::new(64, 8);
    let colours: [[u8; 3]; 8] = [
        [0, 0, 0],
        [255, 255, 255],
        [128, 128, 128],
        [255, 0, 0],
        [0, 255, 0],
        [0, 0, 255],
        [16, 32, 200],
        [3, 250, 77],
    ];
    let mut px = Vec::new();
    for _ in 0..size.height {
        for x in 0..size.width {
            let c = colours[(x / 8) as usize];
            px.extend_from_slice(&[c[0], c[1], c[2], 255]);
        }
    }
    let video = video(&gpu, size, &px);
    let scene = Scene {
        layout: Layout::new(size, size, &plain_frame()),
        shutter: None,
        clicks: &[],
        background: &black(),
        video: &video,
        cursor: None,
        extras: Extras::default(),
    };
    let rgba = render(&gpu, &mut compositor, &scene);
    for (i, want) in colours.iter().enumerate() {
        let got = pixel(&rgba, size, i as u32 * 8 + 4, 4);
        let worst = got.iter().zip(want).map(|(g, w)| g.abs_diff(*w)).max().unwrap();
        assert!(worst <= 1, "colour {i}: want {want:?}, got {got:?}");
    }
}

#[test]
fn a_shrunk_video_is_averaged_not_skipped() {
    let _gpu = GPU_LOCK.lock().unwrap_or_else(PoisonError::into_inner);
    let Some(gpu) = gpu() else { return };
    let mut compositor = Compositor::new(gpu.device(), TARGET).unwrap();
    // Alternate black and white texels: half the light, wherever it is seen.
    let size = PhysicalSize::new(960, 540);
    let checks: Vec<u8> = (0..size.height)
        .flat_map(|y| (0..size.width).flat_map(move |x| [[0, 0, 0, 255], [255; 4]][((x + y) % 2) as usize]))
        .collect();
    let view = video(&gpu, size, &checks);
    let frame = plain_frame();
    for (canvas, least, most) in [
        (PhysicalSize::new(480, 270), 183, 193),
        (PhysicalSize::new(320, 180), 170, 205),
        (PhysicalSize::new(432, 243), 160, 212),
    ] {
        let layout = Layout::new(canvas, size, &frame);
        let rgba = render(
            &gpu,
            &mut compositor,
            &Scene {
                layout,
                shutter: None,
                background: &black(),
                video: &view,
                cursor: None,
                clicks: &[],
                extras: Extras::default(),
            },
        );
        for y in 4..canvas.height - 4 {
            for x in 4..canvas.width - 4 {
                let [v, ..] = pixel(&rgba, canvas, x, y);
                assert!((least..=most).contains(&v), "{canvas:?}: {v} at {x}, {y}");
            }
        }
    }
}

#[test]
fn edges_have_no_dark_halo() {
    let _lock = GPU_LOCK.lock().unwrap_or_else(PoisonError::into_inner);
    let Some(gpu) = gpu() else { return };
    let mut compositor = Compositor::new(gpu.device(), TARGET).unwrap();
    // White on white: rounded corners and a soft-edged white cursor, drawn
    // at a fractional scale (filtered). Premultiplied alpha must not let any
    // pixel get darker than white.
    let canvas = PhysicalSize::new(400, 300);
    let video_size = PhysicalSize::new(320, 200);
    let frame = Frame {
        padding: 0.1,
        corner_radius: 0.1,
        ..plain_frame()
    };
    let layout = Layout::new(canvas, video_size, &frame);
    let video = solid_video(&gpu, video_size, [255, 255, 255]);
    let size = 9u32;
    let pixels = (0..size * size)
        .map(|i| {
            let (x, y) = (f32::from((i % size) as u16) - 4.0, f32::from((i / size) as u16) - 4.0);
            // White, alpha fading out from the centre: premultiplied (a, a, a, a).
            let a = (1.0 - (x * x + y * y).sqrt() / 4.5).clamp(0.0, 1.0);
            [a, a, a, a]
        })
        .collect();
    let image = Arc::new(br_render::cursor_art::CursorImage {
        width: size,
        height: size,
        pixels,
        hotspot: [4.0, 4.0],
    });
    let white = Background::Solid {
        color: Color::rgb(255, 255, 255),
    };
    for (x, y) in [(200.37, 150.81), (layout.content.x + 1.3, layout.content.y + 0.6)] {
        let scene = Scene {
            layout,
            shutter: None,
            clicks: &[],
            background: &white,
            video: &video,
            cursor: Some(CursorDraw {
                image: Arc::clone(&image),
                x,
                y,
                scale: 3.37,
                opacity: 1.0,
                snap: true,
                motion: [0.0; 2],
                tilt: [0.0; 2],
                lean: 0.0,
            }),
            extras: Extras::default(),
        };
        let rgba = render(&gpu, &mut compositor, &scene);
        let darkest = rgba.chunks(4).flat_map(|p| p[..3].to_vec()).min().unwrap();
        assert!(darkest >= 254, "a pixel went down to {darkest}");
    }
}

#[test]
fn gradient_and_shadow() {
    let _lock = GPU_LOCK.lock().unwrap_or_else(PoisonError::into_inner);
    let Some(gpu) = gpu() else { return };
    let mut compositor = Compositor::new(gpu.device(), TARGET).unwrap();
    let canvas = PhysicalSize::new(400, 200);

    // Left to right, black to white: monotonic, ends at the stop colours.
    let gradient = Background::LinearGradient {
        stops: vec![
            GradientStop {
                color: Color::rgb(0, 0, 0),
                position: 0.0,
            },
            GradientStop {
                color: Color::rgb(255, 255, 255),
                position: 1.0,
            },
        ],
        angle_deg: 90.0,
    };
    // A tiny video in the middle so that the background shows.
    let tiny = PhysicalSize::new(2, 2);
    let video = solid_video(&gpu, tiny, [255, 0, 0]);
    let frame = Frame {
        padding: 0.49,
        ..plain_frame()
    };
    let scene = Scene {
        layout: Layout::new(canvas, tiny, &frame),
        shutter: None,
        clicks: &[],
        background: &gradient,
        video: &video,
        cursor: None,
        extras: Extras::default(),
    };
    let rgba = render(&gpu, &mut compositor, &scene);
    let row: Vec<u8> = (0..canvas.width).map(|x| pixel(&rgba, canvas, x, 10)[0]).collect();
    assert!(row[0] <= 1 && row[399] >= 254, "ends {} and {}", row[0], row[399]);
    assert!(row.windows(2).all(|w| w[1] >= w[0]), "not monotonic");
    // Interpolated in sRGB, like CSS: the middle is mid grey in sRGB values.
    assert!(row[200].abs_diff(128) <= 2, "middle {}", row[200]);

    // A shadow under a white frame on white: darker just below the frame,
    // untouched far from it, never inside the frame.
    let white = Background::Solid {
        color: Color::rgb(255, 255, 255),
    };
    let video_size = PhysicalSize::new(200, 100);
    let video = solid_video(&gpu, video_size, [255, 255, 255]);
    let frame = Frame {
        padding: 0.1,
        corner_radius: 0.05,
        shadow: Shadow {
            sigma: 0.04,
            opacity: 0.6,
            offset_y: 0.02,
        },
        tilt: 0.0,
        motion_blur: 0.0,
    };
    let layout = Layout::new(canvas, video_size, &frame);
    let scene = Scene {
        layout,
        shutter: None,
        clicks: &[],
        background: &white,
        video: &video,
        cursor: None,
        extras: Extras::default(),
    };
    let rgba = render(&gpu, &mut compositor, &scene);
    let bottom = (layout.content.y + layout.content.height) as u32;
    let mid = (layout.content.x + layout.content.width / 2.0) as u32;
    let below = pixel(&rgba, canvas, mid, bottom + 3)[0];
    let further = pixel(&rgba, canvas, mid, bottom + 12)[0];
    assert!(below < 235, "no shadow below the frame: {below}");
    assert!(further > below, "the shadow does not fade: {below} then {further}");
    assert_eq!(pixel(&rgba, canvas, 2, 2), [255, 255, 255]);
    assert_eq!(pixel(&rgba, canvas, mid, bottom - 3), [255, 255, 255]);
}

#[test]
fn a_canvas_drawn_into_part_of_a_larger_target() {
    let _lock = GPU_LOCK.lock().unwrap_or_else(PoisonError::into_inner);
    let Some(gpu) = gpu() else { return };
    let mut compositor = Compositor::new(gpu.device(), TARGET).unwrap();
    // A preview swapchain: 512 x 256 allocated, the 200 x 100 canvas at (50, 40).
    let target = PhysicalSize::new(512, 256);
    let region = Region {
        x: 50,
        y: 40,
        width: 200,
        height: 100,
    };
    let canvas = PhysicalSize::new(region.width, region.height);
    let mut px = [0u8, 0, 0, 255].repeat(200 * 100);
    // One red pixel at (10, 20) of the video.
    px[(20 * 200 + 10) * 4] = 255;
    let video = video(&gpu, canvas, &px);
    let scene = Scene {
        layout: Layout::new(canvas, canvas, &plain_frame()),
        shutter: None,
        clicks: &[],
        background: &black(),
        video: &video,
        cursor: None,
        extras: Extras::default(),
    };
    let rgba = render_target(&gpu, &mut compositor, &scene, target, Some(region));
    assert_eq!(
        pixel(&rgba, target, 10, 10),
        [64, 64, 64],
        "outside the region: the clear colour"
    );
    assert_eq!(pixel(&rgba, target, 300, 200), [64, 64, 64]);
    assert_eq!(
        pixel(&rgba, target, 50 + 10, 40 + 20),
        [255, 0, 0],
        "the video, offset by the region"
    );
    assert_eq!(pixel(&rgba, target, 50 + 11, 40 + 20), [0, 0, 0]);
    assert_eq!(pixel(&rgba, target, 50 + 199, 40 + 99), [0, 0, 0]);
    assert_eq!(pixel(&rgba, target, 50 + 200, 40 + 99), [64, 64, 64]);
}

#[test]
fn a_wallpaper_covers_the_canvas() {
    let _lock = GPU_LOCK.lock().unwrap_or_else(PoisonError::into_inner);
    let Some(gpu) = gpu() else { return };
    let mut compositor = Compositor::new(gpu.device(), TARGET).unwrap();
    let tiny = PhysicalSize::new(2, 2);
    let video = solid_video(&gpu, tiny, [255, 0, 0]);
    let frame = Frame {
        padding: 0.49,
        ..plain_frame()
    };
    let mut draw = |canvas, name: &str| {
        let background = Background::Wallpaper { name: name.into() };
        let scene = Scene {
            layout: Layout::new(canvas, tiny, &frame),
            shutter: None,
            clicks: &[],
            background: &background,
            video: &video,
            cursor: None,
            extras: Extras::default(),
        };
        render(&gpu, &mut compositor, &scene)
    };

    let wide = PhysicalSize::new(640, 360);
    let picture = draw(wide, "coast");
    // Pale sky at the top, deep blue at the bottom.
    let (top, bottom) = (pixel(&picture, wide, 320, 4), pixel(&picture, wide, 320, 355));
    assert!(top.iter().all(|&c| c > 180), "top {top:?}");
    assert!(bottom[2] > bottom[0] + 60, "bottom {bottom:?}");

    // On a square canvas of the same height, the middle of the same picture.
    let square = PhysicalSize::new(360, 360);
    let middle = draw(square, "coast");
    for (x, y) in [(5, 20), (100, 300), (354, 200)] {
        let (a, b) = (pixel(&middle, square, x, y), pixel(&picture, wide, x + 140, y));
        assert!((0..3).all(|c| a[c].abs_diff(b[c]) <= 3), "({x}, {y}): {a:?} and {b:?}");
    }

    assert_eq!(pixel(&draw(wide, "no-such-picture"), wide, 5, 5), [0, 0, 0]);
}

/// Black and white columns, 2 pixels wide.
fn stripes(gpu: &GpuContext, size: PhysicalSize) -> wgpu::TextureView {
    let px: Vec<u8> = (0..size.height)
        .flat_map(|_| 0..size.width)
        .flat_map(|x| if x / 2 % 2 == 0 { [255; 4] } else { [0, 0, 0, 255] })
        .collect();
    video(gpu, size, &px)
}

#[test]
fn a_blurred_area_cannot_be_read_and_the_rest_is_untouched() {
    let _lock = GPU_LOCK.lock().unwrap_or_else(PoisonError::into_inner);
    let Some(gpu) = gpu() else { return };
    let mut compositor = Compositor::new(gpu.device(), TARGET).unwrap();
    let size = PhysicalSize::new(400, 200);
    let video = stripes(&gpu, size);
    let mut draw = |blurs: Vec<BlurDraw>| {
        let scene = Scene {
            layout: Layout::new(size, size, &plain_frame()),
            shutter: None,
            clicks: &[],
            background: &black(),
            video: &video,
            cursor: None,
            extras: Extras {
                blurs,
                ..Extras::default()
            },
        };
        render(&gpu, &mut compositor, &scene)
    };
    let sharp = draw(Vec::new());
    let blurred = draw(vec![BlurDraw {
        area: [0.25, 0.25, 0.5, 0.5],
        strength: 0.0,
    }]);
    let red = |rgba: &[u8], x, y| pixel(rgba, size, x, y)[0];
    for x in 120..280 {
        // Half the light everywhere, also at the weakest setting.
        assert!(
            (184..=192).contains(&red(&blurred, x, 100)),
            "{x}: {}",
            red(&blurred, x, 100)
        );
    }
    for (x, y) in [(50, 100), (97, 100), (303, 100), (200, 47), (200, 153)] {
        assert_eq!(red(&blurred, x, y), red(&sharp, x, y), "{x}, {y}");
    }
}

#[test]
fn a_drawn_line_goes_from_point_to_point() {
    let _lock = GPU_LOCK.lock().unwrap_or_else(PoisonError::into_inner);
    let Some(gpu) = gpu() else { return };
    let mut compositor = Compositor::new(gpu.device(), TARGET).unwrap();
    let size = PhysicalSize::new(400, 200);
    let video = stripes(&gpu, size);
    let mut draw = |points: Vec<[f32; 3]>| {
        let scene = Scene {
            layout: Layout::new(size, size, &plain_frame()),
            shutter: None,
            clicks: &[],
            background: &black(),
            video: &video,
            cursor: None,
            extras: Extras {
                ink: Some(InkDraw {
                    points,
                    color: Color::rgb(0xFF, 0x3B, 0x5C),
                }),
                ..Extras::default()
            },
        };
        render(&gpu, &mut compositor, &scene)
    };
    // Two lines: nothing joins them.
    let gap = [0.0; 3];
    let rgba = draw(vec![
        gap,
        [50.0, 50.0, 8.0],
        [150.0, 50.0, 8.0],
        gap,
        [250.0, 50.0, 8.0],
        [250.0, 150.0, 8.0],
    ]);
    let ink = |x, y| pixel(&rgba, size, x, y)[..3] == [0xFF, 0x3B, 0x5C];
    for (x, y) in [(50, 50), (100, 50), (149, 52), (250, 100), (252, 149)] {
        assert!(ink(x, y), "{x}, {y}");
    }
    for (x, y) in [(200, 50), (200, 100), (100, 58), (260, 100), (250, 160)] {
        assert!(!ink(x, y), "{x}, {y}");
    }
    // As many as can be, and more.
    let many: Vec<_> = (0..1200u16).map(|i| [f32::from(i) / 4.0, 100.0, 8.0]).collect();
    let rgba = draw(many);
    assert_eq!(pixel(&rgba, size, 240, 100)[..3], [0xFF, 0x3B, 0x5C]);
}

#[test]
fn a_lens_shows_an_enlarged_picture_inside_only() {
    let _lock = GPU_LOCK.lock().unwrap_or_else(PoisonError::into_inner);
    let Some(gpu) = gpu() else { return };
    let mut compositor = Compositor::new(gpu.device(), TARGET).unwrap();
    let size = PhysicalSize::new(400, 200);
    // White right of the middle.
    let px: Vec<u8> = (0..size.height)
        .flat_map(|_| 0..size.width)
        .flat_map(|x| if x >= 210 { [255; 4] } else { [40, 40, 40, 255] })
        .collect();
    let video = video(&gpu, size, &px);
    let layout = Layout::new(size, size, &plain_frame());
    let scene = Scene {
        layout,
        shutter: None,
        clicks: &[],
        background: &black(),
        video: &video,
        cursor: None,
        extras: Extras {
            lens: Some(LensDraw {
                x: 200.0,
                y: 100.0,
                radius: 60.0,
                layout: layout.magnified(3.0, (200.0, 100.0)),
                shutter: None,
                cursor: None,
                clicks: Vec::new(),
                ink: None,
            }),
            ..Extras::default()
        },
    };
    let rgba = render(&gpu, &mut compositor, &scene);
    let red = |x, y| pixel(&rgba, size, x, y)[0];
    // The edge at 210 is seen at 230 in the glass.
    assert!(
        red(226, 100) < 60 && red(234, 100) > 250,
        "{} {}",
        red(226, 100),
        red(234, 100)
    );
    // Outside, only its shadow; far away, nothing.
    assert_eq!((red(20, 20), red(390, 100)), (40, 255));
    assert!((100..250).contains(&red(262, 100)), "{}", red(262, 100));
}

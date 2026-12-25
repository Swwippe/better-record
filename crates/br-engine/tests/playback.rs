//! Video playback end to end on the machine's GPU: a variable-frame-rate
//! fMP4 (10 MHz) made by our encoder and muxer, decoded (on the
//! graphics card when it can), brought into the wgpu device and converted to
//! RGBA.
//!
//! Every frame carries its index as binary bars and fixed colour patches, so
//! the test reads back what a seek returned and checks it exactly.

// Test helpers outside `#[test]` functions are not covered by clippy.toml's test exemptions.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic, clippy::print_stderr)]
// Synthetic frames and timestamps are small, known values.
#![allow(clippy::cast_possible_truncation, clippy::cast_sign_loss, clippy::cast_possible_wrap)]

use std::path::Path;
use std::sync::{Arc, Mutex, PoisonError};
use std::time::{Duration, Instant};

#[cfg(windows)]
use br_capture::wgc::{AdapterSelection, D3D11Device};
#[cfg(windows)]
use br_codec::mf::MfH264Encoder;
#[cfg(target_os = "linux")]
use br_codec::openh264::OpenH264Encoder as Encoder;
#[cfg(target_os = "macos")]
use br_codec::videotoolbox::VideoToolboxEncoder as Encoder;
use br_codec::{EncodedPacket, EncoderConfig};
use br_core::{MediaTime, MonoTime, PhysicalSize};
use br_engine::playback::VideoPlayback;
use br_gpu::wgpu;
use br_gpu::yuv::YuvConversion;
use br_gpu::{AdapterRequest, GpuContext, GpuError};
use br_mux::{Mp4Writer, VideoSample, VideoTrackConfig};
#[cfg(windows)]
use windows::Win32::Graphics::Direct3D11::{
    D3D11_BIND_RENDER_TARGET, D3D11_BIND_SHADER_RESOURCE, D3D11_TEXTURE2D_DESC, D3D11_USAGE_DEFAULT, ID3D11Texture2D,
};
#[cfg(windows)]
use windows::Win32::Graphics::Dxgi::Common::{DXGI_FORMAT_B8G8R8A8_UNORM, DXGI_SAMPLE_DESC};
#[cfg(windows)]
use windows::Win32::Graphics::Dxgi::{
    CreateDXGIFactory1, DXGI_MEMORY_SEGMENT_GROUP_LOCAL, DXGI_QUERY_VIDEO_MEMORY_INFO, IDXGIAdapter3, IDXGIFactory4,
};

const SIZE: PhysicalSize = PhysicalSize::new(640, 360);
const FRAMES: u32 = 150;
/// The first frame comes 50 ms after the segment origin (a late first frame).
const FIRST_FRAME_NS: i64 = 50_000_000;
/// Variable spacing, in microseconds, like a capture of moving content.
const DELTAS_US: [i64; 6] = [16_667, 8_333, 33_333, 13_889, 100_000, 20_833];
/// Index bars: 8 bars of 80 px at the bottom.
const BARS: u32 = 8;
const BAR_TOP: u32 = 280;
/// Patches in the top band: (x range, rgb).
const PATCHES: [(u32, [u8; 3]); 6] = [
    (0, [255, 0, 0]),
    (1, [0, 255, 0]),
    (2, [0, 0, 255]),
    (3, [128, 128, 128]),
    (4, [255, 255, 255]),
    (5, [16, 32, 200]),
];
const PATCH_WIDTH: u32 = 100;
const PATCH_BOTTOM: u32 = 200;

/// Tests share the process's single GPU device; the device-loss test must not
/// pull it from under the others.
static GPU_LOCK: Mutex<()> = Mutex::new(());

fn init_logs() {
    let _ = tracing_subscriber::fmt()
        .with_env_filter(
            tracing_subscriber::EnvFilter::try_from_default_env()
                .unwrap_or_else(|_| "br_engine=info,br_gpu=info,br_codec=info".into()),
        )
        .with_test_writer()
        .try_init();
}

/// The adapter to play on. BR_TEST_ADAPTER_LUID=hhhhhhhh:llllllll selects
/// one, e.g. WARP (Microsoft Basic Render Driver: software decoding, as on
/// CI runners); otherwise the default one.
fn adapter() -> AdapterRequest {
    match std::env::var("BR_TEST_ADAPTER_LUID") {
        Ok(v) => {
            let (high, low) = v.split_once(':').unwrap();
            AdapterRequest::Luid(br_gpu::Luid::from_parts(
                i32::from_str_radix(high, 16).unwrap(),
                u32::from_str_radix(low, 16).unwrap(),
            ))
        }
        Err(_) => AdapterRequest::Any,
    }
}

/// Random seeks in the scrubbing test: 400 locally, 48 on CI (software
/// decoding on WARP makes each one slow there). BR_TEST_SCRUB_STEPS overrides.
fn scrub_steps() -> u32 {
    std::env::var("BR_TEST_SCRUB_STEPS")
        .ok()
        .and_then(|v| v.parse().ok())
        .unwrap_or(if std::env::var_os("CI").is_some() { 48 } else { 400 })
}

fn frame_time(n: u32) -> MediaTime {
    let offset: i64 = (0..n).map(|i| DELTAS_US[i as usize % DELTAS_US.len()] * 1_000).sum();
    MediaTime::from_nanos(FIRST_FRAME_NS + offset)
}

/// How much later each repetition of the test video is.
fn length_ns() -> i64 {
    frame_time(FRAMES).as_nanos() - FIRST_FRAME_NS
}

fn pixels(n: u32) -> Vec<u8> {
    let (w, h) = (SIZE.width, SIZE.height);
    let mut px = Vec::with_capacity((w * h * 4) as usize);
    for y in 0..h {
        for x in 0..w {
            let [r, g, b] = if y < PATCH_BOTTOM {
                PATCHES
                    .iter()
                    .find(|(i, _)| x / PATCH_WIDTH == *i)
                    .map_or([40, 40, 40], |(_, c)| *c)
            } else if y >= BAR_TOP {
                let bit = x / (w / BARS);
                if (n >> (BARS - 1 - bit)) & 1 == 1 {
                    [255; 3]
                } else {
                    [0; 3]
                }
            } else {
                // Moving content between the two bands.
                let v = ((x + 3 * n) % 64) as u8 * 4;
                [v, 255 - v, 90]
            };
            px.extend_from_slice(&[b, g, r, 255]);
        }
    }
    px
}

/// An empty picture of the test video.
#[cfg(windows)]
fn texture(device: &D3D11Device) -> ID3D11Texture2D {
    let desc = D3D11_TEXTURE2D_DESC {
        Width: SIZE.width,
        Height: SIZE.height,
        MipLevels: 1,
        ArraySize: 1,
        Format: DXGI_FORMAT_B8G8R8A8_UNORM,
        SampleDesc: DXGI_SAMPLE_DESC { Count: 1, Quality: 0 },
        Usage: D3D11_USAGE_DEFAULT,
        BindFlags: (D3D11_BIND_RENDER_TARGET.0 | D3D11_BIND_SHADER_RESOURCE.0) as u32,
        ..Default::default()
    };
    let mut source: Option<ID3D11Texture2D> = None;
    // SAFETY: valid descriptor, no initial data.
    unsafe { device.device().CreateTexture2D(&desc, None, Some(&mut source)) }.unwrap();
    source.unwrap()
}

/// Encodes the test video with our encoder and muxer (as a recording does).
fn make_video(path: &Path) {
    make_long_video(path, 1);
}

/// The packets of the test video, and its parameter sets if the encoder gives
/// them apart.
#[cfg(windows)]
fn encoded() -> (Vec<EncodedPacket>, Option<Vec<u8>>) {
    let device = D3D11Device::create(&AdapterSelection::Default).unwrap();
    let origin = MonoTime::from_nanos(10_000_000_000);
    let config = EncoderConfig::new(SIZE, 60);
    let mut encoder = MfH264Encoder::new(Arc::clone(&device), &config, origin).unwrap();
    let source = texture(&device);

    let mut packets = Vec::new();
    for n in 0..FRAMES {
        let px = pixels(n);
        // SAFETY: `px` holds SIZE BGRA pixels with a row pitch of width * 4.
        unsafe {
            device
                .immediate_context()
                .UpdateSubresource(&source, 0, None, px.as_ptr().cast(), SIZE.width * 4, 0);
        }
        let pts = MonoTime::from_nanos(origin.as_nanos() + frame_time(n).as_nanos() as u64);
        let deadline = Instant::now() + Duration::from_secs(5);
        while encoder.encode(&source, SIZE, pts).unwrap() != br_codec::Submitted::Queued {
            assert!(Instant::now() < deadline, "frame {n} not queued");
            packets.extend(encoder.packets());
            std::thread::sleep(Duration::from_millis(2));
        }
        packets.extend(encoder.packets());
    }
    let avcc = encoder.avcc();
    let (rest, _) = encoder.finish().unwrap();
    packets.extend(rest);
    (packets, avcc)
}

#[cfg(not(windows))]
fn encoded() -> (Vec<EncodedPacket>, Option<Vec<u8>>) {
    let mut encoder = Encoder::new(&EncoderConfig::new(SIZE, 60), MonoTime::from_nanos(0)).unwrap();
    let mut packets = Vec::new();
    for n in 0..FRAMES {
        let queued = encoder.encode_waiting(&pixels(n), SIZE.width as usize * 4, SIZE, frame_time(n), &|| false);
        assert!(queued.unwrap());
        packets.extend(encoder.packets());
    }
    packets.extend(encoder.finish().unwrap().0);
    (packets, None)
}

/// The test video `repeats` times, one after the other.
fn make_long_video(path: &Path, repeats: u32) {
    let (packets, avcc) = encoded();
    assert_eq!(packets.len(), FRAMES as usize);
    let avcc = avcc.or_else(|| {
        let (sps, pps) = br_mux::h264::parameter_sets(&packets[0].data)?;
        br_mux::h264::avc_decoder_configuration_record(sps, pps).ok()
    });
    let mut mux = Mp4Writer::create(path, &VideoTrackConfig::new(avcc.unwrap(), 60)).unwrap();
    for repeat in 0..repeats {
        let later = |t: MediaTime| MediaTime::from_nanos(t.as_nanos() + i64::from(repeat) * length_ns());
        for p in &packets {
            mux.write(&VideoSample {
                pts: later(p.pts),
                dts: later(p.dts),
                keyframe: p.keyframe,
                annex_b: &p.data,
            })
            .unwrap();
        }
    }
    let mux = mux.finish().unwrap();
    eprintln!(
        "test video: {} frames, {} keyframes, {} fragments",
        FRAMES,
        packets.iter().filter(|p| p.keyframe).count(),
        mux.fragments
    );
    assert!(mux.fragments >= 3, "the test needs several GOPs");
}

fn video() -> (tempfile::TempDir, std::path::PathBuf) {
    init_logs();
    let tmp = tempfile::tempdir().unwrap();
    let path = tmp.path().join("screen.mp4");
    make_video(&path);
    (tmp, path)
}

/// RGBA bytes of `texture` (tight rows).
fn read_back(gpu: &GpuContext, texture: &wgpu::Texture) -> Vec<u8> {
    let (w, h) = (texture.width(), texture.height());
    let padded = (w * 4).div_ceil(wgpu::COPY_BYTES_PER_ROW_ALIGNMENT) * wgpu::COPY_BYTES_PER_ROW_ALIGNMENT;
    let buffer = gpu.device().create_buffer(&wgpu::BufferDescriptor {
        label: Some("test read-back"),
        size: u64::from(padded * h),
        usage: wgpu::BufferUsages::COPY_DST | wgpu::BufferUsages::MAP_READ,
        mapped_at_creation: false,
    });
    let mut encoder = gpu
        .device()
        .create_command_encoder(&wgpu::CommandEncoderDescriptor::default());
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
    gpu.queue().submit([encoder.finish()]);
    buffer.slice(..).map_async(wgpu::MapMode::Read, |r| r.unwrap());
    gpu.device().poll(wgpu::PollType::wait_indefinitely()).unwrap();
    let data = buffer.slice(..).get_mapped_range().unwrap();
    let mut out = Vec::with_capacity((w * h * 4) as usize);
    for row in data.chunks(padded as usize).take(h as usize) {
        out.extend_from_slice(&row[..(w * 4) as usize]);
    }
    out
}

fn pixel(rgba: &[u8], x: u32, y: u32) -> [u8; 3] {
    let i = ((y * SIZE.width + x) * 4) as usize;
    [rgba[i], rgba[i + 1], rgba[i + 2]]
}

/// The frame index encoded in the bars.
fn index_of(rgba: &[u8]) -> u32 {
    let bar = SIZE.width / BARS;
    (0..BARS).fold(0, |n, b| {
        let [r, g, bl] = pixel(rgba, b * bar + bar / 2, (BAR_TOP + SIZE.height) / 2);
        let lit = u32::from(r) + u32::from(g) + u32::from(bl) > 3 * 128;
        (n << 1) | u32::from(lit)
    })
}

fn shown(playback: &mut VideoPlayback, time: MediaTime) -> u32 {
    playback.frame_at(time).unwrap();
    let gpu = Arc::clone(playback.gpu().unwrap());
    let texture = playback.frame_at(time).unwrap().clone();
    index_of(&read_back(&gpu, &texture))
}

/// Only told by Windows.
#[cfg(not(windows))]
fn video_memory(_gpu: &GpuContext) -> u64 {
    0
}

/// Local video memory used by this process on the adapter.
#[cfg(windows)]
fn video_memory(gpu: &GpuContext) -> u64 {
    let luid = gpu.info().luid.unwrap();
    // SAFETY: plain factory creation and adapter lookup.
    let factory: IDXGIFactory4 = unsafe { CreateDXGIFactory1() }.unwrap();
    let luid = windows::Win32::Foundation::LUID {
        LowPart: (luid.0 & 0xFFFF_FFFF) as u32,
        HighPart: (luid.0 >> 32) as i32,
    };
    // SAFETY: as above.
    let adapter: IDXGIAdapter3 = unsafe { factory.EnumAdapterByLuid(luid) }.unwrap();
    let mut info = DXGI_QUERY_VIDEO_MEMORY_INFO::default();
    // SAFETY: valid out-pointer.
    unsafe { adapter.QueryVideoMemoryInfo(0, DXGI_MEMORY_SEGMENT_GROUP_LOCAL, &mut info) }.unwrap();
    info.CurrentUsage
}

#[test]
fn seeking_and_scrubbing_return_the_exact_frame_without_leaking() {
    let _gpu = GPU_LOCK.lock().unwrap_or_else(PoisonError::into_inner);
    let (_tmp, path) = video();
    let mut playback = VideoPlayback::open(&path, adapter()).unwrap();
    eprintln!(
        "decoder: {}, GPU: {}",
        if playback.hardware_decoding().unwrap() {
            "hardware"
        } else {
            "software"
        },
        playback.gpu().unwrap().info().name
    );
    let times = playback.frame_times();
    assert_eq!(times.len(), FRAMES as usize);
    // The exact 10 MHz times that were written, first frame late.
    for (n, t) in times.iter().enumerate() {
        assert_eq!(*t, frame_time(n as u32));
    }

    // Before the first frame: the first frame. Between frames: the earlier one.
    assert_eq!(shown(&mut playback, MediaTime::ZERO), 0);
    for n in 0..FRAMES {
        let t = frame_time(n);
        assert_eq!(shown(&mut playback, t), n, "at the time of frame {n}");
        let next = frame_time(n + 1);
        let between = MediaTime::from_nanos(t.as_nanos() + (next.as_nanos() - t.as_nanos()) / 2);
        assert_eq!(shown(&mut playback, between), n, "between frames {n} and {}", n + 1);
        assert!(playback.frames_held() <= 1);
    }
    let played = playback.stats();
    assert!(played.reader.sequential > 0, "{played:?}");

    // Scrubbing: random positions, backwards and forwards.
    let gpu = Arc::clone(playback.gpu().unwrap());
    let before = video_memory(&gpu);
    let mut state = 0x2545_F491_4F6C_DD1D_u64;
    for i in 0..scrub_steps() {
        state ^= state << 13;
        state ^= state >> 7;
        state ^= state << 17;
        let n = (state % u64::from(FRAMES)) as u32;
        assert_eq!(shown(&mut playback, frame_time(n)), n, "scrub step {i} to frame {n}");
        assert!(playback.frames_held() <= 1, "decoder surfaces held after step {i}");
    }
    let after = video_memory(&gpu);
    let stats = playback.stats();
    eprintln!("{stats:#?}\nvideo memory {} -> {} MB", before >> 20, after >> 20);
    assert!(stats.reader.seeks > 0 && stats.reader.sequential > 0);
    assert_eq!(stats.import.cpu_waits, 0);
    assert!(
        after <= before + 32 * 1024 * 1024,
        "video memory grew by {} MB while scrubbing",
        (after.saturating_sub(before)) >> 20
    );
}

#[test]
fn colours_come_out_as_bt709_limited_range() {
    let _gpu = GPU_LOCK.lock().unwrap_or_else(PoisonError::into_inner);
    let (_tmp, path) = video();
    let mut playback = VideoPlayback::open(&path, adapter()).unwrap();
    // From the `colr` box the muxer wrote.
    assert_eq!(playback.conversion(), Some(YuvConversion::BT709_LIMITED));
    let gpu = Arc::clone(playback.gpu().unwrap());
    let rgba = read_back(&gpu, &playback.frame_at(frame_time(40)).unwrap().clone());
    for (i, want) in PATCHES {
        // The middle of each patch, away from chroma bleeding at the edges.
        let got = pixel(&rgba, i * PATCH_WIDTH + PATCH_WIDTH / 2, PATCH_BOTTOM / 2);
        let worst = got.iter().zip(want).map(|(g, w)| g.abs_diff(w)).max().unwrap();
        eprintln!("patch {i}: want {want:?}, got {got:?}");
        assert!(worst <= 6, "patch {i}: want {want:?}, got {got:?}");
    }
}

#[test]
fn a_lost_device_is_rebuilt_and_playback_continues() {
    let _gpu = GPU_LOCK.lock().unwrap_or_else(PoisonError::into_inner);
    let (_tmp, path) = video();
    let mut playback = VideoPlayback::open(&path, adapter()).unwrap();
    assert_eq!(shown(&mut playback, frame_time(30)), 30);
    let (generation, luid, lost) = {
        let lost = playback.gpu().unwrap();
        lost.simulate_device_loss();
        assert!(lost.is_lost());
        assert!(matches!(lost.check(), Err(GpuError::DeviceLost(_))));
        (lost.info().generation, lost.info().luid, Arc::downgrade(lost))
    };
    // No reference to the lost device is kept here: D3D12 has one device per
    // adapter and process, so a new one on the same adapter can only be
    // created once every reference to the removed one is gone.

    // Next frame: the loss is detected, everything is rebuilt, the frame is right.
    assert_eq!(shown(&mut playback, frame_time(90)), 90);
    assert!(lost.upgrade().is_none(), "the lost device is still referenced");
    let rebuilt = playback.gpu().unwrap();
    assert!(rebuilt.info().generation > generation);
    assert_eq!(rebuilt.info().luid, luid, "rebuilt on another adapter");
    assert!(!rebuilt.is_lost());
    assert_eq!(playback.stats().rebuilds, 1);
    // The process device is the new one.
    assert!(Arc::ptr_eq(&GpuContext::acquire(adapter()).unwrap(), rebuilt));
    // Seeking backwards still works on the new device.
    assert_eq!(shown(&mut playback, frame_time(5)), 5);
}

#[test]
fn playback_uses_the_process_gpu_device() {
    let _gpu = GPU_LOCK.lock().unwrap_or_else(PoisonError::into_inner);
    let (_tmp, path) = video();
    let first = VideoPlayback::open(&path, adapter()).unwrap();
    let second = VideoPlayback::open(&path, adapter()).unwrap();
    let shared = GpuContext::acquire(adapter()).unwrap();
    assert!(Arc::ptr_eq(first.gpu().unwrap(), &shared));
    assert!(Arc::ptr_eq(second.gpu().unwrap(), &shared));
    // Asking for the same adapter by LUID also returns it.
    let Some(luid) = shared.info().luid else {
        return;
    };
    assert!(Arc::ptr_eq(
        &GpuContext::acquire(AdapterRequest::Luid(luid)).unwrap(),
        &shared
    ));
    // Another adapter while this device is alive: refused, never a second device.
    let other = br_gpu::Luid(luid.0 ^ 1);
    assert!(matches!(
        GpuContext::acquire(AdapterRequest::Luid(other)),
        Err(GpuError::AdapterInUse { .. })
    ));
}

/// The body of the first box at `path` inside `data`.
fn mp4_box<'a>(mut data: &'a [u8], path: &[&[u8; 4]]) -> &'a [u8] {
    for kind in path {
        data = loop {
            let size = be32(data, 0) as usize;
            assert!(size >= 8 && size <= data.len(), "no {kind:?} box");
            if &data[4..8] == *kind {
                break &data[8..size];
            }
            data = &data[size..];
        };
    }
    data
}

fn be32(data: &[u8], at: usize) -> u32 {
    u32::from_be_bytes(data[at..at + 4].try_into().unwrap())
}

/// Samples of an exported file, found through its index, in Annex B.
fn exported_samples(file: &[u8]) -> (Vec<u8>, Vec<(bool, Vec<u8>)>) {
    let stbl = mp4_box(file, &[b"moov", b"trak", b"mdia", b"minf", b"stbl"]);
    let table = |kind| mp4_box(stbl, &[kind]);
    let (sizes, runs, chunks, sync) = (table(b"stsz"), table(b"stsc"), table(b"co64"), table(b"stss"));
    let keyframes: Vec<u32> = (0..be32(sync, 4) as usize).map(|i| be32(sync, 8 + i * 4)).collect();
    let runs: Vec<(u32, u32)> = (0..be32(runs, 4) as usize)
        .map(|i| (be32(runs, 8 + i * 12), be32(runs, 12 + i * 12)))
        .collect();
    let mut samples = Vec::new();
    for chunk in 0..be32(chunks, 4) as usize {
        let mut at =
            ((u64::from(be32(chunks, 8 + chunk * 8)) << 32) | u64::from(be32(chunks, 12 + chunk * 8))) as usize;
        let run = runs.iter().rfind(|r| r.0 as usize <= chunk + 1).unwrap();
        for _ in 0..run.1 {
            let size = be32(sizes, 12 + samples.len() * 4) as usize;
            let mut sample = &file[at..at + size];
            at += size;
            let mut annex_b = Vec::new();
            while !sample.is_empty() {
                let length = be32(sample, 0) as usize;
                annex_b.extend_from_slice(&[0, 0, 0, 1]);
                annex_b.extend_from_slice(&sample[4..4 + length]);
                sample = &sample[4 + length..];
            }
            samples.push((keyframes.contains(&(samples.len() as u32 + 1)), annex_b));
        }
    }
    assert_eq!(samples.len(), be32(sizes, 8) as usize);
    // 8 bytes of stsd, 86 of avc1, then avcC.
    let avcc = mp4_box(&table(b"stsd")[8 + 86..], &[b"avcC"]).to_vec();
    (avcc, samples)
}

/// What the video is exported from, without cursor or sound.
fn source(root: &Path, video: &Path) -> br_engine::export::ExportSource {
    br_engine::export::ExportSource {
        root: root.to_path_buf(),
        video: video.to_path_buf(),
        webcam: None,
        segment: br_project::SegmentId::from_index(0),
        duration: MediaTime::from_nanos(1_500_000_000),
        initial_geometry: br_project::schema::CaptureGeometry {
            rect: br_core::PhysicalRect::new(0, 0, SIZE.width, SIZE.height),
            scale: br_core::ScaleFactor::new(1.0).unwrap(),
        },
        geometry: br_project::tracks::GeometryTrack::default(),
        events: Arc::from([]),
        cursors: br_project::tracks::CursorIndex::default(),
        sounds: br_audio::mix::Tracks::default(),
    }
}

/// Nothing but the video, at its own size.
fn plain_edit() -> br_project::schema::Edit {
    use br_project::schema::{Aspect, Background, Edit, Frame, Shadow};
    let mut edit = Edit::default();
    edit.canvas.aspect = Aspect::Source;
    edit.canvas.background = Background::Solid {
        color: br_project::color::Color::rgb(0, 0, 0),
    };
    edit.canvas.frame = Frame {
        padding: 0.0,
        corner_radius: 0.0,
        shadow: Shadow {
            opacity: 0.0,
            ..edit.canvas.frame.shadow
        },
        ..edit.canvas.frame
    };
    edit
}

/// An exported 60 fps file as a recording, which the playback reads.
fn reopen(file: &[u8], dir: &Path) -> (VideoPlayback, usize) {
    let (avcc, samples) = exported_samples(file);
    let again = dir.join("again.mp4");
    let mut mux = Mp4Writer::create(&again, &VideoTrackConfig::new(avcc, 60)).unwrap();
    for (n, (keyframe, annex_b)) in samples.iter().enumerate() {
        let time = MediaTime::from_nanos(n as i64 * 1_000_000_000 / 60);
        mux.write(&VideoSample {
            pts: time,
            dts: time,
            keyframe: *keyframe,
            annex_b,
        })
        .unwrap();
    }
    mux.finish().unwrap();
    (VideoPlayback::open(&again, adapter()).unwrap(), samples.len())
}

#[test]
fn an_export_follows_the_cuts_and_has_the_sound() {
    use br_audio::wav::WavWriter;
    use br_engine::export::{ExportControl, ExportSettings, export};
    use br_project::schema::Clip;
    use br_project::{ItemId, Timeline};

    let _gpu = GPU_LOCK.lock().unwrap_or_else(PoisonError::into_inner);
    let (tmp, path) = video();
    let _on_adapter = GpuContext::acquire(adapter()).unwrap();
    // A short beep every tenth of a second, higher each time.
    let sound = tmp.path().join("system.wav");
    let samples: Vec<f32> = (0..72_000u32)
        .flat_map(|n| {
            let (beep, t) = (n / 4800, f64::from(n % 4800) / 48_000.0);
            let v = if t < 0.03 {
                (t * f64::from(400 + beep * 200) * std::f64::consts::TAU).sin() * 0.5
            } else {
                0.0
            };
            [v as f32; 2]
        })
        .collect();
    let mut w = WavWriter::create(&sound, 2).unwrap();
    w.write(&samples).unwrap();
    drop(w);
    let mut source = source(tmp.path(), &path);
    source.sounds.system = Some(sound);
    let mut edit = plain_edit();
    edit.clips = [(100, 500, 1.0), (900, 1500, 2.0)]
        .map(|(from, to, speed)| Clip {
            id: ItemId::new(),
            segment: source.segment,
            src_in: MediaTime::from_nanos(from * 1_000_000),
            src_out: MediaTime::from_nanos(to * 1_000_000),
            speed,
        })
        .to_vec();
    let destination = tmp.path().join("out.mp4");
    let settings = ExportSettings { size: SIZE, fps: 60 };
    let summary = export(&source, &edit, settings, &destination, &ExportControl::default())
        .unwrap()
        .unwrap();
    // 400 ms, then 600 ms twice as fast.
    assert_eq!(summary.mux.frames, 42);
    assert!(summary.mux.index_first);
    if let Some(keep) = std::env::var_os("BR_TEST_KEEP_EXPORT") {
        std::fs::copy(&destination, keep).unwrap();
    }

    let file = std::fs::read(&destination).unwrap();
    let (mut exported, frames) = reopen(&file, tmp.path());
    assert_eq!(frames, 42);
    let timeline = Timeline::new(&edit.clips, source.segment, source.duration);
    for n in 0..frames {
        let time = MediaTime::from_nanos(n as i64 * 1_000_000_000 / 60);
        let then = timeline.to_source(time);
        let shown_then = (0..FRAMES).rfind(|i| frame_time(*i) <= then).unwrap_or(0);
        let halfway = MediaTime::from_nanos(time.as_nanos() + 8_000_000);
        assert_eq!(shown(&mut exported, halfway), shown_then, "exported frame {n}");
    }

    // The sound track: its real length, and packets that are where it says.
    let find = |kind: &[u8; 4]| file.windows(4).rposition(|w| w == kind).unwrap() + 4;
    let edit_list = &file[find(b"elst") + 4..];
    assert_eq!([be32(edit_list, 0), be32(edit_list, 4)], [1, 700]);
    let sizes = &file[find(b"stsz") + 4..];
    let packets = be32(sizes, 4);
    assert!((33..=36).contains(&packets), "{packets} packets");
    let bytes: u32 = (0..packets as usize).map(|i| be32(sizes, 8 + 4 * i)).sum();
    assert!(bytes > 4000, "{bytes} bytes of sound");
}

#[test]
fn an_export_holds_every_frame_and_replaces_only_when_complete() {
    use br_engine::export::{ExportControl, ExportSettings, export};

    let _gpu = GPU_LOCK.lock().unwrap_or_else(PoisonError::into_inner);
    let (tmp, path) = video();
    // Export opens the default adapter's device, or the one in use.
    let _on_adapter = GpuContext::acquire(adapter()).unwrap();
    let source = source(tmp.path(), &path);
    let edit = plain_edit();
    let settings = ExportSettings { size: SIZE, fps: 60 };
    let destination = tmp.path().join("out.mp4");

    std::fs::write(&destination, b"before").unwrap();
    let cancelled = ExportControl::default();
    cancelled.cancel();
    assert!(
        export(&source, &edit, settings, &destination, &cancelled)
            .unwrap()
            .is_none()
    );
    assert_eq!(std::fs::read(&destination).unwrap(), b"before");

    // It waits while something is recorded, and then goes on.
    let control = ExportControl::default();
    control.set_paused(true);
    let summary = std::thread::scope(|scope| {
        let work = scope.spawn(|| export(&source, &edit, settings, &destination, &control));
        std::thread::sleep(Duration::from_millis(800));
        assert_eq!((control.progress().0, work.is_finished()), (0, false));
        control.set_paused(false);
        work.join().unwrap().unwrap().unwrap()
    });
    eprintln!("{summary:?}");
    assert_eq!(control.progress(), (90, 90));
    assert_eq!(summary.mux.frames, 90);
    assert!(summary.mux.index_first);
    // Nothing left behind.
    assert!(
        !std::fs::read_dir(tmp.path())
            .unwrap()
            .any(|f| f.unwrap().file_name().to_string_lossy().ends_with(".part"))
    );

    let file = std::fs::read(&destination).unwrap();
    let time = |n: usize| MediaTime::from_nanos(n as i64 * 1_000_000_000 / 60);
    let (mut exported, frames) = reopen(&file, tmp.path());
    for n in 0..frames {
        let shown_then = (0..FRAMES).rfind(|i| frame_time(*i) <= time(n)).unwrap_or(0);
        // Halfway: the file's times are rounded to 100 ns.
        let halfway = MediaTime::from_nanos(time(n).as_nanos() + 8_000_000);
        assert_eq!(shown(&mut exported, halfway), shown_then, "exported frame {n}");
    }
    let gpu = Arc::clone(exported.gpu().unwrap());
    let rgba = read_back(&gpu, &exported.frame_at(time(40)).unwrap().clone());
    for (i, colour) in PATCHES {
        let got = pixel(&rgba, i * PATCH_WIDTH + PATCH_WIDTH / 2, PATCH_BOTTOM / 2);
        for (g, c) in got.iter().zip(colour) {
            // Encoded twice.
            assert!(g.abs_diff(c) <= 5, "patch {i}: {got:?}, expected {colour:?}");
        }
    }
}

/// The memory of a webcam's picture, and how to fill it.
#[cfg(windows)]
struct Film(Arc<D3D11Device>, ID3D11Texture2D);
#[cfg(target_os = "linux")]
struct Film(Vec<u8>);
#[cfg(target_os = "macos")]
struct Film(objc2_core_foundation::CFRetained<br_codec::webcam::Image>);

#[cfg(windows)]
impl Film {
    fn new(device: br_codec::webcam::Device) -> Self {
        let texture = texture(&device);
        Self(device, texture)
    }

    fn show(&mut self, px: &[u8]) -> &br_codec::webcam::Image {
        // SAFETY: `px` holds SIZE BGRA pixels with a row pitch of width * 4.
        unsafe {
            self.0
                .immediate_context()
                .UpdateSubresource(&self.1, 0, None, px.as_ptr().cast(), SIZE.width * 4, 0);
        }
        &self.1
    }
}

#[cfg(target_os = "linux")]
impl Film {
    fn new(_: br_codec::webcam::Device) -> Self {
        Self(Vec::new())
    }

    fn show(&mut self, px: &[u8]) -> &br_codec::webcam::Image {
        self.0 = px.to_vec();
        &self.0
    }
}

#[cfg(target_os = "macos")]
impl Film {
    fn new(_: br_codec::webcam::Device) -> Self {
        use std::ptr::NonNull;

        use objc2_core_video::{CVPixelBufferCreate, kCVPixelFormatType_32BGRA};
        let (width, height) = (SIZE.width as usize, SIZE.height as usize);
        let mut buffer = std::ptr::null_mut();
        let place = NonNull::from(&mut buffer);
        // SAFETY: a valid size, format and place for the result.
        let status = unsafe { CVPixelBufferCreate(None, width, height, kCVPixelFormatType_32BGRA, None, place) };
        assert_eq!(status, 0);
        // SAFETY: created above, and owned by us.
        Self(unsafe { objc2_core_foundation::CFRetained::from_raw(NonNull::new(buffer).unwrap()) })
    }

    fn show(&mut self, px: &[u8]) -> &br_codec::webcam::Image {
        use objc2_core_video::{
            CVPixelBufferGetBaseAddress, CVPixelBufferGetBytesPerRow, CVPixelBufferLockBaseAddress,
            CVPixelBufferLockFlags, CVPixelBufferUnlockBaseAddress,
        };
        let flags = CVPixelBufferLockFlags(0);
        // SAFETY: a valid buffer, unlocked below.
        assert_eq!(unsafe { CVPixelBufferLockBaseAddress(&self.0, flags) }, 0);
        let stride = CVPixelBufferGetBytesPerRow(&self.0);
        let start = CVPixelBufferGetBaseAddress(&self.0).cast::<u8>();
        // SAFETY: the memory of the buffer, while it is locked.
        let bytes = unsafe { std::slice::from_raw_parts_mut(start, stride * SIZE.height as usize) };
        let row = SIZE.width as usize * 4;
        for (to, from) in bytes.chunks_mut(stride).zip(px.chunks(row)) {
            to[..row].copy_from_slice(from);
        }
        // SAFETY: locked above.
        unsafe { CVPixelBufferUnlockBaseAddress(&self.0, flags) };
        &self.0
    }
}

/// A webcam that films the test video, one picture every 20 ms, and is
/// unplugged after `left` pictures.
struct FakeWebcam {
    film: Film,
    left: u32,
    /// When each picture was taken.
    taken: std::sync::Arc<std::sync::Mutex<Vec<MonoTime>>>,
}

impl br_codec::webcam::PictureSource for FakeWebcam {
    fn size(&self) -> PhysicalSize {
        SIZE
    }

    fn fps(&self) -> u32 {
        30
    }

    fn next_picture(&mut self) -> Result<Option<(&br_codec::webcam::Image, MonoTime)>, br_codec::CodecError> {
        use br_core::MonotonicClock;
        self.left = self
            .left
            .checked_sub(1)
            .ok_or(br_codec::CodecError::Unsupported("unplugged"))?;
        std::thread::sleep(Duration::from_millis(20));
        let now = br_platform::SystemClock.now();
        self.taken.lock().unwrap().push(now);
        Ok(Some((self.film.show(&pixels(7)), now)))
    }
}

#[test]
fn a_webcam_is_recorded_from_the_origin_until_it_is_unplugged() {
    use br_core::MonotonicClock;
    use br_engine::webcam::WebcamRecorder;

    let _gpu = GPU_LOCK.lock().unwrap_or_else(PoisonError::into_inner);
    init_logs();
    let tmp = tempfile::tempdir().unwrap();
    let record = |name: &str, left| {
        let path = tmp.path().join(name);
        let taken = std::sync::Arc::default();
        let log = std::sync::Arc::clone(&taken);
        let open = move |device: br_codec::webcam::Device| {
            Ok(FakeWebcam {
                film: Film::new(device),
                left,
                taken: log,
            })
        };
        let (webcam, track) = WebcamRecorder::prepare_source(open, path.clone()).unwrap();
        assert_eq!((track.size, track.fps), (SIZE, 30));
        // Pictures taken before the origin are not kept.
        std::thread::sleep(Duration::from_millis(200));
        let origin = br_platform::SystemClock.now();
        webcam.begin(origin);
        std::thread::sleep(Duration::from_millis(1000));
        (webcam, path, origin, taken)
    };
    let (webcam, path, origin, taken) = record("whole.mp4", u32::MAX);
    assert!(!webcam.is_lost());
    webcam.stop().unwrap();
    let mut playback = VideoPlayback::open(&path, adapter()).unwrap();
    let times = playback.frame_times();
    assert!((6..=60).contains(&times.len()), "{} pictures", times.len());
    // It starts with the first picture taken from the origin on, or with the
    // next one if that one was being taken when the recording began.
    let since: Vec<_> = taken
        .lock()
        .unwrap()
        .iter()
        .filter(|t| **t >= origin)
        .map(|t| t.media_time_since(origin))
        .collect();
    let first = times[0].as_nanos();
    assert!(
        since[..2].iter().any(|t| (t.as_nanos() - first).abs() < 1_000_000),
        "{first} is none of {:?}",
        &since[..2]
    );
    assert_eq!(shown(&mut playback, times[times.len() / 2]), 7);
    drop(playback);

    // Unplugged: what was filmed can be played.
    let (webcam, path, ..) = record("lost.mp4", 40);
    let deadline = std::time::Instant::now() + Duration::from_secs(10);
    while !webcam.is_lost() && std::time::Instant::now() < deadline {
        std::thread::sleep(Duration::from_millis(20));
    }
    assert!(webcam.is_lost());
    webcam.stop().unwrap_err();
    let playback = VideoPlayback::open(&path, adapter()).unwrap();
    assert!(playback.frame_times().len() >= 5);
}

/// With a virtual camera (v4l2loopback), or a real one.
#[cfg(target_os = "linux")]
#[test]
fn a_camera_of_the_system_is_recorded() {
    use br_core::MonotonicClock;
    use br_engine::webcam::{WebcamRecorder, webcams};

    if std::env::var_os("BR_TEST_V4L2").is_none() {
        eprintln!("skipped: BR_TEST_V4L2 is not set");
        return;
    }
    let _gpu = GPU_LOCK.lock().unwrap_or_else(PoisonError::into_inner);
    init_logs();
    let cameras = webcams().unwrap();
    eprintln!("{cameras:?}");
    let tmp = tempfile::tempdir().unwrap();
    let path = tmp.path().join("webcam.mp4");
    let (webcam, track) = WebcamRecorder::prepare(&cameras[0].id, path.clone()).unwrap();
    eprintln!("{track:?}");
    webcam.begin(br_platform::SystemClock.now());
    std::thread::sleep(Duration::from_secs(2));
    webcam.stop().unwrap();
    let mut playback = VideoPlayback::open(&path, adapter()).unwrap();
    let times = playback.frame_times();
    let expected = track.fps as usize * 2;
    assert!(
        times.len() * 2 > expected && times.len() <= expected + 5,
        "{} pictures for {expected}",
        times.len()
    );
    // Colour bars: a picture that was read wrongly would be all alike.
    let texture = playback.frame_at(times[times.len() / 2]).unwrap().clone();
    let gpu = Arc::clone(playback.gpu().unwrap());
    let mut colours: Vec<_> = read_back(&gpu, &texture)
        .chunks_exact(4)
        .map(|p| [p[0] >> 6, p[1] >> 6, p[2] >> 6])
        .collect();
    colours.sort_unstable();
    colours.dedup();
    assert!(colours.len() >= 6, "{colours:?}");
}

#[test]
fn a_webcam_that_does_not_open_says_why() {
    let tmp = tempfile::tempdir().unwrap();
    let refused = |_| -> Result<FakeWebcam, _> { Err(br_codec::CodecError::Unsupported("in use").into()) };
    let e = br_engine::webcam::WebcamRecorder::prepare_source(refused, tmp.path().join("x.mp4")).unwrap_err();
    assert!(e.to_string().contains("in use"), "{e}");
}

#[test]
fn an_export_shows_the_webcam_in_its_corner() {
    use br_engine::export::{ExportControl, ExportSettings, export};

    let _gpu = GPU_LOCK.lock().unwrap_or_else(PoisonError::into_inner);
    let (tmp, path) = video();
    let _on_adapter = GpuContext::acquire(adapter()).unwrap();
    let mut source = source(tmp.path(), &path);
    source.webcam = Some(path.clone());
    source.duration = MediaTime::from_nanos(400_000_000);
    let mut edit = plain_edit();
    edit.webcam.size = 0.5;
    edit.webcam.roundness = 0.0;
    // Half the canvas's height, 4 % from the bottom right: this is 250 pixels
    // into the webcam's picture (blue), or 390 in a mirror (grey).
    let at = (501, 216);
    for (mirror, expected) in [(false, [0, 0, 255]), (true, [128, 128, 128])] {
        edit.webcam.mirror = mirror;
        let destination = tmp.path().join("out.mp4");
        export(
            &source,
            &edit,
            ExportSettings { size: SIZE, fps: 60 },
            &destination,
            &ExportControl::default(),
        )
        .unwrap()
        .unwrap();
        let again = tempfile::tempdir().unwrap();
        let (mut exported, _) = reopen(&std::fs::read(&destination).unwrap(), again.path());
        let gpu = Arc::clone(exported.gpu().unwrap());
        let frame = exported.frame_at(MediaTime::from_nanos(200_000_000)).unwrap().clone();
        let rgba = read_back(&gpu, &frame);
        let i = ((at.1 * SIZE.width + at.0) * 4) as usize;
        for c in 0..3 {
            assert!(
                (i32::from(rgba[i + c]) - expected[c]).abs() <= 8,
                "mirror {mirror}: {:?} instead of {expected:?}",
                &rgba[i..i + 3]
            );
        }
    }
}

#[test]
fn an_export_shows_the_caption_that_is_said() {
    use br_engine::export::{ExportControl, ExportSettings, export};
    use br_project::schema::CaptionLine;

    let _gpu = GPU_LOCK.lock().unwrap_or_else(PoisonError::into_inner);
    let (tmp, path) = video();
    let _on_adapter = GpuContext::acquire(adapter()).unwrap();
    let mut source = source(tmp.path(), &path);
    source.duration = MediaTime::from_nanos(800_000_000);
    let mut edit = plain_edit();
    edit.captions.size = 0.1;
    edit.captions.lines.push(CaptionLine {
        id: br_project::ItemId::new(),
        segment: br_project::SegmentId::from_index(0),
        start: MediaTime::from_nanos(400_000_000),
        end: MediaTime::from_nanos(800_000_000),
        text: "Bonjour à tous, voilà l'écran".into(),
    });
    let destination = tmp.path().join("out.mp4");
    let settings = ExportSettings { size: SIZE, fps: 60 };
    export(&source, &edit, settings, &destination, &ExportControl::default())
        .unwrap()
        .unwrap();
    if let Some(copy) = std::env::var_os("BR_TEST_KEEP_EXPORT") {
        std::fs::copy(&destination, copy).unwrap();
    }
    let again = tempfile::tempdir().unwrap();
    let (mut exported, _) = reopen(&std::fs::read(&destination).unwrap(), again.path());
    let gpu = Arc::clone(exported.gpu().unwrap());
    // The top of the plate, above the index bars: bright without a caption.
    let mut dark = |ms: i64| {
        let frame = exported
            .frame_at(MediaTime::from_nanos(ms * 1_000_000))
            .unwrap()
            .clone();
        let rgba = read_back(&gpu, &frame);
        let row = &rgba[(276 * SIZE.width * 4) as usize..(277 * SIZE.width * 4) as usize];
        row.chunks(4).filter(|p| p[0].max(p[1]).max(p[2]) < 110).count()
    };
    let (before, during) = (dark(200), dark(600));
    eprintln!("dark pixels: {before} before, {during} during");
    assert!(during > before + 100, "{before} then {during}");
}

/// Memory this process has allocated.
#[cfg(target_os = "linux")]
fn private_memory() -> u64 {
    let status = std::fs::read_to_string("/proc/self/status").unwrap();
    let line = status.lines().find_map(|l| l.strip_prefix("RssAnon:")).unwrap();
    line.trim().trim_end_matches(" kB").parse::<u64>().unwrap() * 1024
}

/// Memory this process has allocated.
#[cfg(target_os = "macos")]
fn private_memory() -> u64 {
    let pid = std::process::id().to_string();
    let ps = std::process::Command::new("ps")
        .args(["-o", "rss=", "-p", &pid])
        .output()
        .unwrap();
    String::from_utf8(ps.stdout).unwrap().trim().parse::<u64>().unwrap() * 1024
}

/// Memory this process has allocated.
#[cfg(windows)]
fn private_memory() -> u64 {
    use windows::Win32::System::ProcessStatus::{K32GetProcessMemoryInfo, PROCESS_MEMORY_COUNTERS};
    use windows::Win32::System::Threading::GetCurrentProcess;
    let mut counters = PROCESS_MEMORY_COUNTERS::default();
    // SAFETY: a pseudo-handle, always valid.
    let process = unsafe { GetCurrentProcess() };
    // SAFETY: a valid out pointer and its size.
    let ok = unsafe { K32GetProcessMemoryInfo(process, &raw mut counters, size_of_val(&counters) as u32) };
    assert!(ok.as_bool());
    counters.PagefileUsage as u64
}

/// A long export: memory does not grow, and picture and sound are still in
/// their place at the end. BR_SOAK_MINUTES (5) is the length of the video.
#[test]
#[ignore = "takes minutes"]
fn a_long_export_stays_exact_and_does_not_leak() {
    use br_audio::wav::WavWriter;
    use br_engine::export::{ExportControl, ExportSettings, export};

    let _gpu = GPU_LOCK.lock().unwrap_or_else(PoisonError::into_inner);
    init_logs();
    let minutes: u32 = std::env::var("BR_SOAK_MINUTES").map_or(5, |v| v.parse().unwrap());
    let repeats = u32::try_from(i64::from(minutes) * 60_000_000_000 / length_ns()).unwrap() + 1;
    let tmp = tempfile::tempdir().unwrap();
    let path = tmp.path().join("screen.mp4");
    make_long_video(&path, repeats);
    let gpu = GpuContext::acquire(adapter()).unwrap();
    let mut source = source(tmp.path(), &path);
    source.duration = MediaTime::from_nanos(i64::from(minutes) * 60_000_000_000);
    let sound = tmp.path().join("system.wav");
    let mut wav = WavWriter::create(&sound, 2).unwrap();
    for second in 0..minutes * 60 {
        let tone: Vec<f32> = (0..48_000u32)
            .flat_map(|n| {
                [(f64::from(n * (300 + second % 7 * 100)) / 48_000.0 * std::f64::consts::TAU).sin() as f32 * 0.2; 2]
            })
            .collect();
        wav.write(&tone).unwrap();
    }
    drop(wav);
    source.sounds.system = Some(sound);

    let destination = tmp.path().join("out.mp4");
    let control = ExportControl::default();
    let settings = ExportSettings { size: SIZE, fps: 60 };
    let mut memory: Vec<(u32, u64, u64)> = Vec::new();
    let start = Instant::now();
    let summary = std::thread::scope(|scope| {
        let work = scope.spawn(|| export(&source, &plain_edit(), settings, &destination, &control));
        while !work.is_finished() {
            let (done, total) = control.progress();
            if done > 0 {
                memory.push((done * 100 / total, private_memory() >> 20, video_memory(&gpu) >> 20));
            }
            std::thread::sleep(Duration::from_millis(250));
        }
        work.join().unwrap().unwrap().unwrap()
    });
    eprintln!("{minutes} min exported in {:.1?}: {summary:?}", start.elapsed());
    let between = |from: u32, to: u32| {
        let part = memory.iter().filter(|m| (from..to).contains(&m.0));
        part.fold((0, 0), |a, m| (a.0.max(m.1), a.1.max(m.2)))
    };
    let (early, late) = (between(10, 40), between(80, 100));
    eprintln!("memory (process, video) in MB: {early:?}, then {late:?}");
    assert!(late.0 < early.0 + 40 && late.1 < early.1 + 40);

    let frames = minutes * 60 * 60;
    assert_eq!(summary.mux.frames, frames);
    let file = std::fs::read(&destination).unwrap();
    let (mut exported, _) = reopen(&file, tmp.path());
    for n in (0..frames).step_by(frames as usize / 40).chain(frames - 60..frames) {
        let time = i64::from(n) * 1_000_000_000 / 60;
        let (repeat, inside) = (time / length_ns(), MediaTime::from_nanos(time % length_ns()));
        let shown_then = match (0..FRAMES).rfind(|i| frame_time(*i) <= inside) {
            Some(i) => i,
            // Still a picture of the repetition before: its last ones come
            // after this one begins.
            None if repeat > 0 => (0..FRAMES)
                .rfind(|i| frame_time(*i).as_nanos() - length_ns() <= inside.as_nanos())
                .unwrap(),
            None => 0,
        };
        assert_eq!(
            shown(&mut exported, MediaTime::from_nanos(time + 8_000_000)),
            shown_then,
            "exported frame {n}"
        );
    }
    // The sound lasts as long as the picture, in milliseconds.
    let at = file.windows(4).rposition(|w| w == b"elst").unwrap() + 8;
    assert_eq!(be32(&file[at..], 4), minutes * 60_000);
}

/// Hardware encoders keep themselves alive until they are shut down: every
/// recording once left over 100 MB behind.
#[test]
fn recording_again_and_again_does_not_add_up() {
    init_logs();
    let _gpu = GPU_LOCK.lock().unwrap_or_else(PoisonError::into_inner);
    let tmp = tempfile::tempdir().unwrap();
    let after: Vec<u64> = (0..6)
        .map(|i| {
            make_video(&tmp.path().join(format!("{i}.mp4")));
            private_memory() / (1024 * 1024)
        })
        .collect();
    eprintln!("private memory after each recording: {after:?} MB");
    // The first ones load the driver and fill its caches.
    assert!(after[5] < after[2] + 40, "{after:?}");
}

//! Media Foundation H.264 encoding on the real GPU of the machine running
//! the tests (hardware encoder when there is one, software otherwise).

#![cfg(windows)]
// Test helpers outside `#[test]` functions are not covered by clippy.toml's test exemptions.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic, clippy::print_stderr)]
// Synthetic frames and timestamps are small, known values.
#![allow(clippy::cast_possible_truncation, clippy::cast_sign_loss, clippy::cast_possible_wrap)]
// The GPU read-back in the colour test is one documented unsafe block.
#![allow(clippy::multiple_unsafe_ops_per_block)]

use std::path::PathBuf;
use std::process::Command;
use std::sync::Arc;
use std::time::{Duration, Instant};

use br_capture::wgc::{AdapterSelection, D3D11Device};
use br_codec::h264;
use br_codec::mf::{MfH264Encoder, VideoConverter};
use br_codec::{EncodedPacket, EncoderConfig, EncoderInfo, EncoderPreference, EncoderStats, Submitted, nv12};
use br_core::{MediaTime, MonoTime, PhysicalSize};
use windows::Win32::Foundation::FILETIME;
use windows::Win32::Graphics::Direct3D11::{
    D3D11_BIND_RENDER_TARGET, D3D11_BIND_SHADER_RESOURCE, D3D11_CPU_ACCESS_READ, D3D11_MAP_READ,
    D3D11_MAPPED_SUBRESOURCE, D3D11_TEXTURE2D_DESC, D3D11_USAGE_DEFAULT, D3D11_USAGE_STAGING, ID3D11Texture2D,
};
use windows::Win32::Graphics::Dxgi::Common::{
    DXGI_FORMAT, DXGI_FORMAT_B8G8R8A8_UNORM, DXGI_FORMAT_NV12, DXGI_SAMPLE_DESC,
};
use windows::Win32::System::Threading::{GetCurrentProcess, GetProcessTimes};

const ORIGIN: MonoTime = MonoTime::from_nanos(5_000_000_000);
/// Irregular frame spacing, in microseconds: capture is variable frame rate.
const DELTAS_US: [i64; 6] = [16_667, 13_889, 33_333, 16_667, 50_000, 20_833];

fn device() -> Arc<D3D11Device> {
    // Encoder selection is logged at info level: show it with --nocapture.
    let _ = tracing_subscriber::fmt()
        .with_env_filter(
            tracing_subscriber::EnvFilter::try_from_default_env().unwrap_or_else(|_| "br_codec=info".into()),
        )
        .with_test_writer()
        .try_init();
    // BR_TEST_ADAPTER_LUID=hhhhhhhh:llllllll runs the suite on another adapter,
    // e.g. the dGPU of a hybrid laptop or the Microsoft Basic Render Driver
    // (WARP, no video processor and no hardware encoder, like CI runners).
    let selection = match std::env::var("BR_TEST_ADAPTER_LUID") {
        Ok(v) => {
            let (high, low) = v.split_once(':').unwrap();
            AdapterSelection::Luid(br_capture::wgc::AdapterLuid {
                high: i32::from_str_radix(high, 16).unwrap(),
                low: u32::from_str_radix(low, 16).unwrap(),
            })
        }
        Err(_) => AdapterSelection::Default,
    };
    let device = D3D11Device::create(&selection).unwrap();
    eprintln!("capture device: {} ({})", device.adapter().name, device.adapter().luid);
    device
}

fn texture(device: &D3D11Device, size: PhysicalSize, format: DXGI_FORMAT, staging: bool) -> ID3D11Texture2D {
    let desc = D3D11_TEXTURE2D_DESC {
        Width: size.width,
        Height: size.height,
        MipLevels: 1,
        ArraySize: 1,
        Format: format,
        SampleDesc: DXGI_SAMPLE_DESC { Count: 1, Quality: 0 },
        Usage: if staging {
            D3D11_USAGE_STAGING
        } else {
            D3D11_USAGE_DEFAULT
        },
        BindFlags: if staging {
            0
        } else {
            (D3D11_BIND_RENDER_TARGET.0 | D3D11_BIND_SHADER_RESOURCE.0) as u32
        },
        CPUAccessFlags: if staging { D3D11_CPU_ACCESS_READ.0 as u32 } else { 0 },
        ..Default::default()
    };
    let mut t = None;
    // SAFETY: valid descriptor, no initial data.
    unsafe { device.device().CreateTexture2D(&desc, None, Some(&mut t)) }.unwrap();
    t.unwrap()
}

/// A moving pattern with flat areas, gradients and sharp edges, like a screen.
fn frame_pixels(size: PhysicalSize, n: u32) -> Vec<u8> {
    let (w, h) = (size.width, size.height);
    let mut px = Vec::with_capacity((w * h * 4) as usize);
    for y in 0..h {
        for x in 0..w {
            let in_box = (x + n * 7) % w < w / 4 && y > h / 3 && y < h / 2;
            let stripe = (x / 8 + y / 8) % 2 == 0 && y > 2 * h / 3;
            let (r, g, b) = if in_box {
                (230, 60, 40)
            } else if stripe {
                (250, 250, 250)
            } else {
                ((x * 255 / w) as u8, (y * 255 / h) as u8, 90)
            };
            px.extend_from_slice(&[b, g, r, 255]);
        }
    }
    px
}

fn upload(device: &D3D11Device, target: &ID3D11Texture2D, size: PhysicalSize, pixels: &[u8]) {
    // SAFETY: `pixels` holds `size` BGRA pixels with a row pitch of width * 4.
    unsafe {
        device
            .immediate_context()
            .UpdateSubresource(target, 0, None, pixels.as_ptr().cast(), size.width * 4, 0);
    };
}

struct Run {
    info: EncoderInfo,
    packets: Vec<EncodedPacket>,
    stats: EncoderStats,
    avcc: Option<Vec<u8>>,
    input_pts: Vec<MediaTime>,
}

/// Encodes `frames` synthetic frames with variable spacing. The test paces
/// itself when the encoder is busy; the encoder itself never waits.
fn encode(device: &Arc<D3D11Device>, config: &EncoderConfig, frames: u32) -> Run {
    let mut encoder = MfH264Encoder::new(Arc::clone(device), config, ORIGIN).unwrap();
    let info = encoder.info().clone();
    eprintln!("encoder: {info:#?}");
    let source = texture(device, config.source_size, DXGI_FORMAT_B8G8R8A8_UNORM, false);
    let mut packets = Vec::new();
    let mut input_pts = Vec::new();
    let mut t = ORIGIN;
    for n in 0..frames {
        upload(
            device,
            &source,
            config.source_size,
            &frame_pixels(config.source_size, n),
        );
        let deadline = Instant::now() + Duration::from_secs(2);
        loop {
            match encoder.encode(&source, config.source_size, t).unwrap() {
                Submitted::Queued => break,
                Submitted::DroppedNoSlot if Instant::now() < deadline => {
                    packets.extend(encoder.packets());
                    std::thread::sleep(Duration::from_millis(2));
                }
                other => panic!("frame {n} not queued: {other:?}"),
            }
        }
        input_pts.push(t.media_time_since(ORIGIN));
        packets.extend(encoder.packets());
        t = t
            .checked_add(Duration::from_micros(DELTAS_US[n as usize % DELTAS_US.len()] as u64))
            .unwrap();
    }
    // Large pictures take a while to come out of a software encoder.
    let deadline = Instant::now() + Duration::from_secs(10);
    while encoder.avcc().is_none() && Instant::now() < deadline {
        packets.extend(encoder.packets());
        std::thread::sleep(Duration::from_millis(2));
    }
    let avcc_before = encoder.avcc();
    // The test's own retries are not drops: reset the view of them.
    let (rest, stats) = encoder.finish().unwrap();
    packets.extend(rest);
    Run {
        info,
        packets,
        stats,
        avcc: avcc_before,
        input_pts,
    }
}

/// What every stream we produce must satisfy, whatever the encoder.
fn check_stream(run: &Run, config: &EncoderConfig) -> h264::Sps {
    let size = nv12::encoded_size(config.source_size);
    assert_eq!(run.stats.surfaces_leaked, 0, "NV12 surfaces leaked: {:?}", run.stats);
    assert_eq!(
        run.packets.len(),
        run.input_pts.len(),
        "drain lost frames: {:?}",
        run.stats
    );

    // No B-frames: output in input order, pts == dts, same times as the capture.
    let out_pts: Vec<MediaTime> = run.packets.iter().map(|p| p.pts).collect();
    assert_eq!(out_pts, run.input_pts, "timestamps changed or reordered");
    assert!(run.packets.iter().all(|p| p.dts == p.pts), "dts != pts: B-frames?");
    assert!(
        out_pts.windows(2).all(|w| w[0] < w[1]),
        "timestamps not strictly increasing"
    );

    // A keyframe first, then at most one GOP apart, each carrying SPS/PPS.
    assert!(run.packets[0].keyframe, "first packet is not a keyframe");
    let keys: Vec<usize> = run
        .packets
        .iter()
        .enumerate()
        .filter(|(_, p)| p.keyframe)
        .map(|(i, _)| i)
        .collect();
    let gop = config.gop_frames() as usize;
    assert!(
        keys.windows(2).all(|w| w[1] - w[0] <= gop),
        "keyframes {keys:?} further apart than {gop}"
    );
    for &k in &keys {
        assert!(
            h264::parameter_sets(&run.packets[k].data).is_some(),
            "keyframe {k} without SPS/PPS"
        );
    }

    let (sps, _) = h264::parameter_sets(&run.packets[0].data).unwrap();
    let sps = h264::parse_sps(sps).unwrap();
    eprintln!("SPS: {sps:?}");
    assert_eq!((sps.width, sps.height), (size.width, size.height));
    assert!(
        matches!(sps.max_num_reorder_frames, None | Some(0)),
        "reordering in SPS: {sps:?}"
    );
    // Encoders differ in what they write to the VUI: Microsoft's software
    // encoder writes nothing, Intel Quick Sync writes the range but leaves the
    // primaries, transfer and matrix unspecified (2). The MP4 `colr` box
    // carries the full description in every case. What the bitstream does say
    // must agree with BT.709 limited range.
    if let Some(c) = sps.colour {
        const UNSPECIFIED: u8 = 2;
        assert!(!c.full_range, "bitstream signals full range: {c:?}");
        for v in [c.primaries, c.transfer, c.matrix] {
            assert!(v == 1 || v == UNSPECIFIED, "bitstream colour contradicts BT.709: {c:?}");
        }
    }

    let avcc = run.avcc.as_ref().expect("no avcC after the first keyframe");
    assert_eq!(avcc[0], 1);
    assert_eq!(avcc[1], sps.profile_idc);
    sps
}

/// Writes the stream and asks ffprobe to decode it, when ffprobe is installed.
fn ffprobe(run: &Run, name: &str, size: PhysicalSize, vui: Option<h264::ColourDescription>) {
    let Ok(version) = Command::new("ffprobe").arg("-version").output() else {
        eprintln!("ffprobe not found: decoder check skipped");
        return;
    };
    if !version.status.success() {
        return;
    }
    let path: PathBuf = std::env::temp_dir().join(format!("br-codec-{name}-{}.h264", std::process::id()));
    let bytes: Vec<u8> = run.packets.iter().flat_map(|p| p.data.iter().copied()).collect();
    std::fs::write(&path, bytes).unwrap();
    let out = Command::new("ffprobe")
        .args(["-v", "error", "-count_frames", "-select_streams", "v:0"])
        .args(["-show_entries", "stream=width,height,profile,color_range,color_space,color_primaries,color_transfer,has_b_frames,nb_read_frames"])
        .args(["-of", "default=nw=1"])
        .arg(&path)
        .output()
        .unwrap();
    let _ = std::fs::remove_file(&path);
    let text = String::from_utf8_lossy(&out.stdout);
    eprintln!("ffprobe ({name}):\n{text}{}", String::from_utf8_lossy(&out.stderr));
    assert!(
        out.status.success() && out.stderr.is_empty(),
        "ffprobe reported decoding errors"
    );
    let mut expected = vec![
        format!("width={}", size.width),
        format!("height={}", size.height),
        "has_b_frames=0".to_owned(),
        format!("nb_read_frames={}", run.packets.len()),
    ];
    // Only what the bitstream declares can show up in ffprobe (no container yet).
    if let Some(c) = vui {
        expected.push("color_range=tv".to_owned());
        for (value, line) in [
            (c.matrix, "color_space=bt709"),
            (c.primaries, "color_primaries=bt709"),
            (c.transfer, "color_transfer=bt709"),
        ] {
            if value == 1 {
                expected.push(line.to_owned());
            }
        }
    }
    for expected in expected {
        assert!(text.lines().any(|l| l == expected), "ffprobe: missing {expected:?}");
    }
}

#[test]
fn default_encoder_produces_a_muxable_vfr_stream() {
    let device = device();
    let config = EncoderConfig::new(PhysicalSize::new(1280, 720), 30);
    let run = encode(&device, &config, 75);
    eprintln!("stats: {:?}", run.stats);
    let sps = check_stream(&run, &config);
    ffprobe(&run, "default", PhysicalSize::new(1280, 720), sps.colour);
}

#[test]
fn forced_software_encoder_works() {
    let device = device();
    let config = EncoderConfig {
        preference: EncoderPreference::SoftwareOnly,
        ..EncoderConfig::new(PhysicalSize::new(640, 360), 30)
    };
    let run = encode(&device, &config, 45);
    assert!(!run.info.hardware, "software was forced but got {}", run.info.name);
    let sps = check_stream(&run, &config);
    ffprobe(&run, "software", PhysicalSize::new(640, 360), sps.colour);
}

#[test]
fn odd_window_size_is_cropped_to_even() {
    let device = device();
    let config = EncoderConfig::new(PhysicalSize::new(641, 481), 30);
    let run = encode(&device, &config, 20);
    assert_eq!(run.info.encoded_size, PhysicalSize::new(640, 480));
    let sps = check_stream(&run, &config);
    assert_eq!((sps.width, sps.height), (640, 480));
}

#[test]
fn finishing_without_frames_is_clean() {
    let device = device();
    let encoder = MfH264Encoder::new(
        Arc::clone(&device),
        &EncoderConfig::new(PhysicalSize::new(320, 240), 30),
        ORIGIN,
    )
    .unwrap();
    let (packets, stats) = encoder.finish().unwrap();
    assert!(packets.is_empty());
    assert_eq!(stats.surfaces_leaked, 0);
}

#[test]
fn frames_before_the_origin_are_skipped() {
    let device = device();
    let size = PhysicalSize::new(320, 240);
    let mut encoder = MfH264Encoder::new(Arc::clone(&device), &EncoderConfig::new(size, 30), ORIGIN).unwrap();
    let source = texture(&device, size, DXGI_FORMAT_B8G8R8A8_UNORM, false);
    let early = MonoTime::from_nanos(ORIGIN.as_nanos() - 1_000);
    assert_eq!(
        encoder.encode(&source, size, early).unwrap(),
        Submitted::SkippedBeforeOrigin
    );
    let (packets, stats) = encoder.finish().unwrap();
    assert!(packets.is_empty());
    assert_eq!((stats.skipped_before_origin, stats.submitted), (1, 0));
}

/// Very wide and 5K displays are larger than any H.264 encoder takes.
#[test]
fn a_very_large_source_is_encoded_scaled_down() {
    let device = device();
    // The software encoder keeps many pictures before it gives the first.
    for (source, preference, frames) in [
        (PhysicalSize::new(5120, 1440), EncoderPreference::HardwareFirst, 12),
        (PhysicalSize::new(5120, 2880), EncoderPreference::HardwareFirst, 12),
        (PhysicalSize::new(5120, 1440), EncoderPreference::SoftwareOnly, 40),
    ] {
        let config = EncoderConfig {
            preference,
            ..EncoderConfig::new(source, 60)
        };
        let run = encode(&device, &config, frames);
        assert_eq!(run.info.encoded_size, nv12::encoded_size(source));
        check_stream(&run, &config);
    }
}

#[test]
fn gpu_conversion_matches_the_cpu_reference() {
    let device = device();
    if !device.adapter().video_support {
        eprintln!("skipped: no video processor on {}", device.adapter().name);
        return;
    }
    let size = PhysicalSize::new(64, 16);
    // Eight vertical bars: black, white, grey, red, green, blue, yellow, a desktop blue.
    let bars: [[u8; 3]; 8] = [
        [0, 0, 0],
        [255, 255, 255],
        [128, 128, 128],
        [255, 0, 0],
        [0, 255, 0],
        [0, 0, 255],
        [255, 255, 0],
        [26, 115, 232],
    ];
    let mut bgra = Vec::new();
    for _ in 0..size.height {
        for x in 0..size.width {
            let [r, g, b] = bars[(x / 8) as usize];
            bgra.extend_from_slice(&[b, g, r, 255]);
        }
    }
    let source = texture(&device, size, DXGI_FORMAT_B8G8R8A8_UNORM, false);
    upload(&device, &source, size, &bgra);
    let target = texture(&device, size, DXGI_FORMAT_NV12, false);
    let mut converter = VideoConverter::new(device.device(), device.immediate_context(), size, size, 30).unwrap();
    converter.convert(&source, size, &target).unwrap();

    let staging = texture(&device, size, DXGI_FORMAT_NV12, true);
    let ctx = device.immediate_context();
    let mut mapped = D3D11_MAPPED_SUBRESOURCE::default();
    // SAFETY: same device and format; staging texture mapped for reading and unmapped below.
    let gpu = unsafe {
        ctx.CopyResource(&staging, &target);
        ctx.Map(&staging, 0, D3D11_MAP_READ, 0, Some(&mut mapped)).unwrap();
        let pitch = mapped.RowPitch as usize;
        let rows = size.height as usize * 3 / 2;
        let bytes = std::slice::from_raw_parts(mapped.pData.cast::<u8>(), pitch * rows);
        let mut packed = Vec::new();
        for row in bytes.chunks(pitch).take(rows) {
            packed.extend_from_slice(&row[..size.width as usize]);
        }
        ctx.Unmap(&staging, 0);
        packed
    };
    let cpu = nv12::bgra_to_nv12(&bgra, size.width as usize * 4, size).unwrap();

    let w = size.width as usize;
    let luma = w * size.height as usize;
    for bar in 0..8 {
        // Sample the middle of each bar, away from chroma filtering at edges.
        let x = bar * 8 + 4;
        let (gy, cy) = (gpu[2 * w + x], cpu[2 * w + x]);
        let (gu, cu) = (gpu[luma + 2 * w + (x & !1)], cpu[luma + 2 * w + (x & !1)]);
        let (gv, cv) = (gpu[luma + 2 * w + (x & !1) + 1], cpu[luma + 2 * w + (x & !1) + 1]);
        eprintln!("bar {bar}: GPU Y {gy} Cb {gu} Cr {gv} | CPU Y {cy} Cb {cu} Cr {cv}");
        assert!(
            gy.abs_diff(cy) <= 2 && gu.abs_diff(cu) <= 3 && gv.abs_diff(cv) <= 3,
            "bar {bar} differs"
        );
    }
}

#[test]
fn sparse_frames_still_get_a_keyframe_every_interval() {
    let device = device();
    let size = PhysicalSize::new(320, 240);
    for preference in [EncoderPreference::HardwareFirst, EncoderPreference::SoftwareOnly] {
        // 30 fps nominal: a 30-frame GOP. Frames 400 ms apart (a still screen)
        // would make that GOP 12 s long without keyframes by time.
        let config = EncoderConfig {
            preference,
            ..EncoderConfig::new(size, 30)
        };
        let mut encoder = MfH264Encoder::new(Arc::clone(&device), &config, ORIGIN).unwrap();
        let source = texture(&device, size, DXGI_FORMAT_B8G8R8A8_UNORM, false);
        let mut packets = Vec::new();
        for n in 0..20_u32 {
            upload(&device, &source, size, &frame_pixels(size, n));
            let t = ORIGIN.checked_add(Duration::from_millis(400) * n).unwrap();
            let deadline = Instant::now() + Duration::from_secs(2);
            while encoder.encode(&source, size, t).unwrap() != Submitted::Queued {
                assert!(Instant::now() < deadline, "frame {n} not queued");
                packets.extend(encoder.packets());
                std::thread::sleep(Duration::from_millis(2));
            }
            packets.extend(encoder.packets());
        }
        let name = encoder.info().name.clone();
        let (rest, stats) = encoder.finish().unwrap();
        packets.extend(rest);
        let keys: Vec<i64> = packets
            .iter()
            .filter(|p| p.keyframe)
            .map(|p| p.pts.as_nanos())
            .collect();
        eprintln!("{name}: keyframes at {keys:?}, {} forced", stats.forced_keyframes);
        assert_eq!(packets.len(), 20, "{name}");
        assert!(stats.forced_keyframes > 0, "{name}");
        // At most one keyframe interval plus one frame between keyframes, to the end.
        let mut bounds = keys.clone();
        bounds.push(packets.last().unwrap().pts.as_nanos());
        for w in bounds.windows(2) {
            assert!(w[1] - w[0] <= 1_400_000_000, "{name}: gap {:?}", w);
        }
    }
}

/// What encoding costs at full speed, per encoder, for 4 seconds of pictures
/// that change everywhere (the worst case). Run alone, in release:
/// `cargo test --release -p br-codec --test mf_encode what_encoding -- --ignored --nocapture`
#[test]
#[ignore = "a measurement"]
fn what_encoding_costs() {
    let device = device();
    let cpu = || {
        let (mut created, mut exited, mut kernel, mut user) = Default::default();
        // SAFETY: the current process, valid out-pointers.
        unsafe { GetProcessTimes(GetCurrentProcess(), &mut created, &mut exited, &mut kernel, &mut user) }.unwrap();
        let hns = |t: FILETIME| (u64::from(t.dwHighDateTime) << 32) | u64::from(t.dwLowDateTime);
        Duration::from_nanos((hns(kernel) + hns(user)) * 100)
    };
    for (w, h, fps, preference) in [
        (1920, 1080, 60, EncoderPreference::HardwareFirst),
        (3840, 2160, 60, EncoderPreference::HardwareFirst),
        (1920, 1080, 60, EncoderPreference::SoftwareOnly),
        (1920, 1080, 30, EncoderPreference::SoftwareOnly),
        (2560, 1440, 60, EncoderPreference::SoftwareOnly),
    ] {
        let size = PhysicalSize::new(w, h);
        let pictures: Vec<_> = (0..4)
            .map(|n| {
                let t = texture(&device, size, DXGI_FORMAT_B8G8R8A8_UNORM, false);
                upload(&device, &t, size, &frame_pixels(size, n));
                t
            })
            .collect();
        let config = EncoderConfig {
            preference,
            ..EncoderConfig::new(size, fps)
        };
        let mut encoder = MfH264Encoder::new(Arc::clone(&device), &config, ORIGIN).unwrap();
        let name = encoder.info().name.clone();
        let mut lost = Vec::new();
        let (begin, cpu_begin, every) = (Instant::now(), cpu(), Duration::from_secs(1) / fps);
        for n in 0..fps * 4 {
            std::thread::sleep((every * n).saturating_sub(begin.elapsed()));
            let at = ORIGIN.checked_add(every * n).unwrap();
            if encoder.encode(&pictures[n as usize % 4], size, at).unwrap() != Submitted::Queued {
                lost.push(n);
            }
            let _ = encoder.packets().count();
        }
        let (took, used) = (begin.elapsed(), cpu() - cpu_begin);
        let (_, stats) = encoder.finish().unwrap();
        eprintln!(
            "{name}: {w} x {h} at {fps}: {:.0} % of one core, {} of {} dropped {lost:?}, {:.1} Mbit/s",
            used.as_secs_f64() / took.as_secs_f64() * 100.0,
            stats.dropped_no_slot,
            stats.submitted,
            stats.bytes as f64 * 8.0 / 4e6
        );
    }
}

//! H.264 encoding on macOS.

#![cfg(target_os = "macos")]
// Test helpers outside `#[test]` functions are not covered by clippy.toml's test exemptions.
#![allow(clippy::unwrap_used, clippy::print_stderr)]
#![allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]

use std::ptr::NonNull;
use std::time::{Duration, Instant};

use br_codec::videotoolbox::VideoToolboxEncoder;
use br_codec::{EncoderConfig, Submitted, h264};
use br_core::{MonoTime, PhysicalSize};
use objc2_core_foundation::CFRetained;
use objc2_core_video::{
    CVPixelBuffer, CVPixelBufferCreate, CVPixelBufferGetBaseAddressOfPlane, CVPixelBufferGetBytesPerRowOfPlane,
    CVPixelBufferLockBaseAddress, CVPixelBufferLockFlags, CVPixelBufferUnlockBaseAddress,
    kCVPixelFormatType_420YpCbCr8BiPlanarVideoRange,
};

const ORIGIN: MonoTime = MonoTime::from_nanos(5_000_000_000);

/// Text-like blocks that move, in shades of grey.
fn picture(size: PhysicalSize, n: u32) -> CFRetained<CVPixelBuffer> {
    let (width, height) = (size.width as usize, size.height as usize);
    let mut buffer = std::ptr::null_mut();
    // SAFETY: a valid size, format and place for the result.
    let status = unsafe {
        CVPixelBufferCreate(
            None,
            width,
            height,
            kCVPixelFormatType_420YpCbCr8BiPlanarVideoRange,
            None,
            NonNull::from(&mut buffer),
        )
    };
    assert_eq!(status, 0);
    // SAFETY: created above, and owned by us.
    let buffer = unsafe { CFRetained::from_raw(NonNull::new(buffer).unwrap()) };
    let flags = CVPixelBufferLockFlags(0);
    // SAFETY: a valid buffer, unlocked below.
    assert_eq!(unsafe { CVPixelBufferLockBaseAddress(&buffer, flags) }, 0);
    for (plane, rows) in [(0, height), (1, height.div_ceil(2))] {
        let stride = CVPixelBufferGetBytesPerRowOfPlane(&buffer, plane);
        let start = CVPixelBufferGetBaseAddressOfPlane(&buffer, plane).cast::<u8>();
        // SAFETY: the memory of the plane, while it is locked.
        let bytes = unsafe { std::slice::from_raw_parts_mut(start, stride * rows) };
        for (i, b) in bytes.iter_mut().enumerate() {
            let (x, y) = ((i % stride) as u32, (i / stride) as u32);
            let on = ((x + n * 3) / 7 + y / 11).is_multiple_of(3);
            *b = if plane == 1 {
                128
            } else if on {
                210
            } else {
                40
            };
        }
    }
    // SAFETY: locked above.
    assert_eq!(unsafe { CVPixelBufferUnlockBaseAddress(&buffer, flags) }, 0);
    buffer
}

#[test]
fn a_variable_frame_rate_stream_is_muxable() {
    let size = PhysicalSize::new(640, 480);
    let config = EncoderConfig {
        keyframe_interval: Duration::from_millis(500),
        ..EncoderConfig::new(size, 60)
    };
    let mut encoder = VideoToolboxEncoder::new(&config, MonoTime::from_nanos(1)).unwrap();
    eprintln!("{:?}", encoder.info());
    encoder.set_origin(ORIGIN).unwrap();
    let at = |ms: u64| MonoTime::from_nanos(ORIGIN.as_nanos() + ms * 1_000_000);
    let early = MonoTime::from_nanos(ORIGIN.as_nanos() - 1);
    assert_eq!(
        encoder.encode(&picture(size, 0), early).unwrap(),
        Submitted::SkippedBeforeOrigin
    );
    // One long pause, two frames at the same time, and a window that changes size.
    let times = [0, 16, 40, 40, 90, 900, 916, 1_500];
    let mut packets = Vec::new();
    for (n, &ms) in times.iter().enumerate() {
        let shown = if n == 4 { PhysicalSize::new(900, 300) } else { size };
        encoder.encode(&picture(shown, n as u32), at(ms)).unwrap();
        std::thread::sleep(Duration::from_millis(60));
        packets.extend(encoder.packets());
    }
    let (rest, stats) = encoder.finish().unwrap();
    packets.extend(rest);
    eprintln!("{stats:?}");
    assert_eq!(packets.len(), times.len());
    assert_eq!(
        (
            stats.dropped_no_slot,
            stats.timestamp_adjustments,
            stats.surfaces_leaked
        ),
        (0, 1, 0)
    );
    assert!(packets.windows(2).all(|p| p[0].pts < p[1].pts));
    assert_eq!(packets[5].pts.as_nanos(), 900_000_000);
    let keyframes: Vec<_> = packets.iter().map(|p| p.keyframe).collect();
    assert!(keyframes[0] && keyframes[5] && keyframes[7], "{keyframes:?}");
    let (sps, pps) = h264::parameter_sets(&packets[0].data).unwrap();
    assert!(h264::avc_decoder_configuration_record(sps, pps).is_ok());
    let sps = h264::parse_sps(sps).unwrap();
    eprintln!("{sps:?}");
    assert_eq!((sps.width, sps.height), (640, 480));
}

#[test]
#[ignore = "a measurement"]
fn what_encoding_costs() {
    for (size, fps) in [(PhysicalSize::new(1920, 1080), 60), (PhysicalSize::new(3840, 2160), 60)] {
        let pictures: Vec<_> = (0..4).map(|n| picture(size, n * 5)).collect();
        let mut encoder = VideoToolboxEncoder::new(&EncoderConfig::new(size, fps), ORIGIN).unwrap();
        let hardware = encoder.info().hardware;
        let start = Instant::now();
        for n in 0..fps * 4 {
            let due = Duration::from_secs_f64(f64::from(n) / f64::from(fps));
            std::thread::sleep(due.saturating_sub(start.elapsed()));
            let pts = MonoTime::from_nanos(ORIGIN.as_nanos() + due.as_nanos() as u64);
            encoder.encode(&pictures[n as usize % 4], pts).unwrap();
            encoder.packets().for_each(drop);
        }
        let (_, stats) = encoder.finish().unwrap();
        eprintln!(
            "{size:?} at {fps}: hardware {hardware}, {} dropped, {} Mbit/s, {:.1} s",
            stats.dropped_no_slot,
            stats.bytes * 8 / 4_000_000,
            start.elapsed().as_secs_f64()
        );
    }
}

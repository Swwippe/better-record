//! H.264 encoding on Linux.

#![cfg(target_os = "linux")]
// Test helpers outside `#[test]` functions are not covered by clippy.toml's test exemptions.
#![allow(clippy::unwrap_used, clippy::print_stderr)]
#![allow(clippy::cast_possible_truncation)]

use std::time::{Duration, Instant};

use br_codec::openh264::OpenH264Encoder;
use br_codec::{EncoderConfig, Submitted, h264};
use br_core::{MonoTime, PhysicalSize};

const ORIGIN: MonoTime = MonoTime::from_nanos(5_000_000_000);

/// Text-like blocks that move.
fn picture(size: PhysicalSize, n: u32) -> Vec<u8> {
    (0..size.height)
        .flat_map(|y| {
            (0..size.width).flat_map(move |x| {
                let on = ((x + n * 3) / 7 + y / 11).is_multiple_of(3);
                [if on { 230 } else { 30 }, (x / 8) as u8, (y / 8) as u8, 0]
            })
        })
        .collect()
}

#[test]
fn a_variable_frame_rate_stream_is_muxable() {
    let size = PhysicalSize::new(641, 481);
    let config = EncoderConfig {
        keyframe_interval: Duration::from_millis(500),
        ..EncoderConfig::new(size, 60)
    };
    let mut encoder = OpenH264Encoder::new(&config, MonoTime::from_nanos(1)).unwrap();
    encoder.set_origin(ORIGIN).unwrap();
    let at = |ms: u64| MonoTime::from_nanos(ORIGIN.as_nanos() + ms * 1_000_000);
    let stride = size.width as usize * 4;
    let early = MonoTime::from_nanos(ORIGIN.as_nanos() - 1);
    assert_eq!(
        encoder.encode(&picture(size, 0), stride, size, early).unwrap(),
        Submitted::SkippedBeforeOrigin
    );
    // One long pause, and two frames at the same time.
    let times = [0, 16, 40, 40, 90, 900, 916, 1_500];
    let mut packets = Vec::new();
    for (n, &ms) in times.iter().enumerate() {
        encoder.encode(&picture(size, n as u32), stride, size, at(ms)).unwrap();
        std::thread::sleep(Duration::from_millis(30));
        packets.extend(encoder.packets());
    }
    let (rest, stats) = encoder.finish().unwrap();
    packets.extend(rest);
    assert_eq!(packets.len(), times.len());
    assert_eq!((stats.dropped_no_slot, stats.timestamp_adjustments), (0, 1));
    assert!(packets.windows(2).all(|p| p[0].pts < p[1].pts));
    let keyframes: Vec<_> = packets.iter().map(|p| p.keyframe).collect();
    assert_eq!(keyframes, [true, false, false, false, false, true, false, true]);
    let (sps, pps) = h264::parameter_sets(&packets[0].data).unwrap();
    assert!(h264::avc_decoder_configuration_record(sps, pps).is_ok());
    let sps = h264::parse_sps(sps).unwrap();
    eprintln!("{sps:?}");
    assert_eq!((sps.width, sps.height), (640, 480));
}

#[test]
#[ignore = "a measurement"]
fn what_encoding_costs() {
    for (size, fps) in [
        (PhysicalSize::new(1920, 1080), 60),
        (PhysicalSize::new(2560, 1440), 60),
        (PhysicalSize::new(3840, 2160), 30),
    ] {
        let pictures: Vec<_> = (0..4).map(|n| picture(size, n * 5)).collect();
        let mut encoder = OpenH264Encoder::new(&EncoderConfig::new(size, fps), ORIGIN).unwrap();
        let (start, busy) = (Instant::now(), processor_time());
        let count = fps * 4;
        for n in 0..count {
            let due = Duration::from_secs_f64(f64::from(n) / f64::from(fps));
            std::thread::sleep(due.saturating_sub(start.elapsed()));
            let pts = MonoTime::from_nanos(ORIGIN.as_nanos() + due.as_nanos() as u64);
            encoder
                .encode(&pictures[n as usize % 4], size.width as usize * 4, size, pts)
                .unwrap();
            encoder.packets().for_each(drop);
        }
        let (_, stats) = encoder.finish().unwrap();
        let share = (processor_time() - busy).as_secs_f64() / start.elapsed().as_secs_f64();
        eprintln!(
            "{size:?} at {fps}: {:.0} % of a core, {} dropped, {} Mbit/s",
            share * 100.0,
            stats.dropped_no_slot,
            stats.bytes * 8 / 4_000_000
        );
    }
}

/// Of this process, from the kernel (in hundredths of a second).
fn processor_time() -> Duration {
    let stat = std::fs::read_to_string("/proc/self/stat").unwrap();
    let after_name = stat.rsplit(')').next().unwrap();
    let ticks: u64 = after_name
        .split_whitespace()
        .skip(11)
        .take(2)
        .map(|t| t.parse::<u64>().unwrap())
        .sum();
    Duration::from_millis(ticks * 10)
}

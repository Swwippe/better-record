//! Writer and reader together, on synthetic H.264 access units (the muxer
//! never looks inside slices). Runs on every OS.

// Test helpers outside `#[test]` functions are not covered by clippy.toml's test exemptions.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

use std::fs;

use br_core::{MediaTime, PhysicalSize};
use br_mux::h264;
use br_mux::timing::{MPEG_TIMESCALE, to_ticks};
use br_mux::{Mp4Writer, MuxError, Nclx, VideoSample, VideoTrackConfig, parse, read, repair};

/// SPS and PPS written by ffmpeg/libx264 for a 1920x1080 High profile stream.
const SPS: &[u8] = &[
    0x67, 0x64, 0x00, 0x28, 0xAC, 0xB2, 0x00, 0xF0, 0x04, 0x4F, 0xCB, 0x80, 0xB5, 0x02, 0x02, 0x01, 0x40, 0x00, 0x00,
    0x03, 0x00, 0x40, 0x00, 0x00, 0x1E, 0x03, 0xC6, 0x0C, 0x92,
];
const PPS: &[u8] = &[0x68, 0xEB, 0xC3, 0xCB, 0x22, 0xC0];

fn track() -> VideoTrackConfig {
    VideoTrackConfig {
        avcc: h264::avc_decoder_configuration_record(SPS, PPS).unwrap(),
        colour: Nclx::BT709_LIMITED,
        nominal_fps: 60,
        timescale: MPEG_TIMESCALE,
    }
}

/// An access unit as Media Foundation encoders emit it: AUD, then (keyframes)
/// SPS and PPS, then one slice whose payload encodes `n`.
fn access_unit(n: u32, keyframe: bool) -> Vec<u8> {
    let mut au = vec![0, 0, 0, 1, 0x09, 0xF0];
    if keyframe {
        for ps in [SPS, PPS] {
            au.extend_from_slice(&[0, 0, 0, 1]);
            au.extend_from_slice(ps);
        }
    }
    au.extend_from_slice(&[0, 0, 1, if keyframe { 0x65 } else { 0x41 }]);
    // Payload bytes are never zero, so they cannot form a start code.
    au.extend_from_slice(&slice_id(n));
    au.extend(std::iter::repeat_n(0xAB, (n % 50) as usize + 10));
    au
}

fn slice_id(n: u32) -> [u8; 3] {
    [
        0x80 | (n & 0x7F) as u8,
        0x80 | ((n >> 7) & 0x7F) as u8,
        0x80 | ((n >> 14) & 0x7F) as u8,
    ]
}

/// Capture-like times: 100 ns steps, variable spacing, not starting at zero.
fn times(count: usize) -> Vec<MediaTime> {
    let deltas_hns = [138_889_i64, 138_889, 277_778, 138_889, 1_000_000, 166_667];
    let mut t = 42_100_000i64; // 4.21 ms start offset
    (0..count)
        .map(|i| {
            let out = MediaTime::from_nanos(t);
            t += deltas_hns[i % deltas_hns.len()] * 100;
            out
        })
        .collect()
}

/// Writes `count` samples with a keyframe every `gop` samples.
fn mux(count: usize, gop: usize) -> (Vec<u8>, Vec<MediaTime>) {
    let mut w = Mp4Writer::new(Vec::new(), &track()).unwrap();
    let times = times(count);
    for (i, &t) in times.iter().enumerate() {
        let key = i % gop == 0;
        let au = access_unit(i as u32, key);
        w.write(&VideoSample {
            pts: t,
            dts: t,
            keyframe: key,
            annex_b: &au,
        })
        .unwrap();
    }
    // Only closed GOPs are written before finish; the last one stays pending.
    assert_eq!(w.stats().samples as usize, count - ((count - 1) % gop + 1));
    assert_eq!(w.size(), PhysicalSize::new(1920, 1080));
    let (out, stats) = w.finish_into_sink().unwrap();
    assert_eq!(stats.samples as usize, count);
    (out, times)
}

#[test]
fn round_trip_one_fragment_per_gop() {
    let (bytes, times) = mux(95, 30);
    let info = parse(&bytes).unwrap();
    assert_eq!(info.trailing_bytes, 0);
    assert_eq!(info.size, PhysicalSize::new(1920, 1080));
    assert_eq!(info.timescale, MPEG_TIMESCALE);
    assert_eq!(info.colour, Some(Nclx::BT709_LIMITED));
    assert_eq!(info.avcc, track().avcc);

    // GOPs of 30, 30, 30 and 5 samples, keyframe first in each fragment.
    let sizes: Vec<usize> = info.fragments.iter().map(|f| f.samples.len()).collect();
    assert_eq!(sizes, vec![30, 30, 30, 5]);
    for (i, f) in info.fragments.iter().enumerate() {
        assert_eq!(f.sequence, i as u32 + 1);
        assert!(f.samples[0].keyframe);
        assert!(f.samples[1..].iter().all(|s| !s.keyframe));
        // tfdt is the first sample's time.
        assert_eq!(f.base_decode_time, f.samples[0].time);
    }

    // Every time is the rounded original: no drift, whatever the spacing.
    for (s, t) in info.samples().zip(&times) {
        assert_eq!(s.time, to_ticks(*t, MPEG_TIMESCALE).unwrap());
    }
    // Durations are exact differences; the last one repeats the previous.
    let all: Vec<_> = info.samples().collect();
    for pair in all.windows(2) {
        assert_eq!(pair[0].time + u64::from(pair[0].duration), pair[1].time);
    }
    assert_eq!(all[all.len() - 1].duration, all[all.len() - 2].duration);
}

#[test]
fn samples_are_length_prefixed_without_parameter_sets() {
    let (bytes, _) = mux(10, 5);
    let info = parse(&bytes).unwrap();
    for (i, s) in info.samples().enumerate() {
        let payload = &bytes[s.range.start as usize..s.range.end as usize];
        // One slice NAL, 4-byte length, no AUD/SPS/PPS (they live in avcC).
        assert_eq!(s.nal_sizes.len(), 1, "sample {i}");
        let len = u32::from_be_bytes(payload[..4].try_into().unwrap()) as usize;
        assert_eq!(len + 4, payload.len());
        let nal_type = payload[4] & 0x1F;
        assert_eq!(nal_type, if s.keyframe { h264::nal::IDR } else { h264::nal::SLICE });
        assert_eq!(&payload[5..8], &slice_id(i as u32));
    }
}

#[test]
fn rejects_what_mp4_cannot_carry() {
    let mut w = Mp4Writer::new(Vec::new(), &track()).unwrap();
    let t = |ms: i64| MediaTime::from_nanos(ms * 1_000_000);
    let key = access_unit(0, true);
    let delta = access_unit(1, false);

    let err = w
        .write(&VideoSample {
            pts: t(0),
            dts: t(0),
            keyframe: false,
            annex_b: &delta,
        })
        .unwrap_err();
    assert!(matches!(err, MuxError::NotStartingWithKeyframe));
    let err = w
        .write(&VideoSample {
            pts: t(-1),
            dts: t(-1),
            keyframe: true,
            annex_b: &key,
        })
        .unwrap_err();
    assert!(matches!(err, MuxError::NegativeTime(_)));
    let err = w
        .write(&VideoSample {
            pts: t(10),
            dts: t(5),
            keyframe: true,
            annex_b: &key,
        })
        .unwrap_err();
    assert!(matches!(err, MuxError::PtsDtsMismatch { .. }));

    w.write(&VideoSample {
        pts: t(10),
        dts: t(10),
        keyframe: true,
        annex_b: &key,
    })
    .unwrap();
    let err = w
        .write(&VideoSample {
            pts: t(10),
            dts: t(10),
            keyframe: false,
            annex_b: &delta,
        })
        .unwrap_err();
    assert!(matches!(err, MuxError::OutOfOrder { .. }));

    // A keyframe whose SPS differs from avcC (e.g. a resolution change).
    let mut other = vec![0, 0, 0, 1];
    let mut sps = SPS.to_vec();
    sps[3] = 0x29; // another level
    other.extend_from_slice(&sps);
    other.extend_from_slice(&[0, 0, 1, 0x65, 1, 2, 3]);
    let err = w
        .write(&VideoSample {
            pts: t(20),
            dts: t(20),
            keyframe: true,
            annex_b: &other,
        })
        .unwrap_err();
    assert!(matches!(err, MuxError::ParameterSetsChanged));

    let aud_only = [0, 0, 0, 1, 0x09, 0xF0];
    let err = w
        .write(&VideoSample {
            pts: t(30),
            dts: t(30),
            keyframe: false,
            annex_b: &aud_only,
        })
        .unwrap_err();
    assert!(matches!(err, MuxError::EmptySample));
}

#[test]
fn times_within_one_tick_stay_strictly_increasing() {
    let mut w = Mp4Writer::new(Vec::new(), &track()).unwrap();
    // 100 ns apart: the same 90 kHz tick.
    for (i, ns) in [1_000_000i64, 1_000_100, 1_000_200].into_iter().enumerate() {
        let t = MediaTime::from_nanos(ns);
        let au = access_unit(i as u32, i == 0);
        w.write(&VideoSample {
            pts: t,
            dts: t,
            keyframe: i == 0,
            annex_b: &au,
        })
        .unwrap();
    }
    let (bytes, stats) = w.finish_into_sink().unwrap();
    assert_eq!(stats.tick_adjustments, 2);
    let info = parse(&bytes).unwrap();
    let ticks: Vec<u64> = info.samples().map(|s| s.time).collect();
    assert_eq!(ticks, vec![90, 91, 92]);
}

#[test]
fn every_truncation_of_the_last_fragment_is_recovered() {
    let (bytes, _) = mux(65, 30);
    let full = parse(&bytes).unwrap();
    assert_eq!(full.fragments.len(), 3);
    // The second fragment's mdat ends where the third fragment's moof starts.
    let end_of_second = full.fragments[1].samples.last().unwrap().range.end as usize;

    for cut in end_of_second + 1..bytes.len() {
        let info = parse(&bytes[..cut]).unwrap_or_else(|e| panic!("cut at {cut}: {e}"));
        assert_eq!(info.fragments.len(), 2, "cut at {cut}");
        assert_eq!(info.valid_len as usize, end_of_second);
        assert_eq!(info.trailing_bytes as usize, cut - end_of_second);
    }
    // A cut inside the init segment is not a recording at all.
    assert!(matches!(parse(&bytes[..40]), Err(MuxError::NoInit)));
}

#[test]
fn repair_on_disk_with_long_unicode_path() {
    let tmp = tempfile::tempdir().unwrap();
    let mut dir = tmp.path().to_path_buf();
    while dir.as_os_str().len() < 300 {
        dir.push("Enregistrements d'écran 🎬 – dossier très profond");
    }
    fs::create_dir_all(&dir).unwrap();
    let path = dir.join("écran 1.mp4");
    assert!(path.as_os_str().len() > 260);

    let mut w = Mp4Writer::create(&path, &track()).unwrap();
    for (i, t) in times(70).into_iter().enumerate() {
        let au = access_unit(i as u32, i % 30 == 0);
        w.write(&VideoSample {
            pts: t,
            dts: t,
            keyframe: i % 30 == 0,
            annex_b: &au,
        })
        .unwrap();
    }
    let stats = w.finish().unwrap();
    assert_eq!((stats.samples, stats.fragments), (70, 3));
    assert!(
        Mp4Writer::create(&path, &track()).is_err(),
        "an existing file must never be overwritten"
    );

    // Simulate a crash in the middle of the last fragment.
    let len = fs::metadata(&path).unwrap().len();
    fs::File::options()
        .write(true)
        .open(&path)
        .unwrap()
        .set_len(len - 37)
        .unwrap();
    let recovered = repair(&path).unwrap();
    assert!(recovered.repaired);
    assert_eq!(recovered.info.fragments.len(), 2);
    assert_eq!(fs::metadata(&path).unwrap().len(), recovered.info.valid_len);
    let again = read(&path).unwrap();
    assert_eq!(again.trailing_bytes, 0);
    assert_eq!(again.sample_count(), 60);
    assert!(!repair(&path).unwrap().repaired, "repair is idempotent");
}

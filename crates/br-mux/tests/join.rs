//! Pieces written separately come back as one clip.

use br_core::MediaTime;
use br_mux::{Mp4Writer, VideoSample, VideoTrackConfig};

const SPS: &[u8] = &[
    0x67, 0x64, 0x00, 0x28, 0xAC, 0xB2, 0x00, 0xF0, 0x04, 0x4F, 0xCB, 0x80, 0xB5, 0x02, 0x02, 0x01, 0x40, 0x00, 0x00,
    0x03, 0x00, 0x40, 0x00, 0x00, 0x1E, 0x03, 0xC6, 0x0C, 0x92,
];
const PPS: &[u8] = &[0x68, 0xEB, 0xC3, 0xCB, 0x22, 0xC0];

#[test]
fn joins_pieces_in_order_from_zero() {
    let dir = tempfile::tempdir().unwrap();
    let avcc = br_mux::h264::avc_decoder_configuration_record(SPS, PPS).unwrap();
    let pieces: Vec<_> = (0..3i64)
        .map(|piece| {
            let path = dir.path().join(format!("{piece}.mp4"));
            let mut writer = Mp4Writer::create(&path, &VideoTrackConfig::new(avcc.clone(), 10)).unwrap();
            for frame in 0..10 {
                let time = MediaTime::from_nanos(50_000_000_000 + (piece * 10 + frame) * 100_000_000);
                let data = [
                    0,
                    0,
                    0,
                    1,
                    if frame == 0 { 0x65 } else { 0x41 },
                    u8::try_from(piece).unwrap() + 1,
                    u8::try_from(frame).unwrap() + 1,
                ];
                writer
                    .write(&VideoSample {
                        pts: time,
                        dts: time,
                        keyframe: frame == 0,
                        annex_b: &data,
                    })
                    .unwrap();
            }
            writer.finish().unwrap();
            path
        })
        .collect();

    let out = dir.path().join("clip.mp4");
    br_mux::join(pieces.iter().map(std::path::PathBuf::as_path), &out, 10, None)
        .unwrap()
        .unwrap();

    // And an ordinary MP4 can be brought back in, frame for frame.
    let back = dir.path().join("screen.mp4");
    br_mux::import::import(&out, &back).unwrap();
    let read = br_mux::read(&back).unwrap();
    assert_eq!(read.sample_count(), 30);
    assert_eq!(read.samples().filter(|s| s.keyframe).count(), 3);

    // An ordinary MP4: one index for the whole file, and no fragments.
    let bytes = std::fs::read(&out).unwrap();
    let has = |name: &[u8]| bytes.windows(4).any(|w| w == name);
    assert!(has(b"moov") && !has(b"moof"));
    // 30 frames of a tenth of a second: three seconds, in milliseconds in `mvhd`.
    let at = bytes.windows(4).position(|w| w == b"mvhd").unwrap() + 20;
    assert_eq!(u32::from_be_bytes(bytes[at..at + 4].try_into().unwrap()), 3_000);
}

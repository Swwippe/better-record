//! End to end on Windows: frames encoded by the real encoder (hardware when
//! available), muxed to disk, then read back by our reader, by ffprobe when
//! installed, and by Windows' own Media Foundation source reader.

#![cfg(windows)]
// Test helpers outside `#[test]` functions are not covered by clippy.toml's test exemptions.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic, clippy::print_stderr)]
// Media Foundation calls in the native-playback check: one documented unsafe block per helper.
#![allow(
    clippy::multiple_unsafe_ops_per_block,
    clippy::cast_possible_truncation,
    clippy::cast_sign_loss
)]

use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::Arc;
use std::time::{Duration, Instant};

use br_capture::wgc::{AdapterSelection, D3D11Device};
use br_codec::mf::MfH264Encoder;
use br_codec::{EncodedPacket, EncoderConfig, Submitted};
use br_core::{MediaTime, MonoTime, PhysicalSize};
use br_mux::timing::{CAPTURE_TIMESCALE, to_ticks};
use br_mux::{Mp4Writer, Nclx, VideoSample, VideoTrackConfig, read, repair};
use windows::Win32::Graphics::Direct3D11::{
    D3D11_BIND_RENDER_TARGET, D3D11_BIND_SHADER_RESOURCE, D3D11_TEXTURE2D_DESC, D3D11_USAGE_DEFAULT, ID3D11Texture2D,
};
use windows::Win32::Graphics::Dxgi::Common::{DXGI_FORMAT_B8G8R8A8_UNORM, DXGI_SAMPLE_DESC};
use windows::Win32::Media::MediaFoundation::{
    IMFSourceReader, MF_MT_FRAME_SIZE, MF_MT_TRANSFER_FUNCTION, MF_MT_VIDEO_NOMINAL_RANGE, MF_MT_VIDEO_PRIMARIES,
    MF_MT_YUV_MATRIX, MF_SOURCE_READER_FIRST_VIDEO_STREAM, MF_SOURCE_READERF_ENDOFSTREAM, MF_VERSION,
    MFCreateSourceReaderFromURL, MFNominalRange_16_235, MFSTARTUP_FULL, MFStartup, MFVideoPrimaries_BT709,
    MFVideoTransFunc_709, MFVideoTransferMatrix_BT709,
};
use windows::Win32::System::Com::{COINIT_MULTITHREADED, CoInitializeEx};
use windows::core::HSTRING;

const ORIGIN: MonoTime = MonoTime::from_nanos(9_000_000_000);
const DELTAS_US: [u64; 5] = [13_889, 13_889, 27_778, 16_667, 100_000];

struct Encoded {
    packets: Vec<EncodedPacket>,
    avcc: Vec<u8>,
    size: PhysicalSize,
}

/// Encodes `frames` moving synthetic frames with variable spacing.
fn encode(source_size: PhysicalSize, frames: u32) -> Encoded {
    let device = D3D11Device::create(&AdapterSelection::Default).unwrap();
    let config = EncoderConfig::new(source_size, 60);
    let mut encoder = MfH264Encoder::new(Arc::clone(&device), &config, ORIGIN).unwrap();
    eprintln!(
        "encoder: {} (hardware: {})",
        encoder.info().name,
        encoder.info().hardware
    );
    let size = encoder.info().encoded_size;

    let desc = D3D11_TEXTURE2D_DESC {
        Width: source_size.width,
        Height: source_size.height,
        MipLevels: 1,
        ArraySize: 1,
        Format: DXGI_FORMAT_B8G8R8A8_UNORM,
        SampleDesc: DXGI_SAMPLE_DESC { Count: 1, Quality: 0 },
        Usage: D3D11_USAGE_DEFAULT,
        BindFlags: (D3D11_BIND_RENDER_TARGET.0 | D3D11_BIND_SHADER_RESOURCE.0) as u32,
        ..Default::default()
    };
    let mut texture: Option<ID3D11Texture2D> = None;
    // SAFETY: valid descriptor, no initial data.
    unsafe { device.device().CreateTexture2D(&desc, None, Some(&mut texture)) }.unwrap();
    let texture = texture.unwrap();

    let (w, h) = (source_size.width as usize, source_size.height as usize);
    let mut packets = Vec::new();
    let mut t = ORIGIN;
    for n in 0..frames as usize {
        let mut px = vec![0u8; w * h * 4];
        for y in 0..h {
            for x in 0..w {
                let moving = (x + n * 9) % w < w / 5;
                let i = (y * w + x) * 4;
                px[i..i + 4].copy_from_slice(&[
                    if moving { 30 } else { (y * 255 / h) as u8 },
                    (x * 255 / w) as u8,
                    200,
                    255,
                ]);
            }
        }
        // SAFETY: `px` holds the whole texture with a row pitch of width * 4.
        unsafe {
            device
                .immediate_context()
                .UpdateSubresource(&texture, 0, None, px.as_ptr().cast(), (w * 4) as u32, 0);
        };
        let deadline = Instant::now() + Duration::from_secs(2);
        loop {
            match encoder.encode(&texture, source_size, t).unwrap() {
                Submitted::Queued => break,
                Submitted::DroppedNoSlot if Instant::now() < deadline => {
                    packets.extend(encoder.packets());
                    std::thread::sleep(Duration::from_millis(2));
                }
                other => panic!("frame {n}: {other:?}"),
            }
        }
        packets.extend(encoder.packets());
        t = t
            .checked_add(Duration::from_micros(DELTAS_US[n % DELTAS_US.len()]))
            .unwrap();
    }
    let avcc = encoder.avcc();
    let (rest, stats) = encoder.finish().unwrap();
    packets.extend(rest);
    assert_eq!(stats.surfaces_leaked, 0);
    Encoded {
        avcc: avcc.or_else(|| first_avcc(&packets)).unwrap(),
        packets,
        size,
    }
}

fn first_avcc(packets: &[EncodedPacket]) -> Option<Vec<u8>> {
    let (sps, pps) = br_mux::h264::parameter_sets(&packets.first()?.data)?;
    br_mux::h264::avc_decoder_configuration_record(sps, pps).ok()
}

fn mux(encoded: &Encoded, path: &Path) {
    let track = VideoTrackConfig::new(encoded.avcc.clone(), 60);
    let mut writer = Mp4Writer::create(path, &track).unwrap();
    assert_eq!(
        writer.size(),
        encoded.size,
        "sample entry size must be the even coded size"
    );
    for p in &encoded.packets {
        writer
            .write(&VideoSample {
                pts: p.pts,
                dts: p.dts,
                keyframe: p.keyframe,
                annex_b: &p.data,
            })
            .unwrap();
    }
    let stats = writer.finish().unwrap();
    eprintln!(
        "muxed {} samples in {} fragments, {} bytes",
        stats.samples, stats.fragments, stats.bytes
    );
}

/// Frames decoded by Windows' Media Foundation source reader, with the
/// colour attributes it derived from the file.
struct NativePlayback {
    frames: usize,
    times_hns: Vec<i64>,
    size: (u32, u32),
    colour: [u32; 4],
}

fn native_playback(path: &Path) -> NativePlayback {
    // SAFETY: COM and MF initialization for this thread, then a source reader on a local file.
    unsafe {
        let _ = CoInitializeEx(None, COINIT_MULTITHREADED);
        MFStartup(MF_VERSION, MFSTARTUP_FULL).unwrap();
        let reader: IMFSourceReader =
            MFCreateSourceReaderFromURL(&HSTRING::from(path.as_os_str()), None).expect("Windows cannot open the file");
        let stream = MF_SOURCE_READER_FIRST_VIDEO_STREAM.0 as u32;
        let native = reader.GetNativeMediaType(stream, 0).unwrap();
        let packed = native.GetUINT64(&MF_MT_FRAME_SIZE).unwrap();
        let get = |k| native.GetUINT32(k).unwrap_or(u32::MAX);
        let colour = [
            get(&MF_MT_VIDEO_PRIMARIES),
            get(&MF_MT_TRANSFER_FUNCTION),
            get(&MF_MT_YUV_MATRIX),
            get(&MF_MT_VIDEO_NOMINAL_RANGE),
        ];
        let mut frames = 0;
        let mut times_hns = Vec::new();
        loop {
            let mut flags = 0u32;
            let mut time = 0i64;
            let mut sample = None;
            reader
                .ReadSample(stream, 0, None, Some(&mut flags), Some(&mut time), Some(&mut sample))
                .unwrap();
            if sample.is_some() {
                frames += 1;
                times_hns.push(time);
            }
            if flags & MF_SOURCE_READERF_ENDOFSTREAM.0 as u32 != 0 {
                break;
            }
        }
        NativePlayback {
            frames,
            times_hns,
            size: ((packed >> 32) as u32, packed as u32),
            colour,
        }
    }
}

fn ffprobe(path: &Path) -> Option<String> {
    let out = Command::new("ffprobe")
        .args(["-v", "error", "-count_frames", "-select_streams", "v:0", "-show_entries"])
        .arg("stream=codec_name,profile,width,height,color_range,color_space,color_primaries,color_transfer,has_b_frames,nb_read_frames")
        .args(["-of", "default=nw=1"])
        .arg(path)
        .output()
        .ok()?;
    assert!(
        out.stderr.is_empty(),
        "ffprobe errors: {}",
        String::from_utf8_lossy(&out.stderr)
    );
    Some(String::from_utf8_lossy(&out.stdout).into_owned())
}

fn work_dir(tag: &str) -> (tempfile::TempDir, PathBuf) {
    let tmp = tempfile::tempdir().unwrap();
    let dir = tmp.path().join(format!("Mes vidéos d'écran {tag}"));
    std::fs::create_dir(&dir).unwrap();
    (tmp, dir)
}

#[test]
fn encoded_stream_plays_natively_with_exact_metadata() {
    let source = PhysicalSize::new(1281, 721); // odd: the coded size is 1280x720
    let encoded = encode(source, 140);
    assert_eq!(encoded.size, PhysicalSize::new(1280, 720));
    let (_tmp, dir) = work_dir("lecture");
    let path = dir.join("Enregistrement 1 été.mp4");
    mux(&encoded, &path);

    // Our reader: every packet, with times on the 90 kHz grid.
    let info = read(&path).unwrap();
    assert_eq!(info.trailing_bytes, 0);
    assert_eq!(info.size, encoded.size);
    assert_eq!(info.colour, Some(Nclx::BT709_LIMITED));
    assert_eq!(info.sample_count(), encoded.packets.len());
    for (s, p) in info.samples().zip(&encoded.packets) {
        assert_eq!(s.time, to_ticks(p.pts, info.timescale).unwrap());
        assert_eq!(s.keyframe, p.keyframe);
    }

    // Windows' own pipeline decodes every frame, at the right times and with
    // the colour from `colr`.
    let native = native_playback(&path);
    eprintln!(
        "native: {} frames, size {:?}, colour {:?}",
        native.frames, native.size, native.colour
    );
    assert_eq!(native.frames, encoded.packets.len());
    assert_eq!(native.size, (1280, 720));
    // With the 100 ns timescale Windows reports every capture time exactly.
    for (hns, p) in native.times_hns.iter().zip(&encoded.packets) {
        assert_eq!(
            *hns,
            p.pts.as_nanos() / 100,
            "native time differs from the capture time"
        );
    }
    assert_eq!(
        native.colour,
        [
            MFVideoPrimaries_BT709.0 as u32,
            MFVideoTransFunc_709.0 as u32,
            MFVideoTransferMatrix_BT709.0 as u32,
            MFNominalRange_16_235.0 as u32
        ],
        "Windows did not pick up the colr box"
    );

    if let Some(probe) = ffprobe(&path) {
        eprintln!("ffprobe:\n{probe}");
        for line in [
            "codec_name=h264",
            "width=1280",
            "height=720",
            "color_range=tv",
            "color_space=bt709",
            "color_primaries=bt709",
            "color_transfer=bt709",
            "has_b_frames=0",
        ] {
            assert!(probe.lines().any(|l| l == line), "ffprobe: missing {line}");
        }
        assert!(
            probe
                .lines()
                .any(|l| l == format!("nb_read_frames={}", encoded.packets.len()))
        );
    } else {
        eprintln!("ffprobe not found: skipped");
    }
}

#[test]
fn crashed_recording_is_repaired_and_still_plays() {
    let encoded = encode(PhysicalSize::new(640, 360), 200); // GOP 60: 4 fragments
    let (_tmp, dir) = work_dir("crash");
    let path = dir.join("coupé net.mp4");
    mux(&encoded, &path);
    let full = read(&path).unwrap();
    let last = full.fragments.last().unwrap();
    let kept: usize = full.fragments[..full.fragments.len() - 1]
        .iter()
        .map(|f| f.samples.len())
        .sum();

    // The process dies halfway through writing the last fragment.
    let cut = last.samples[last.samples.len() / 2].range.start;
    std::fs::File::options()
        .write(true)
        .open(&path)
        .unwrap()
        .set_len(cut)
        .unwrap();

    let recovered = repair(&path).unwrap();
    assert!(recovered.repaired);
    assert_eq!(recovered.info.sample_count(), kept);
    let native = native_playback(&path);
    assert_eq!(native.frames, kept, "repaired file does not play fully on Windows");
    if let Some(probe) = ffprobe(&path) {
        assert!(probe.lines().any(|l| l == format!("nb_read_frames={kept}")), "{probe}");
    }
}

#[test]
fn capture_times_round_trip_exactly() {
    // Sanity check of the helper the playback test relies on.
    let t = MediaTime::from_nanos(123_456_700);
    let ticks = to_ticks(t, CAPTURE_TIMESCALE).unwrap();
    assert_eq!(br_mux::timing::ticks_to_time(ticks, CAPTURE_TIMESCALE), t);
}

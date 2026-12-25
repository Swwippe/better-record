//! The edited sound against synthetic recordings.

// Test helpers outside `#[test]` functions are not covered by clippy.toml's test exemptions.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
// Sample counts of a few seconds.
#![allow(clippy::cast_sign_loss, clippy::cast_possible_wrap)]

use std::path::Path;

use br_audio::mix::Tracks;
use br_audio::program::Program;
use br_audio::wav::WavWriter;
use br_core::MediaTime;
use br_project::schema::{AudioStyle, Clip};
use br_project::{ItemId, SegmentId, Timeline};

const RATE: usize = 48_000;
const PLAIN: AudioStyle = AudioStyle {
    system_volume: 1.0,
    microphone_volume: 1.0,
    noise_reduction: false,
    ducking: 0.0,
    enhance_voice: false,
};

fn wav(dir: &Path, name: &str, channels: u16, seconds: usize, f: impl Fn(usize) -> f64) -> std::path::PathBuf {
    let path = dir.join(name);
    let mut w = WavWriter::create(&path, channels).unwrap();
    let samples: Vec<f32> = (0..seconds * RATE)
        .flat_map(|n| std::iter::repeat_n(f(n) as f32, usize::from(channels)))
        .collect();
    w.write(&samples).unwrap();
    path
}

fn clip(src_in: f64, src_out: f64, speed: f64) -> Clip {
    let t = |s: f64| MediaTime::from_nanos((s * 1e9) as i64);
    Clip {
        id: ItemId::new(),
        segment: SegmentId::from_index(0),
        src_in: t(src_in),
        src_out: t(src_out),
        speed,
    }
}

fn play(tracks: &Tracks, style: AudioStyle, clips: &[Clip]) -> Vec<f32> {
    let timeline = Timeline::new(clips, SegmentId::from_index(0), MediaTime::from_nanos(4_000_000_000));
    let mut p = Program::open(tracks, style, &timeline).unwrap();
    let mut out = vec![0.0; usize::try_from(p.frames()).unwrap() * 2];
    for block in out.chunks_mut(2 * 777) {
        p.read(block).unwrap();
    }
    // Left and right are the same here.
    assert!(out.chunks_exact(2).all(|f| f[0] == f[1]));
    out.into_iter().step_by(2).collect()
}

fn tone(hz: f64) -> impl Fn(usize) -> f64 {
    move |n| (n as f64 * hz * std::f64::consts::TAU / RATE as f64).sin() * 0.4
}

/// Strength of `hz` in `samples` (1.0: a tone of amplitude 1).
fn level(samples: &[f32], hz: f64) -> f64 {
    let (mut re, mut im) = (0.0, 0.0);
    for (n, s) in samples.iter().enumerate() {
        let a = n as f64 * hz * std::f64::consts::TAU / RATE as f64;
        re += f64::from(*s) * a.cos();
        im += f64::from(*s) * a.sin();
    }
    (re.hypot(im)) * 2.0 / samples.len() as f64
}

fn rms(samples: &[f32]) -> f64 {
    (samples.iter().map(|s| f64::from(*s).powi(2)).sum::<f64>() / samples.len() as f64).sqrt()
}

#[test]
fn cuts_are_sample_exact_and_splits_are_not_heard() {
    let dir = tempfile::tempdir().unwrap();
    let source = tone(311.0);
    let tracks = Tracks {
        system: Some(wav(dir.path(), "s.wav", 2, 4, &source)),
        microphone: None,
    };
    let split = play(&tracks, PLAIN, &[clip(0.0, 1.2345, 1.0), clip(1.2345, 4.0, 1.0)]);
    assert_eq!(split.len(), 4 * RATE);
    for (n, s) in split.iter().enumerate() {
        assert!((f64::from(*s) - source(n)).abs() < 1e-3, "{n}");
    }
    let cut = play(&tracks, PLAIN, &[clip(0.0, 1.0, 1.0), clip(2.5, 4.0, 1.0)]);
    assert_eq!(cut.len(), 5 * RATE / 2);
    for n in (0..RATE - 240).chain(RATE + 240..cut.len()) {
        let from = if n < RATE { n } else { n + 3 * RATE / 2 };
        assert!((f64::from(cut[n]) - source(from)).abs() < 1e-3, "{n}");
    }
    assert!(cut[RATE - 1].abs() < 0.01 && cut[RATE].abs() < 0.01);
}

#[test]
fn speed_keeps_the_pitch_and_the_loudness() {
    let dir = tempfile::tempdir().unwrap();
    let tracks = Tracks {
        system: Some(wav(dir.path(), "s.wav", 2, 4, tone(220.0))),
        microphone: None,
    };
    for speed in [0.5, 1.5, 2.0, 4.0] {
        let out = play(&tracks, PLAIN, &[clip(0.0, 4.0, speed)]);
        assert_eq!(out.len(), (4.0 * RATE as f64 / speed) as usize);
        let middle = &out[RATE / 10..out.len() - RATE / 10];
        assert!(
            (rms(middle) - 0.4 / 2f64.sqrt()).abs() < 0.03,
            "{speed}: {}",
            rms(middle)
        );
        // Zero crossings count the periods, whatever their phase.
        let crossings = middle.windows(2).filter(|w| w[0] < 0.0 && w[1] >= 0.0).count();
        let hz = crossings as f64 * RATE as f64 / middle.len() as f64;
        assert!((hz - 220.0).abs() < 6.0, "{speed}: {hz} Hz");
        let jump = middle.windows(2).map(|w| (w[1] - w[0]).abs()).fold(0.0, f32::max);
        assert!(jump < 0.03, "{speed}: {jump}");
    }
}

#[test]
fn the_computer_gets_quieter_while_someone_speaks() {
    let dir = tempfile::tempdir().unwrap();
    // "Speech" during the third second.
    let voice = |n: usize| if n / RATE == 2 { tone(150.0)(n) } else { 0.0 };
    let tracks = Tracks {
        system: Some(wav(dir.path(), "s.wav", 2, 4, tone(1000.0))),
        microphone: Some(wav(dir.path(), "m.wav", 1, 4, voice)),
    };
    let style = AudioStyle { ducking: 1.0, ..PLAIN };
    let out = play(&tracks, style, &[]);
    let at = |s: f64| level(&out[(s * RATE as f64) as usize..][..RATE / 4], 1000.0);
    assert!((at(1.0) - 0.4).abs() < 0.01, "{}", at(1.0));
    assert!(at(2.5) < 0.06, "{}", at(2.5));
    let voice = level(&out[5 * RATE / 2..][..RATE / 4], 150.0);
    assert!((voice - 0.4).abs() < 0.02, "{voice}");
    let muted = AudioStyle {
        system_volume: 0.0,
        microphone_volume: 0.0,
        ..style
    };
    assert!(play(&tracks, muted, &[]).iter().all(|s| *s == 0.0));
}

#[test]
fn noise_goes_and_what_is_said_stays_in_time() {
    let dir = tempfile::tempdir().unwrap();
    let mut seed = 1u32;
    let noise: Vec<f64> = (0..4 * RATE)
        .map(|_| {
            seed = seed.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
            (f64::from(seed) / f64::from(u32::MAX) - 0.5) * 0.04
        })
        .collect();
    // Something like a voice: harmonics of 140 Hz in syllables.
    let speech = |n: usize| {
        let t = n as f64 / RATE as f64;
        let syllable = (t * 3.0 * std::f64::consts::PI).sin().max(0.0).powi(2);
        (1..12)
            .map(|h| (t * 140.0 * f64::from(h) * std::f64::consts::TAU).sin() / f64::from(h))
            .sum::<f64>()
            * syllable
            * 0.2
    };
    let on = AudioStyle {
        noise_reduction: true,
        ..PLAIN
    };
    let voice = Tracks {
        system: None,
        microphone: Some(wav(dir.path(), "v.wav", 1, 4, |n| speech(n) + noise[n])),
    };
    let out = play(&voice, on, &[]);
    // A pause between two syllables.
    let pause = RATE / 2..2 * RATE / 3;
    let noise = noise.iter().map(|s| *s as f32).collect::<Vec<_>>();
    let left = rms(&out[pause.clone()]) / rms(&noise[pause]);
    assert!(left < 0.15, "{left}");
    let range = RATE..3 * RATE;
    let match_at = |lag: i64| {
        range
            .clone()
            .map(|n| f64::from(out[n]) * speech(usize::try_from(n as i64 + lag).unwrap()))
            .sum::<f64>()
    };
    let best = (-600..=600)
        .max_by(|a, b| match_at(*a).total_cmp(&match_at(*b)))
        .unwrap();
    assert!(best.abs() <= 24, "{best} samples off");
}

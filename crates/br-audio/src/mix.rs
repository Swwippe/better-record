//! The recorded tracks mixed into one stereo sound, along the recording.

use std::path::PathBuf;

use br_project::schema::AudioStyle;
use nnnoiseless::DenoiseState;

use crate::voice::Enhancer;
use crate::wav::WavReader;
use crate::{AudioError, SAMPLE_RATE, signed};

/// Samples mixed at a time (10 ms): what the noise reduction works on.
pub const BLOCK: usize = DenoiseState::FRAME_SIZE;
/// Blocks played silently before a new position, for the noise reduction and
/// the ducking to be what they would have been.
const WARM_UP: i64 = 200;

/// Louder than this, the microphone holds a voice (about -42 dB).
pub(crate) const VOICE: f32 = 0.008;
/// Blocks the computer's sound stays low after the voice (0.4 s).
const HOLD: u32 = 40;
/// Share of the way to its new level the computer's sound goes per block:
/// down in about 0.1 s, up in about 0.4 s.
const ATTACK: f32 = 0.12;
const RELEASE: f32 = 0.03;
/// What full ducking leaves.
const DUCKED: f32 = 0.08;

/// The files of a recording's sounds.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Tracks {
    pub system: Option<PathBuf>,
    pub microphone: Option<PathBuf>,
}

impl Tracks {
    pub fn is_empty(&self) -> bool {
        self.system.is_none() && self.microphone.is_none()
    }
}

/// Mixes forward from a position; see [`Mixer::seek`].
pub struct Mixer {
    system: Option<WavReader>,
    microphone: Option<WavReader>,
    denoiser: Box<DenoiseState<'static>>,
    enhancer: Enhancer,
    style: AudioStyle,
    /// Of the next block.
    position: i64,
    /// Blocks the voice is still considered to last.
    voice: u32,
    /// Gains at the end of the last block, to change them smoothly.
    gains: Option<(f32, f32)>,
    ducking: f32,
}

impl std::fmt::Debug for Mixer {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Mixer")
            .field("style", &self.style)
            .field("position", &self.position)
            .finish_non_exhaustive()
    }
}

impl Mixer {
    pub fn open(tracks: &Tracks, style: AudioStyle) -> Result<Self, AudioError> {
        let open = |path: &Option<PathBuf>| path.as_deref().map(WavReader::open).transpose();
        let mut mixer = Self {
            system: open(&tracks.system)?,
            microphone: open(&tracks.microphone)?,
            denoiser: DenoiseState::new(),
            enhancer: Enhancer::new(),
            style,
            position: 0,
            voice: 0,
            gains: None,
            ducking: 1.0,
        };
        mixer.seek(0)?;
        Ok(mixer)
    }

    /// Takes effect smoothly at the next block.
    pub fn set_style(&mut self, style: AudioStyle) {
        if style.noise_reduction && !self.style.noise_reduction {
            self.denoiser = DenoiseState::new();
        }
        if style.enhance_voice && !self.style.enhance_voice {
            self.enhancer = Enhancer::new();
        }
        self.style = style;
    }

    pub fn position(&self) -> i64 {
        self.position
    }

    /// The next block starts at `position` (a sample of the recording).
    pub fn seek(&mut self, position: i64) -> Result<(), AudioError> {
        self.denoiser = DenoiseState::new();
        self.enhancer = Enhancer::new();
        self.voice = 0;
        self.ducking = 1.0;
        self.gains = None;
        let block = signed(BLOCK);
        if self.microphone.is_some() {
            self.position = position - WARM_UP * block;
            let mut unused = Vec::with_capacity(2 * BLOCK);
            for _ in 0..WARM_UP {
                unused.clear();
                self.next_block(&mut unused)?;
            }
        }
        self.position = position;
        Ok(())
    }

    /// Appends [`BLOCK`] stereo samples.
    pub fn next_block(&mut self, out: &mut Vec<f32>) -> Result<(), AudioError> {
        let mut voice = [0.0; BLOCK];
        if let Some(reader) = &mut self.microphone {
            if self.style.noise_reduction {
                // Its output is one block late: feed it the next one.
                read_mono(reader, self.position + signed(BLOCK), &mut voice)?;
                let input = voice.map(|s| s * 32_768.0);
                self.denoiser.process_frame(&mut voice, &input);
                voice = voice.map(|s| s / 32_768.0);
            } else {
                read_mono(reader, self.position, &mut voice)?;
            }
            let power = voice.iter().map(|s| s * s).sum::<f32>() / BLOCK as f32;
            self.voice = if power.sqrt() > VOICE && self.style.microphone_volume > 0.0 {
                HOLD
            } else {
                self.voice.saturating_sub(1)
            };
            if self.style.enhance_voice {
                self.enhancer.process(&mut voice);
            }
        }
        #[expect(clippy::cast_possible_truncation, reason = "gains")]
        let (system_volume, microphone_volume, strength) = (
            self.style.system_volume as f32,
            self.style.microphone_volume as f32,
            self.style.ducking as f32,
        );
        let target = if self.voice > 0 {
            1.0 - strength * (1.0 - DUCKED)
        } else {
            1.0
        };
        let share = if target < self.ducking { ATTACK } else { RELEASE };
        self.ducking += (target - self.ducking) * share;

        let mut system = [0.0; 2 * BLOCK];
        if let Some(reader) = &mut self.system {
            read_stereo(reader, self.position, &mut system)?;
        }
        let gains = (system_volume * self.ducking, microphone_volume);
        let before = self.gains.replace(gains).unwrap_or(gains);
        for (i, (s, v)) in system.chunks_exact(2).zip(voice).enumerate() {
            let t = (i + 1) as f32 / BLOCK as f32;
            let g = before.0 + (gains.0 - before.0) * t;
            let v = v * (before.1 + (gains.1 - before.1) * t);
            out.push(limit(s[0] * g + v));
            out.push(limit(s[1] * g + v));
        }
        self.position += signed(BLOCK);
        Ok(())
    }
}

/// Rounds off what would be too loud instead of cutting it.
fn limit(v: f32) -> f32 {
    const KNEE: f32 = 0.8;
    let a = v.abs();
    if a <= KNEE {
        return v;
    }
    (KNEE + (1.0 - KNEE) * ((a - KNEE) / (1.0 - KNEE)).tanh()).copysign(v)
}

fn read_mono(reader: &mut WavReader, start: i64, out: &mut [f32; BLOCK]) -> Result<(), AudioError> {
    if reader.channels() == 1 {
        return reader.read(start, out);
    }
    let mut both = [0.0; 2 * BLOCK];
    reader.read(start, &mut both)?;
    for (o, s) in out.iter_mut().zip(both.chunks_exact(2)) {
        *o = (s[0] + s[1]) / 2.0;
    }
    Ok(())
}

fn read_stereo(reader: &mut WavReader, start: i64, out: &mut [f32; 2 * BLOCK]) -> Result<(), AudioError> {
    if reader.channels() == 2 {
        return reader.read(start, out);
    }
    let mut one = [0.0; BLOCK];
    reader.read(start, &mut one)?;
    for (o, s) in out.chunks_exact_mut(2).zip(one) {
        o.fill(s);
    }
    Ok(())
}

const _: () = assert!(SAMPLE_RATE == 48_000, "the noise reduction needs 48 kHz");

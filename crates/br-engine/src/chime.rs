//! The short sound that says a clip was saved.

/// A bright rising chord that rings out, as a 16-bit mono WAV file.
#[cfg_attr(not(windows), allow(dead_code))]
fn wav() -> Vec<u8> {
    const RATE: u32 = 44_100;
    const LENGTH: u32 = RATE * 7 / 10;
    let data = LENGTH * 2;
    let mut out = Vec::new();
    out.extend_from_slice(b"RIFF");
    out.extend_from_slice(&(36 + data).to_le_bytes());
    out.extend_from_slice(b"WAVEfmt ");
    out.extend_from_slice(&16u32.to_le_bytes());
    out.extend_from_slice(&1u16.to_le_bytes()); // PCM
    out.extend_from_slice(&1u16.to_le_bytes()); // mono
    out.extend_from_slice(&RATE.to_le_bytes());
    out.extend_from_slice(&(RATE * 2).to_le_bytes());
    out.extend_from_slice(&2u16.to_le_bytes());
    out.extend_from_slice(&16u16.to_le_bytes());
    out.extend_from_slice(b"data");
    out.extend_from_slice(&data.to_le_bytes());
    for i in 0..LENGTH {
        let t = i as f32 / RATE as f32;
        let end = ((LENGTH - i) as f32 / 2_000.0).min(1.0);
        // E, B and the E above, each struck a moment after the last.
        let sum: f32 = [(0.0_f32, 659.25_f32), (0.07, 987.77), (0.14, 1318.5)]
            .iter()
            .filter(|(start, _)| t >= *start)
            .map(|(start, pitch)| {
                let since = t - start;
                let phase = since * pitch * std::f32::consts::TAU;
                let bell = phase.sin() + 0.35 * (phase * 2.0).sin() * (-since * 12.0).exp();
                bell * (since * 400.0).min(1.0) * (-since * 6.0).exp()
            })
            .sum();
        #[expect(clippy::cast_possible_truncation, reason = "clamped to the range of i16")]
        let sample = (sum * end * 6_500.0).clamp(-32_000.0, 32_000.0) as i16;
        out.extend_from_slice(&sample.to_le_bytes());
    }
    out
}

/// Plays it without waiting. Silent on systems other than Windows.
pub(crate) fn play() {
    #[cfg(windows)]
    {
        use std::sync::OnceLock;

        #[link(name = "winmm")]
        unsafe extern "system" {
            fn PlaySoundW(sound: *const u8, module: *const u8, flags: u32) -> i32;
        }
        const ASYNC: u32 = 0x0001;
        const NO_DEFAULT: u32 = 0x0002;
        const MEMORY: u32 = 0x0004;
        static SOUND: OnceLock<Vec<u8>> = OnceLock::new();
        let sound = SOUND.get_or_init(wav);
        // SAFETY: with `MEMORY` the first argument is a whole WAV file, which
        // lives as long as the program, as `ASYNC` needs.
        unsafe {
            PlaySoundW(sound.as_ptr(), std::ptr::null(), ASYNC | NO_DEFAULT | MEMORY);
        }
    }
}

#[cfg(test)]
mod tests {
    #[test]
    fn the_sound_is_a_whole_wav_file() {
        let wav = super::wav();
        assert_eq!(&wav[..4], b"RIFF");
        let size = u32::from_le_bytes([wav[4], wav[5], wav[6], wav[7]]) as usize;
        assert_eq!(size + 8, wav.len());
    }
}

//! The short sound that says a clip was saved.

/// Two rising notes as a 16-bit mono WAV file.
#[cfg_attr(not(windows), allow(dead_code))]
fn wav() -> Vec<u8> {
    const RATE: u32 = 44_100;
    const NOTE: u32 = RATE / 9;
    let data = 2 * NOTE * 2;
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
    for pitch in [880.0_f32, 1318.5] {
        for i in 0..NOTE {
            let t = i as f32 / RATE as f32;
            // Fades in fast and out slowly, so that it does not click.
            let edge = (i as f32 / 200.0).min(1.0) * (1.0 - i as f32 / NOTE as f32);
            let sample = (t * pitch * std::f32::consts::TAU).sin() * edge * 9_000.0;
            #[expect(clippy::cast_possible_truncation, reason = "within the range of i16")]
            let sample = sample as i16;
            out.extend_from_slice(&sample.to_le_bytes());
        }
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

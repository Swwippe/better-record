//! From the sound to lines of text.

use std::path::Path;
use std::sync::Arc;

use br_audio::wav::WavReader;
use br_core::MediaTime;
use whisper_rs::{FullParams, SamplingStrategy, WhisperContext, WhisperContextParameters, WhisperState};

use crate::sound::{Piece, Pieces, RATE, Voices};
use crate::{Control, Line, SpeechError};

/// Letters in a line: more cannot be read at once on a small screen.
const LINE_LENGTH: i32 = 42;
/// A line shorter than this flickers.
const SHORTEST: i64 = 700_000_000;
/// More threads than this do not make it faster.
const MOST_THREADS: usize = 8;

/// Writes down what is said in the WAV file at `track`. `language` is a code
/// such as `fr`; `None` to recognise it. `None` when cancelled.
pub fn transcribe(
    track: &Path,
    model: &Path,
    language: Option<&str>,
    control: &Arc<Control>,
) -> Result<Option<Vec<Line>>, SpeechError> {
    if !can_listen() {
        return Err(SpeechError::Processor);
    }
    whisper_rs::install_logging_hooks();
    let mut pieces = Pieces::new(WavReader::open(track)?);
    let mut state: Option<WhisperState> = None;
    let mut lines: Vec<Line> = Vec::new();
    while let Some(piece) = pieces.next()? {
        if control.is_cancelled() {
            return Ok(None);
        }
        let voices = Voices::new(&piece.samples);
        if voices.between(0, piece.samples.len()) {
            let state = match &mut state {
                Some(state) => state,
                // Loaded only when there is something to hear.
                none => none.insert(
                    WhisperContext::new_with_params(model, WhisperContextParameters::default())?.create_state()?,
                ),
            };
            let heard = state.full(parameters(&piece, pieces.length, language, control), &piece.samples);
            if control.is_cancelled() {
                return Ok(None);
            }
            heard?;
            read(state, &piece, &voices, &mut lines)?;
        }
        control.progress((piece.start + piece.samples.len()) as u64, pieces.length as u64);
    }
    tidy(&mut lines);
    Ok(Some(lines))
}

/// whisper.cpp is built for the processors of the last ten years.
fn can_listen() -> bool {
    #[cfg(target_arch = "x86_64")]
    {
        is_x86_feature_detected!("avx2") && is_x86_feature_detected!("fma") && is_x86_feature_detected!("f16c")
    }
    #[cfg(not(target_arch = "x86_64"))]
    true
}

fn parameters<'a>(
    piece: &Piece,
    total: usize,
    language: Option<&'a str>,
    control: &Arc<Control>,
) -> FullParams<'a, 'a> {
    let mut p = FullParams::new(SamplingStrategy::Greedy { best_of: 2 });
    // Half of the processor stays for the rest of the computer.
    let threads = std::thread::available_parallelism().map_or(2, |n| n.get() / 2);
    p.set_n_threads(i32::try_from(threads.clamp(1, MOST_THREADS)).unwrap_or(1));
    p.set_language(Some(language.unwrap_or("auto")));
    // What was said before makes it repeat itself after a silence.
    p.set_no_context(true);
    p.set_suppress_nst(true);
    p.set_token_timestamps(true);
    p.set_max_len(LINE_LENGTH);
    p.set_split_on_word(true);
    p.set_print_special(false);
    p.set_print_progress(false);
    p.set_print_realtime(false);
    p.set_print_timestamps(false);
    let (start, length) = (piece.start as u64, piece.samples.len() as u64);
    let progress = Arc::clone(control);
    p.set_progress_callback_safe(move |percent: i32| {
        let done = length * u64::from(percent.clamp(0, 100).unsigned_abs()) / 100;
        progress.progress(start + done, total as u64);
    });
    let cancel = Arc::clone(control);
    // whisper-rs 0.16 reads the closure back as a value of its own type, but
    // stores it as a boxed trait object: only for that type is it the same.
    // Any other closure reads random memory, and stops at random.
    let cancelled: Box<dyn FnMut() -> bool> = Box::new(move || cancel.is_cancelled());
    p.set_abort_callback_safe::<_, Box<dyn FnMut() -> bool>>(cancelled);
    p
}

fn read(state: &WhisperState, piece: &Piece, voices: &Voices, lines: &mut Vec<Line>) -> Result<(), SpeechError> {
    let sample = |centiseconds: i64| {
        let at = usize::try_from(centiseconds).unwrap_or(0) * RATE / 100;
        at.min(piece.samples.len())
    };
    let time = |sample: usize| {
        let nanos = (piece.start + sample) as u64 * (1_000_000_000 / RATE as u64);
        MediaTime::from_nanos(i64::try_from(nanos).unwrap_or(i64::MAX))
    };
    for segment in state.as_iter() {
        let text = segment.to_str_lossy()?.trim().to_owned();
        let (start, end) = (sample(segment.start_timestamp()), sample(segment.end_timestamp()));
        if !is_speech(&text) || !voices.between(start, end) {
            continue;
        }
        let (start, end) = voices.trim(start, end);
        lines.push(Line {
            start: time(start),
            end: time(end),
            text,
        });
    }
    Ok(())
}

/// Not a description of a sound, as `[Music]` or `(applause)`.
fn is_speech(text: &str) -> bool {
    let described = |open, close| text.starts_with(open) && text.ends_with(close);
    text.chars().any(char::is_alphanumeric) && !described('[', ']') && !described('(', ')') && !described('*', '*')
}

/// Lines follow each other, and stay long enough to be read.
fn tidy(lines: &mut Vec<Line>) {
    lines.sort_by_key(|l| l.start);
    for i in 0..lines.len() {
        let next = lines.get(i + 1).map(|l| l.start);
        let line = &mut lines[i];
        let wanted = line.end.max(MediaTime::from_nanos(line.start.as_nanos() + SHORTEST));
        line.end = next.map_or(wanted, |n| wanted.min(n));
    }
    lines.retain(|l| l.start < l.end);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sounds_are_not_speech() {
        assert!(is_speech("Bonjour !") && is_speech("(Oui) c'est ça"));
        for sound in ["[Musique]", "(applaudissements)", "*rire*", "...", ""] {
            assert!(!is_speech(sound), "{sound}");
        }
    }

    #[test]
    fn lines_do_not_overlap() {
        let ms = |v: i64| MediaTime::from_nanos(v * 1_000_000);
        let line = |start, end| Line {
            start: ms(start),
            end: ms(end),
            text: "a".into(),
        };
        let mut lines = vec![line(1000, 1100), line(0, 900), line(1500, 1600), line(1500, 3000)];
        tidy(&mut lines);
        let times: Vec<_> = lines.iter().map(|l| (l.start, l.end)).collect();
        assert_eq!(times, [(ms(0), ms(900)), (ms(1000), ms(1500)), (ms(1500), ms(3000))]);
    }
}

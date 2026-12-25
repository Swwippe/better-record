//! Listens to a real voice. Needs a model and a recording, so it only runs
//! when asked:
//!
//! `BR_TEST_SPEECH_MODEL=ggml-small-q5_1.bin BR_TEST_SPEECH_WAV=voice.wav
//! BR_TEST_SPEECH_TEXT="words to find" cargo test -p br-speech --release --
//! --ignored --nocapture`

#![allow(clippy::unwrap_used, clippy::print_stderr)]

use std::path::PathBuf;
use std::sync::Arc;
use std::time::Instant;

use br_speech::{Control, transcribe};

#[test]
#[ignore = "needs a voice model and a recording"]
fn a_voice_is_written_down() {
    let path = |name| PathBuf::from(std::env::var_os(name).unwrap());
    let wanted = std::env::var("BR_TEST_SPEECH_TEXT").unwrap_or_default().to_lowercase();
    let control = Arc::new(Control::default());
    let start = Instant::now();
    let lines = transcribe(
        &path("BR_TEST_SPEECH_WAV"),
        &path("BR_TEST_SPEECH_MODEL"),
        None,
        &control,
    )
    .unwrap()
    .unwrap();
    eprintln!("{} lines in {:.1?}", lines.len(), start.elapsed());
    for l in &lines {
        let s = |t: br_core::MediaTime| t.as_nanos() as f64 / 1e9;
        eprintln!("{:7.2} {:7.2}  {}", s(l.start), s(l.end), l.text);
    }
    let all = lines
        .iter()
        .map(|l| l.text.to_lowercase())
        .collect::<Vec<_>>()
        .join(" ");
    for word in wanted.split_whitespace() {
        assert!(all.contains(word), "{word} was not heard");
    }
    assert!(lines.windows(2).all(|l| l[0].end <= l[1].start));
    assert_eq!(control.per_mille(), 1000);
}

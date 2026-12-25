# 0024 - Captions are made on the user's computer

## Context

Captions need speech recognition. An online service would need a server or an
account, and would send away what people say while they record their screen.

## Decision

- `br-speech` runs OpenAI's Whisper models (MIT) with whisper.cpp (MIT),
  linked in through `whisper-rs`. No program is downloaded or started.
- Two models, fetched once from the address whisper.cpp's authors publish them
  at, and checked against a SHA-256 written in the code, also each time they
  are loaded: *Fast* (60 MB) and *Precise* (190 MB, the default).
- It runs only when asked, on half of the processor's threads, and stops while
  something is being recorded.
- The model invents sentences in silences, and gives loose times. Voices are
  found separately by their loudness: a line without a voice is dropped, and
  the others are trimmed to it.
- The lines go to the page, which puts them in the project like any other
  change: they can be undone, corrected and deleted. They are drawn by the
  compositor, so the preview and the export show the same thing.
- The webcam can be placed from the lines and the recorded input: full screen
  for someone who only speaks, beside the screen for someone who points at
  it, in its corner for someone who uses it. It makes ordinary blocks.

## Consequences

- Building needs CMake and libclang. Processors without AVX2 (before 2013) are
  told that captions are not available.
- `crates/br-speech/release.cmake` turns the optimisation on with Visual
  Studio: the `cmake` crate leaves it out, which made it ten times slower.
- Words light up in proportion to their length within a line: the model's word
  times are not reliable enough to use.
- `whisper-rs` 0.16 calls the abort callback through the wrong type; see
  `listen.rs` before updating it.

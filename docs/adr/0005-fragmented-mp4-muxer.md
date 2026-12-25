# ADR 0005: Fragmented MP4 muxer (`br-mux`)

Status: accepted

## Context

Recorded video must survive a crash, play everywhere (Windows' own player,
browsers, ffmpeg-based tools) without remuxing, and keep the capture's
variable frame times exactly. ADR 0001 ruled out `muxide`.

## Decisions

1. **Our own fragmented MP4 writer and reader, pure Rust,
   `#![forbid(unsafe_code)]`.** It has no dependency beyond `br-core`. The
   H.264 helpers (`h264`) moved here from `br-codec`, which re-exports them:
   the container and the encoder must agree on parameter sets and NAL
   framing, and the muxer must not depend on an OS backend.

2. **Layout.** `ftyp` and `moov` (init) are written once, then one `moof` +
   `mdat` per GOP:
   - `ftyp`: brand `iso6`, compatible `iso5`, `mp41`, `avc1`, `cmfc`;
   - `moov` holds an empty sample table and `mvex`/`trex`;
   - each `moof` holds `mfhd`, `tfhd` (default-base-is-moof), `tfdt`
     (version 1) and `trun` (data offset, and a duration, size and flags
     per sample);
   - a fragment closes when the next keyframe arrives, which gives its last
     sample an exact duration;
   - the very last sample repeats the previous duration.

3. **Sample entry.**
   - **Size.** `avc1` takes its width and height from the SPS in `avcC`:
     the even coded size, never the odd source size.
   - **`avcC`.** One SPS, one PPS, 4-byte NAL lengths.
   - **`colr`.** `nclx` 1/1/1, limited range, is always written. Encoders do
     not reliably write colour to the VUI (ADR 0004).
   - **`pasp`.** 1:1.

4. **Samples.** Annex B is converted to 4-byte length-prefixed NAL units.
   - Access unit delimiters are dropped.
   - In-band SPS and PPS are checked to be identical to `avcC` and dropped;
     a different one is an error, `ParameterSetsChanged`.
   - The writer rejects `pts != dts`, non-increasing times, negative times,
     a stream that does not start with a keyframe, and empty samples.

5. **Timescale: 10 MHz (100 ns) for recorded tracks.** The request was
   90 kHz; measurement changed it.
   - Every time is converted from its absolute value, never by summing
     durations. Durations are differences of converted times. So at any
     timescale, each time is within half a tick and durations add up
     exactly. This was tested over one hour of VFR times at 90 kHz.
   - Windows' MP4 source, however, rebuilds times by adding durations
     converted to 100 ns, truncated. With 90 kHz, native playback lost
     about 0.8 x 100 ns per frame: 107 x 100 ns after 140 frames, about
     20 ms per hour at 72 fps. That is an audio/video drift once audio
     shares the file.
   - With 10 MHz, which is also the unit of capture and Media Foundation
     times, native playback reports every capture time exactly (0 error
     over all frames).
   - `MPEG_TIMESCALE` (90 kHz) stays available. Distinct times within one
     tick are moved one tick later and counted (`tick_adjustments`).

6. **Crash safety.**
   - Each fragment is built in memory, written with one `write_all`, then
     flushed and synced (`sync_data`). The init segment is synced before
     the first fragment.
   - An existing file is never overwritten.
   - The reader validates each fragment:
     - `moof` is followed by a complete `mdat`;
     - the `trun` data offset points at the payload;
     - the sizes add up to the `mdat`;
     - every sample splits exactly into length-prefixed NAL units.
   - It stops at the first incomplete box. `repair` truncates the file to
     the end of the last complete fragment. It is idempotent.

## Verified

- **Truncation.** At every byte of the last fragment, recovery keeps
  exactly the complete fragments.
- **Repair on disk.** Tested on a path over 260 characters with accents
  and emoji.
- **End to end on Windows.** Frames from Intel Quick Sync, a 1281 x 721
  source coded as 1280 x 720, muxed to a file with accents and spaces:
  - the Media Foundation source reader decodes 140/140 frames at the
    exact capture times;
  - it derives BT.709 primaries, transfer and matrix and the 16-235 range
    from `colr`;
  - ffprobe reports h264 High 1280 x 720, tv/bt709/bt709/bt709,
    has_b_frames=0, and every frame read.
- **Crash end to end.** A file cut halfway through its last fragment is
  repaired, then decoded completely by Windows and by ffprobe.

## Not verified

- Native playback from a path over 260 characters. Writing, reading and
  repairing such paths are tested; Media Foundation's handling of them is
  not.
- QuickTime and browsers. They need a macOS runner or a browser test, in
  Phase 2.
- The audio track and the interleaving of several tracks (Phase 1b).

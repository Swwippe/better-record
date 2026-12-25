# ADR 0015: Sound

Status: accepted

## Decisions

1. **WASAPI through `windows`**, without a wrapper crate: the few calls we need
   are shared with the rest of the workspace. The `wasapi` and `rubato`
   dependencies are gone. Noise reduction is `nnnoiseless` (RNNoise,
   BSD-3-Clause), whose model is built in.

2. **Two files, never mixed.** `system.wav` (stereo) and `microphone.wav`
   (mono) in the segment, 16-bit, 48 kHz. Sample `n` is at `n / 48000` s from
   the origin of the segment, the same origin as the video. WAV survives a
   crash: recovery only rewrites the header.

3. **Packets are placed by their timestamp** (performance counter). Loopback
   sends nothing while nothing plays: the hole is filled with silence. Small
   drift between the device's clock and ours is resampled away; a real gap is
   filled. A lost or replaced default device is opened again.

4. **The mix is computed, not recorded** (`Program`): volumes, noise
   reduction and ducking are settings of the edit. The preview and the export
   read the same `Program`. Speed changes keep the pitch (WSOLA).

5. **In the preview, the picture leads.** The player aims at the picture shown
   when its samples will be heard, and corrects by at most 0.3 %.

6. **AAC-LC from Media Foundation** in the export, 1024 samples of priming
   hidden by an edit list.

7. **The microphone is off by default**; the choice is remembered on the
   computer.

## Verified

- Cuts, speed, silence, ducking and noise reduction on synthetic sound.
- Beeps of an exported file, decoded by ffmpeg, are within 1 ms of their time.
- With `BR_TEST_SOUND=1`, beeps played by the preview's player and recorded by
  loopback come back 44 ms late on the development machine. About 25 ms of it
  goes away in raw mode: it is added by the output's sound effects, before the
  loopback, and is not reported by Windows. A recording has it as well.

## Not verified

- Recording from a real microphone, and unplugging devices while recording.

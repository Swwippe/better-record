# ADR 0004: H.264 encoding on Windows (Media Foundation)

Status: accepted

## Context

Captured BGRA frames (ADR 0003) must become an H.264 stream that the MP4
muxer (step 6) can write without re-timing or re-ordering. The requirements:

- the same GPU and the same D3D11 device as the capture;
- no CPU copy on the main path;
- a software fallback;
- variable frame rate timestamps;
- no B-frames;
- BT.709 limited-range colour.

## Decisions

### Pipeline

```text
capture thread: BGRA ── VideoProcessor ──► NV12 surface (pool of 6) ── slot ──► encoder thread
                                               ▲                                     │
                                               └──── IMFTrackedSample released ◄──────┘
```

- **Conversion.** `ID3D11VideoProcessor` converts with explicit colour spaces:
  input `DXGI_COLOR_SPACE_RGB_FULL_G22_NONE_P709`, output
  `DXGI_COLOR_SPACE_YCBCR_STUDIO_G22_LEFT_P709`. Driver auto-processing is
  disabled.
- **Colour accuracy.** Checked against a CPU reference converter on colour
  bars: within 1 code value.
- **Odd sizes.** An odd width or height is cropped by one pixel at the
  right or bottom, never scaled (`nv12::encoded_size`).
- **Source resizes.** A source of another size (a resized window) is
  scaled to fit, centred, with black bars. The encoded size never changes
  within a stream.
- **One placement for every path (ADR 0009).** `nv12::Placement` decides
  the crop or the letterbox. The video processor uses it, and so does the
  renderer to map pointer positions.
  - Until ADR 0009, the CPU fallback instead cropped or padded at the
    top-left, so a resized window was placed differently without a video
    processor.
  - It now letterboxes the same way, with bilinear scaling
    (`nv12::place_bgra`).
- **Surface pool.** A surface is busy from conversion until Media
  Foundation releases the sample built on it (`IMFTrackedSample`
  allocator callback). The capture side never waits: without a free surface
  the frame is dropped and counted.
- **Threading.** Media Foundation objects are not `Send`. They live on one
  encoder thread, which receives only slot indices and times.
- **Fallbacks.**
  - With no video processor (WARP, basic display drivers), frames are read
    back and converted on the CPU.
  - A software encoder gets NV12 copied to memory.

### Encoder selection

1. Hardware MFTs are listed with `MFTEnum2` and the capture adapter's LUID,
   and sorted to put the adapter vendor's own encoder first
   (`MFT_ENUM_HARDWARE_VENDOR_ID_Attribute`).
2. **`MFTEnum2` does not filter by adapter on this machine.** It lists the
   NVIDIA and Intel encoders for either GPU.
3. What proves that an encoder runs on the capture adapter is
   `MFT_MESSAGE_SET_D3D_MANAGER` accepting the capture device. Intel Quick
   Sync rejects the NVIDIA device with `E_INVALIDARG`.
4. Any failure moves on to the next candidate. The last resort is
   Microsoft's software encoder.
5. The choice is logged at info level: the name, hardware or software, the
   adapter LUID, GPU or CPU input, and the rate control.

### Media types and settings

- **Media types.** Types start from the encoder's own proposal
  (`GetOutputAvailableType` / `GetInputAvailableType`), with our size,
  rate, bitrate, High profile and BT.709 limited colour set on top, as
  ffmpeg's `h264_mf` does. The same function rebuilds the output type after
  `MF_E_TRANSFORM_STREAM_CHANGE`; otherwise our attributes would be lost.
- **Rate control fallback.** Quality(70), then unconstrained VBR, then
  peak-constrained VBR, then CBR, then the encoder default. The result is
  reported, not assumed.
- **GOP and B-frames.** GOP = 1 s at the nominal rate. B-frames are set to
  0, and the bitstream is checked: `max_num_reorder_frames = 0` and
  `pts == dts`.
- **Keyframes by time as well (added with ADR 0007).** The GOP counts
  frames, and capture delivers far fewer while the screen is still
  (about 10 fps). A 60-frame GOP could then span 6 s or more: one MP4
  fragment that a crash would lose whole. Once `keyframe_interval` has
  passed since the last keyframe, `CODECAPI_AVEncVideoForceKeyFrame` is set
  for the next input and counted (`forced_keyframes`). Quick Sync and the
  Microsoft software encoder both honour it: frames 400 ms apart give a
  keyframe every 1.2 s instead of every 12 s.
- **No low-latency mode.** It makes Quick Sync take one frame at a time:
  1080p capture at 72 fps was encoded at about 66 fps, and 8 to 10 % of
  frames were dropped. Without it, 576 of 576 frames were encoded and none
  dropped.
- **Timestamps.** Sample times are the capture pts relative to the segment
  origin, in 100 ns units, strictly increasing (equal times are nudged by
  100 ns and counted). Durations are nominal.
- **First sample.** It carries `MFSampleExtension_Discontinuity`.

### Asynchronous MFT protocol

- One `ProcessOutput` per `METransformHaveOutput` event.
- After `MF_E_TRANSFORM_STREAM_CHANGE`, renegotiate and **wait for the next
  `METransformHaveOutput`**. Calling `ProcessOutput` again at once fails with
  `E_UNEXPECTED`: this was the cause of the Quick Sync failure, found by
  comparing against a minimal reproduction modelled on ffmpeg's `h264_mf`.
- Drain: `NOTIFY_END_OF_STREAM`, then `COMMAND_DRAIN`, then wait for
  `METransformDrainComplete`. Tests check that every queued frame comes out
  and that no surface is left held.

## Findings for step 6 (`br-mux`)

- **Write the `colr` box (`nclx`: primaries 1, transfer 1, matrix 1, full
  range 0) on every track.** Encoders do not reliably write colour to the
  VUI:
  - Microsoft's software encoder writes none;
  - Quick Sync writes the range only, with primaries, transfer and matrix
    unspecified (2).

  The container is therefore the source of truth.
- **Packets.**
  - They are Annex B, with SPS and PPS in band on every keyframe.
  - `avcC` comes from the first keyframe (`MfH264Encoder::avcc`).
  - `h264::annex_b_to_length_prefixed` converts the samples.
- **Times.** `pts == dts`, nanoseconds on the segment timeline, at 100 ns
  precision. ADR 0005 picks a 10 MHz track timescale: 90 kHz drifts in
  Windows' native playback.
- **Coded size.** The encoded size is even; the source geometry keeps the
  true size.

## Verified

Windows 11 26300, Iris Xe with Quick Sync, RTX 4070 Laptop.

| Path | Result |
|---|---|
| Quick Sync, GPU input, synthetic VFR source | 75/75 frames, pts preserved, 1 stream change, 0 leaks |
| Live capture 1080p at 72 fps, Quick Sync | 576/576 frames, 0 dropped |
| Software encoder (forced) | OK, decoded by ffprobe |
| WARP adapter (no video processor, no hardware encoder) | CPU conversion and software encoder, all tests pass |
| Capture on the RTX | NVIDIA MFT activation fails with `E_UNEXPECTED` (ffmpeg skips it too); falls back to software |

## Open points

- The NVIDIA MFT cannot be activated on this machine. NVENC through its own
  API may be worth adding when the capture adapter is NVIDIA (an external
  monitor on the dGPU).
- With no Intel or AMD encoder, three failed activations cost about 0.6 s at
  start.
- HEVC and 10-bit are out of scope for Phase 1.

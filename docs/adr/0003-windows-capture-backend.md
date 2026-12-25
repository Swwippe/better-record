# ADR 0003: Windows capture backend

Status: accepted

## Context

Phase 1 needs screen and window capture on Windows, with frames that stay on
the GPU and land on the same D3D11 device as the hardware encoder (step 5).

## Decisions

1. **Our own Windows Graphics Capture (WGC) backend, on `windows` 0.62.**
   We do not use `windows-capture` 2.0.1: it creates its own D3D11 device on the
   default adapter without `D3D11_CREATE_DEVICE_VIDEO_SUPPORT`, cannot accept
   ours, and uses a single-buffer frame pool.
2. **One shared `D3D11Device` per recording.**
   - It is created on the adapter that drives the captured display by default
     (`AdapterSelection::ForDisplay`), to avoid a cross-adapter copy on hybrid
     laptops.
   - It is created with video support, falling back to none (reported), and
     with multithread protection.
   - It is exposed with its adapter LUID, so the encoder, and later wgpu, can
     use the same GPU.
3. **Non-blocking callback.**
   - The `FrameArrived` callback takes the frame, timestamps it and hands it
     over with `try_send` on a bounded channel holding 2 frames, against a pool
     of 4 buffers.
   - A consumer that keeps up can therefore never starve the pool.
   - When the consumer is behind, the frame goes back to the pool and is
     counted as dropped.
4. **Explicit pacing, always.**
   - Measured on Windows 11 26300, 144 Hz display: left alone, WGC delivers
     about 60 fps quantized to vsync, which is **48 fps** (one frame every
     third vsync), while the captured app renders at 144 fps.
   - We therefore always set `MinUpdateInterval` to a whole number of vsync
     periods: the longest one that still gives at least the target rate.
     For 60 fps on a 144 Hz display that is 2 vsyncs, 72 fps, measured at
     71.7 fps.
   - The value is set 0.5 ms short of the target, so that jitter does not push
     a frame to the next vsync.
   - Before Windows 11 24H2 the property does not exist; this is reported as
     `frame_interval_applied: false`.
5. **The source is watched by polling.**
   - `GraphicsCaptureItem::Closed` never fired in our tests (own window, other
     process, CLI without a message loop).
   - A watchdog thread checks the source every 250 ms: for a window, the
     window still exists with the same owning process (handles are recycled);
     for a display, the monitor is still connected.
   - Either signal ends the session with `EndReason::SourceLost` /
     `ErrorCode::SourceLost`.
6. **Resize.**
   - When `ContentSize` changes, the pool is recreated at the new physical
     size inside the callback.
   - The frame that revealed the change is still delivered in its old buffer;
     `Frame::valid_size()` gives the usable region.

## Timestamps

- `pts` is `SystemRelativeTime`, in 100 ns QPC units, converted onto
  `br-platform`'s clock.
- Measured `arrival - pts` is about **-5 to +1 ms**. Frames arrive up to one
  refresh period *before* their pts, because the pts is the vsync the
  compositor targets and composition runs ahead of it.
- The analyzer therefore treats early arrivals within one period (+1 ms) as
  expected. Beyond that, or more than 1 s late, it reports a clock mismatch.
- None was observed. The two clocks share an epoch: a different epoch would
  show as seconds, not milliseconds.

## Cadence analysis

A long interval (more than 1.5 times the configured interval) is classified by
the frame that ends it:

- **Idle gap.** The frame is on time: the content was static. This is normal
  variable frame rate.
- **Stall.** The frame is late (more than 2 intervals, at least 8 ms), or the
  pool had run out of buffers just before.

Without explicit pacing, OS throttling would show up as idle gaps. This is why
pacing is always set.

## Verified on this machine

Windows 11 26300, Iris Xe, 144 Hz panel.

- Window frames are timestamped on our clock.
- A resize recreates the pool.
- A minimized window delivers 0 frames, and capture resumes on restore.
- Closing the window gives `SourceLost`.
- Primary display capture works.
- A missing window or display gives `SourceNotFound`.

## Not verified

- The Windows 10 code paths: no cursor exclusion before 2004, the border
  always shown, no pacing control.
- A display being unplugged during capture.
- HDR displays: the BGRA8 capture of an HDR desktop is tone-mapped by the OS.

## Follow-ups

- **Step 5:** encode from `Frame::texture()` on `D3D11Device`, with the region
  limited to `valid_size()`.
- **Step 7 (`br-input`):** hooks, cursor polling and the shortcut filter
  produce events on several threads. Merge them into one time-ordered stream
  before `InputLogWriter`, which rejects out-of-order times. Each source must
  be ordered, and they must be merged with a small reorder window.

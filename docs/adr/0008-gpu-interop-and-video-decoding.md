# ADR 0008: Shared GPU device, D3D11 to D3D12 interop and video decoding

Status: accepted

## Context

The editor shows recorded video at any time position, rendered by wgpu on
D3D12. The H.264 decoder with hardware acceleration on Windows is Media
Foundation's, and it decodes on a D3D11 device. We need:

- one D3D12 device per process (ADR 0002: a second one costs about 260 MB
  on NVIDIA);
- frames moved from D3D11 to D3D12 without a CPU copy or a CPU wait;
- random access that returns exactly the frame shown at a time, in a
  variable-frame-rate fMP4 with a 10 MHz timescale (ADR 0005);
- the colour of the recording (BT.709 limited range, from `colr`);
- survival of a device loss.

## Decisions

1. **One device, `br_gpu::GpuContext::acquire`.**
   - A process-wide registry keeps a weak reference to the live context.
     `AdapterRequest::Any` or the same LUID returns it.
   - Another LUID while it is alive is refused (`AdapterInUse`); a second
     device is never created.
   - The LUID is read from the D3D12 adapter (`IDXGIAdapter3::GetDesc1`).
   - A device the registry knows to be lost is replaced.
   - wgpu's uncaptured-error handler, which panics by default, is replaced
     by logging. Errors surface from the operations themselves.

2. **The D3D11 device lives on the GPU device's adapter.**
   - `VideoPlayback` creates it from the context's LUID
     (`AdapterSelection::Luid`), because shared textures cannot cross
     adapters.
   - `Nv12Importer` checks that both devices are on the same adapter
     (`AdapterMismatch`).
   - The D3D11 device is the one extra device. Media Foundation requires it;
     it is not a second D3D12 device.

3. **Decoding (`br_codec::mf::MfH264Decoder`).**
   - The in-box H.264 decoder MFT is set up as follows:
     - DXVA through `MFT_MESSAGE_SET_D3D_MANAGER` when the device has video
       support;
     - `MF_LOW_LATENCY`: our streams have no B-frames, so a frame comes out
       as soon as it is decoded;
     - NV12 output.
   - Without DXVA (WARP, CI runners), it decodes in software and uploads
     each frame into a D3D11 NV12 texture. The caller sees the same output
     (`DecoderInfo::hardware` says which path).
   - A `DecodedFrame` holds its decoder surface until it is dropped.

4. **Frame-accurate access (`br_codec::mf::Mp4VideoReader`).**
   - The sample index comes from `br_mux::read`, with exact 10 MHz ticks.
     A Media Foundation source would resample them to its own clock.
   - The frame shown at time `t` is the last sample starting at or before
     `t`.
   - Moving forward with no keyframe in between: the decoder continues.
     Otherwise it is flushed, and decoding restarts at the keyframe at or
     before the target. Frames before the target are dropped as they come
     out.
   - SPS/PPS come from `avcC` (the muxer strips them from samples,
     ADR 0005). They are put back before each keyframe
     (`h264::AvcConfig`).
   - Only the returned frame is kept. It is cached, so redrawing the same
     time decodes nothing. Every other surface returns to the decoder's
     pool at once (`frames_held() <= 1`).

5. **Interop (`br_gpu::d3d11::Nv12Importer`).**
   - **Shared ring:** three NV12 textures are created on D3D11
     (`SHARED | SHARED_NTHANDLE`), opened on D3D12 (`OpenSharedHandle`) and
     wrapped as wgpu textures (`texture_from_raw`,
     `create_texture_from_hal`).
   - **Copy on the D3D11 GPU timeline:** each frame is copied into the next
     slot with `CopySubresourceRegion`. The decoder's surfaces are a texture
     array, which cannot be shared.
   - **Two shared fences**, created on D3D12 and opened on D3D11:
     - `ready`: D3D11 signals it after the copy. The wgpu submission waits
       on it, staged with wgpu-hal's `Queue::add_wait_fence`.
     - `free`: the wgpu submission signals it (`add_signal_fence`). D3D11
       waits on it (`ID3D11DeviceContext4::Wait`) before writing the slot
       again.
   - **No CPU wait, no read-back:**
     - every wait is a queue wait;
     - D3D11 is flushed, never waited on;
     - nothing is mapped.

     `ImportStats::cpu_waits` is 0 by construction. The submission is
     labelled `br-gpu: import nv12` for profilers.
   - **Slot state:** D3D12 only reads the slots, in the common state they
     are shared in. They are implicitly promoted to shader resource and
     decay back after each submission, so wgpu never records a transition
     on them (initial use `RESOURCE`, usage `TEXTURE_BINDING` only).
   - **Ordering:** the staged wait and signal attach to the next submission
     on wgpu's queue. Imports must therefore come from the thread that
     submits, which is the single render thread of ADR 0002.

6. **Colour.**
   - `colr` (`nclx`) gives the matrix and range (`YuvConversion::from_codes`).
     A missing or unknown matrix falls back to BT.709 with a warning.
   - The conversion is a render pass:
     - luma is read 1:1;
     - chroma is sampled bilinearly at the H.264 default siting
       (`chroma_sample_loc_type` 0);
     - range expansion is folded into a 3x4 matrix.
   - The output keeps the video's non-linear values. sRGB targets are
     refused, because they would encode the values twice.

7. **Device loss.**
   - **Detection:** either device being removed is reported as
     `ErrorCode::DeviceLost`, a new stable code. It is detected in any of
     these ways:
     - wgpu's device-lost callback;
     - `ID3D12Device::GetDeviceRemovedReason`, checked before every frame,
       so a removal is seen before any work is submitted;
     - `ID3D11Device::GetDeviceRemovedReason`;
     - device-removed HRESULTs from the decoder.
   - **Rebuild:** `VideoPlayback` drops its whole pipeline, then builds it
     again on a new device and decodes the requested frame. The pipeline
     is the output texture, importer (slots, fences, conversion pipeline),
     reader, decoder, D3D11 device and GPU context. It gives up after 3
     consecutive failures.
   - **The old device must be released first.** D3D12 has one device per
     adapter and process. While anything holds the removed device,
     `D3D12CreateDevice` on that adapter returns it again, and wgpu skips
     the adapter. Observed: the rebuild moved from the Iris Xe to the RTX
     4070 while a test kept a reference.
   - **Consequence for the app:** every object of a lost device must be
     dropped before acquiring again. With the single render thread of
     ADR 0002, that is the order of the rebuild.

## Verified

Windows 11. GPU device on the Intel Iris Xe (the default adapter). The test
video is made by our encoder (NVIDIA H.264 MFT) and our muxer:

- 640x360, 150 frames;
- irregular spacing from 8.3 to 100 ms, with the first frame at 50 ms;
- 10 MHz, 5 GOPs.

Each frame carries its index as binary bars, and the test reads back what
each request returned. DXVA decoding was used.

- **Exact times:** the 150 frame times read back equal the written ones.
- **Exact frames:**
  - every frame's time, and every midpoint between frames, returns the
    right frame;
  - a time before the first frame returns frame 0.
- **Scrubbing:** 400 pseudo-random seeks, forwards and backwards, all
  return the right frame.
  - At most one decoder surface is held after each step.
  - Local video memory went from 178 to 180 MB (limit in the test: 32 MB).
  - No CPU wait.
- **Colour:** six flat patches survive capture-style encoding, decoding and
  conversion within 2/255 per channel: the primaries, grey 128, white and a
  dark blue.
- **Device loss:**
  - after `ID3D12Device5::RemoveDevice`, the next frame detects the loss;
  - the pipeline is rebuilt on the same adapter with a new generation, and
    the old context is freed;
  - the requested frame is correct, a backward seek still works, and
    nothing panics.
- **Single device:** two playbacks, `acquire(Any)` and `acquire(Luid(same))`
  return the same context; another LUID is refused.
- **Other adapters:** the same four tests pass with `BR_TEST_ADAPTER_LUID`:
  - RTX 4070, DXVA: video memory 184 MB before and after scrubbing;
  - WARP, software decoding with upload: 257 MB before and after.

  This software path is the one CI runners use. Its first CI run failed:
  the plain memory buffers given to the software decoder have no
  `IMF2DBuffer`. They are now read with the output type's default stride.

## Not verified

- **A real driver reset** (TDR, `dxcap -forcetdr`, driver update). The test
  removes the D3D12 device, but not the D3D11 one: a real TDR removes both.
  The D3D11 path is covered only by the error classification.
- **A profiler capture** (PIX, GPUView) of the fence pairs. That no CPU wait
  or read-back happens rests on the code paths and the counters.
- **Process memory with NVIDIA as the GPU device** (ADR 0002 measured
  260 MB for its D3D12 driver), including the extra D3D11 decode device.
  Only local video memory was measured.
- **Mixed adapters**, for example a video recorded on one GPU and played on
  another: decoding does not depend on it, but it was not tested.

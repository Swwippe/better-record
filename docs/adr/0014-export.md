# ADR 0014: Export to MP4

Status: accepted

## Decisions

1. **Same picture as the preview.** `br-engine::export` draws each frame with
   `Recording::picture` and the compositor, at times `n / fps`. Only the canvas
   size differs. It works on a copy of the edit taken at the start.

2. **On the GPU to the encoder.** The composed frame is copied to a shared BGRA
   texture (`BgraExporter`, the way back of `Nv12Importer`): D3D12 signals a
   shared fence when it is drawn, D3D11 when the video processor has read it.
   The CPU only waits for a free encoder surface (`encode_waiting`); no frame
   is dropped.

3. **One way to submit** (`GpuContext::submit`). wgpu attaches staged fences to
   the next submission on the queue, whoever makes it. The preview, thumbnails
   and the export run on different threads, so submissions take a lock.

4. **A classic MP4** (`br-mux::progressive`), not a fragmented one: editing
   programs and web sites handle it better. Room for the index is kept in
   front of the media and filled in at the end; if it does not fit, the index
   goes last. Constant frame rate, H.264 High, BT.709 limited range.

5. **Nothing half-done.** The file is written as `<name>.<pid>.part` next to
   its destination and renamed when complete. Cancelling, an error or closing
   the app removes it and leaves an existing file as it was.

6. **Sizes.** 1080 or 2160 lines on the short side, at 30 or 60 fps, limited to
   4096 on the long side (H.264 hardware encoders).

7. **A lost GPU device ends the export** with an error; it is not resumed.

## Not yet

- HEVC. (Sound: ADR 0015; cuts and speed: ADR 0016.)

## Verified

- A video whose frames carry their number, exported, read back through the
  file's index and decoded: every frame is the expected one, colours within 5.
- 1080p60 and 4K60 files read by ffprobe and decoded by ffmpeg without errors.

## Not verified

- Long exports (over some minutes), and a full disk.

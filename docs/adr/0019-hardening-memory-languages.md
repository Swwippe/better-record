# ADR 0019: Hardening, memory, languages and settings

Status: accepted, 2026-12-23

## Hardening

- One app at a time: a second launch shows the running window.
- A recording needs 1 GB free to start and ends cleanly below 400 MB. The
  computer and its screen stay awake while recording, and the computer while
  exporting.
- Release builds write a log (`%LOCALAPPDATA%\Better Record\logs`), panics
  included. The settings page shows its folder.
- When the window closes, everything is stopped and saved, then the process
  ends itself: drivers and media components can keep threads that would
  otherwise hold it open.
- A video shown smaller than it was recorded is averaged over the pixels each
  output pixel covers, instead of skipping some of them.

## Memory

Most of the memory was the web view's, not ours.

- The page is drawn without the GPU by default (`--disable-gpu`). Its GPU
  process loaded a whole graphics driver to draw a few panels. The recording,
  the preview and the export have their own device and are not affected. The
  cost is a page limited to about 60 images per second; "Very smooth
  animations" brings the GPU back at the next start.
- Browser parts a local page never uses are off, there is one renderer
  process, and the web view is asked to give memory back while its window is
  not focused.
- `wgpu` allocates in small blocks (`MemoryHints::MemoryUsage`).
- The GPU device, the decoders and the preview exist only while a project is
  open.

Every window must be created with the same browser arguments: they share one
browser process. That is why the main window is built in `lib.rs` from
`tauri.conf.json` (`"create": false`).

## Languages

The page speaks English, French, Spanish, German, Portuguese and Italian. It
takes the first language of the computer it knows, or else English; the
settings can force one. Texts are written in English in the code and are the
keys of the dictionaries (`src/i18n`): a text missing from one of them does not
compile. Texts are read when the page loads, so changing the language reloads
it. Titles of system dialogs are given by the page.

## Settings

What only the page needs is in its local storage; what the app needs without
it (recordings folder, page drawn by the GPU) is in `settings.json`, in the
app's configuration folder, replaced in one go.

## Controls while recording, and pauses

While recording, the main window leaves the screen (a setting) and stops
drawing; a small window over everything has the time, pause and stop. It is
excluded from capture, never takes the keyboard, and clicks on windows that are
excluded from capture are not recorded, so that Stop does not make a zoom. The
open project is closed first: its GPU device and decoder would compete with the
recording.

A pause keeps nothing of the screen, the webcam, the sounds, the clicks and the
keys; only the pointer's place and shape are followed, to be right when the
recording goes on. The files keep the computer's time (silence in the sounds,
no frame in the videos) and the clips leave the pauses out: tracks cannot
drift apart, and a crash keeps the pauses already made.

## macOS and Linux

The app itself is Windows only. The project format, the zooms, the mixing and
the rendering build on the three systems; capture, input, sound, encoding,
decoding, the GPU sharing and the native preview do not exist elsewhere yet.

- macOS: ScreenCaptureKit for the picture and the sound, VideoToolbox to
  encode and decode, IOSurface to share pictures with Metal, a `CAMetalLayer`
  view for the preview. It needs a Mac to be tested, and a paid Apple
  Developer account to be distributed without warnings.
- Linux: the ScreenCast portal and PipeWire for the picture and the cursor,
  PipeWire for the sound, VA-API or Vulkan Video to encode, with a software
  fallback. Global clicks and keys are not available to apps under Wayland, so
  the automatic zooms would have to rely on the cursor alone. No supported way
  was found to put a native preview inside a WebKitGTK window under Wayland:
  it needs its own prototype first.

## Memory, second pass (2026-12-23)

Measured step by step on the Intel GPU of the test laptop (private memory):

- **Encoders were never shut down.** A hardware encoder of Media Foundation
  keeps itself, its surfaces and the device alive until
  `IMFActivate::ShutdownObject`: 125 MB stayed after each recording. Four
  recordings in a row went from 594 MB to 162 MB. A test records six times.
- **Drivers keep freed memory.** `D3D11Device` calls `IDXGIDevice3::Trim` when
  it goes away: 162 MB became 22 MB after a recording, and a closed project
  leaves 66 MB instead of 142 MB. Trimming a device in use gains almost nothing.
- **The descriptor table of wgpu** has room for a million views by default,
  61 MB of system memory here. `max_non_sampler_bindings` is now 16 384.
- **Background pictures** are made as large as the canvas needs (steps of 512
  pixels) rather than kept at 2560 x 1440: 15 MB instead of 41 MB in a preview.

- **Low-latency mode** of the encoder: 16 MB less with Intel at 1080p, same
  file size, no picture dropped at 3840 x 2160, 60 per second.

What remains with a project open is mostly the graphics drivers (55 MB once a
device exists, 25 MB of it because wgpu looks at every card) and the decoder.

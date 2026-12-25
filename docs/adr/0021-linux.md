# ADR 0021: Recording on Linux

## What works

`br record --out` records a display or a window on X11, with the sound of the
computer, the microphone, the pointer, the clicks, the shortcuts and the
cursor pictures. The bundle is the same as on Windows, so a recording made on
one system opens on the other.

| Part | How |
|---|---|
| Picture | X11 shared memory (MIT-SHM), woken by DAMAGE; Composite for a window, so it can be covered |
| Encoding | OpenH264, on the processor, constant quality |
| Sound | The PulseAudio protocol, which PipeWire also speaks |
| Input | XInput2 raw events, XFixes for the cursor |

`br-engine` keeps one session for every system. What differs is in
`backend/windows.rs` and `backend/linux.rs`.

## Choices

- **X11 before Wayland.** X11 can be tested on a virtual display, here and in
  CI. Wayland needs the desktop portal and PipeWire: a dialog for each
  recording, and no global pointer position outside the video stream.
- **OpenH264, Cisco's own build.** Cisco's H.264 patent licence only covers the
  binaries that Cisco distributes, under four conditions
  (`crates/br-codec/src/openh264/LICENSE-CISCO.txt`), so the app never contains
  it. It is downloaded from Cisco to `~/.local/share/better-record` when the
  app first starts, or when it is first needed, and checked against a known
  SHA-256 before each use. The settings show Cisco's notice beside a switch
  that turns it off and deletes it; nothing can then be recorded or exported.
  Version 0.1.0 had OpenH264 compiled from source instead.
- **Pointer polling.** Programs can move the pointer without a raw event. Its
  position is also read when nothing else happens; those moves are counted as
  `polledMoves`.
- Typed text is not recorded, as on Windows: only shortcuts and special keys.

## Controls of a recording

No window can be left out of the picture of a display. The controls go to
another display; with a single one, they are an icon with a menu in the panel
of the desktop. When that menu stops the recording, the clicks of its last two
seconds make no automatic zoom.

## What it costs

i7-12700H, release, virtual 1920 x 1080 display:

- Recording a terminal that scrolls, with sound: about 31 % of one core and
  80 MB of memory at most, no picture dropped.
- OpenH264 alone, pictures changing everywhere (the worst case), no picture
  dropped:

| Picture | One core |
|---|---|
| 1920 x 1080, 60 per second | 82 % |
| 2560 x 1440, 60 per second | 151 % |
| 3840 x 2160, 30 per second | 193 % |

## Not done

- Encoding on the graphics card (VA-API, NVENC): see ADR 0026. Wayland came
  with ADR 0025, the webcam and the text cursor with ADR 0026.
- Playback, preview and export, so the desktop app.

## Not verified

Everything ran on virtual displays (Xvfb, in WSL and in CI) with a virtual sound
card. No recording was made on a physical Linux computer.

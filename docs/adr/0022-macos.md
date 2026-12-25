# ADR 0022: Recording on macOS

## What there is

`br record --out` records a display or a window, with the sound of the
computer, the microphone, the pointer, the clicks and the shortcuts, into the
same bundle as on Windows and Linux. macOS 13 or later.

| Part | How |
|---|---|
| Picture | ScreenCaptureKit, straight in the format of the encoder (NV12, BT.709) |
| Encoding | VideoToolbox, on Apple's media engine; the picture is never copied |
| Sound of the computer | ScreenCaptureKit, before it goes to an output: no virtual driver |
| Microphone | An audio queue |
| Input | Event taps that only listen |

## Choices

- **Coordinates.** macOS places everything in points, with a different number
  of pixels per point on each display. `layout.rs` turns them into pixels, so
  that a position is exact inside each display and displays never overlap.
- **The first picture.** A stream takes a while to start, and then only sends
  what changes. It is started before the recording; the last picture it sent
  becomes the first one.
- **A window that is resized.** Its pictures are left out until the stream has
  the new size, because they do not fill the frame.
- **Shortcuts need a permission** (Input Monitoring). Without it the recording
  goes on without them, and the log says so. Option alone is not a shortcut:
  it types characters. Typed text is never recorded.
- **The shape of the pointer** comes from `currentSystemCursor`, which Apple
  has deprecated without a replacement. When it gives nothing, the pointer is
  recorded as an arrow.

## Not done

- The webcam and the text cursor came later: see ADR 0026.
- Playback, preview and export, so the desktop app.
- Signing and notarization, needed to distribute an app. They require a paid
  Apple developer account.

## Not verified

Everything ran on GitHub's virtual Macs (Apple Silicon, one display of 1024 x
768 at one pixel per point). No recording was made on a physical Mac: Retina
displays, several displays, a real microphone and the permission dialogs are
still to be tried.

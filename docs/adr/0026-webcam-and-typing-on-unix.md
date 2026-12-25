# 0026: Webcam and typed text on Linux and macOS

The webcam recorder of `br-engine` is the same on the three systems. What a
system brings is a `PictureSource` (`br-codec/src/webcam`), which gives
pictures in the form its encoder takes.

## Webcam

| | Linux | macOS |
|---|---|---|
| Interface | V4L2 | AVFoundation |
| Pictures | YUYV, NV12, I420, MJPEG | NV12 from the system |
| Size | Up to 1280 x 720 | 1920 x 1080 if the camera has it |
| Permission | None (the `video` group, on some systems) | The system asks once |

- 1280 x 720 on Linux, because pictures are encoded on the processor there.
- Virtual cameras (OBS, v4l2loopback) are ordinary devices on both systems.
- A camera that gives nothing for 4 seconds is taken as unplugged: what it
  filmed is kept, and the screen goes on.

## Where text is typed

Applications tell the place of their text cursor to accessibility tools.
We ask only after a key was pressed. Which key is not passed on; password
fields are left out.

- **Linux, X11**: AT-SPI. GTK applications always answer. Browsers and Qt
  applications answer when accessibility is on in the desktop's settings; we
  do not turn it on, because it slows them down.
- **Linux, Wayland**: not possible. Applications do not know their place on the
  screen there.
- **macOS**: needs the Accessibility permission. We do not ask for it; the
  README says how to give it.

## Not verified

- No real webcam was used on Linux or macOS. Linux is tested in CI with a
  virtual camera (v4l2loopback).
- The text cursor is tested with GTK 3 on a virtual X11 display, and not at all
  on macOS, where CI cannot give the permission.

## Not done

Encoding on the graphics card on Linux (VA-API, Vulkan Video, NVENC). Neither
the development computer's Linux nor CI has a card that can encode, and a
driver path that never ran would put recordings at risk.

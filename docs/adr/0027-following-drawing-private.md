# 0027: Following the pointer, drawing, private information

Status: accepted

## Going from display to display

One display is captured at a time and there is one video. When the pointer
has been on another display for 180 ms, its capture is opened on a thread of
its own; the current one goes on until the first picture of the new one is
encoded. That picture's time is written in `geometry.json` with `cut: true`.
The renderer slides one picture out and the other in at that time, and
nothing (camera, shutter, click rings, drawn lines) goes across a cut.

Recording every display and choosing later was refused: it costs as many
encoders as displays. A display of another shape gets black bars. Under
Wayland the desktop chooses what is recorded, so this is not offered.

## Drawing

The pointer draws while Ctrl and the left Alt key are held (never the right
one: Windows reports AltGr as Ctrl and Alt). The lines are not recorded: they
come from the pointer's log, so they stay sharp in a zoom, and their colour
can be changed or they can be hidden later. A shortcut typed meanwhile takes
the line back.

On Windows and macOS the lines are also shown on the screen, in a window that
the recording leaves out: `WDA_EXCLUDEFROMCAPTURE` on Windows, and on macOS the
filter that already leaves out this application's windows. X11 and Wayland have
no such thing, and the lines would be there twice: on Linux they are only in
the video.

## Private information

`br-privacy` reads a picture every 400 ms, when it changed, and looks for addresses,
numbers, passwords and keys with written rules. Nothing is sent and nothing
found is logged. Each text is followed from picture to picture; while it
moves, the blurred area covers where it was and where it goes. The user
chooses what to blur: the search can miss some.

The text is read by the system: `Windows.Media.Ocr`, and Vision on macOS. Linux
has nothing like them, so `ocrs` (MIT or Apache-2.0, in Rust) reads on the
processor. Its models are licensed under CC BY-SA 4.0 and only know the
unaccented Latin alphabet, which is enough for what is looked for. They are not
shipped: 13 MB are downloaded from their author the first time, checked, and
kept. The page says so. Tesseract was refused: a C++ library that would have to
be on the user's computer.

At a cut the search starts again from nothing, and looks at the first picture
of the new display, so that no blur goes over to another display.

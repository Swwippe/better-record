# ADR 0012: Camera and cursor motion

Status: accepted

## Context

The project schema has described zooms, springs, cursor smoothing and idle
hiding since step 1. The renderer now draws them. The preview, seeking and the
future export must show the same picture at the same time of the recording.

## Decisions

1. **A simulated camera, sampled by time** (`br-render::camera`).
   - Three springs (scale, horizontal pan, vertical pan) run in steps of
     1/120 s from the start of each zoom until the camera is at rest. This
     happens once, when the zooms change; a frame interpolates the result.
   - Each step is the exact solution of the damped oscillator, so any
     stiffness and damping the schema accepts is stable.
   - The default stiffness goes from 180 to 80 (critically damped): the zoom
     takes about 0.75 s instead of 0.5 s. No earlier build drew zooms.

2. **Pan is a fraction of the available room** (-1 to 1), not a position. The
   video's edges therefore never come further in than without a zoom,
   whatever the springs do.

3. **Following the pointer.** A zoom opens on where the pointer is 0.8 s after
   its start, and then keeps the pointer in the middle. A slack of 8 % of the
   view spares it the smallest movements. At the edge of the recording the
   camera stops, as nothing lies beyond it. With `Follow::Centered`, a choice
   of the user, the camera is faster, has almost no slack, and goes past the
   edge by up to a quarter of the view, where the background shows. The camera aims ahead by about the
   delay of the springs, which is possible because the recording is known.

4. **The background stays.** Only the video, its corners, its shadow and the
   cursor are enlarged (`Layout::with_view`). Vector cursors are redrawn for
   the enlarged size, in steps of a quarter of an octave.

5. **Cursor smoothing without delay** (`CursorTrack::smoothed`). The path is
   averaged over a window centred on the frame's time (at most 380 ms on each
   side), narrower next to a click. What the average misses a click by is
   added back around it, fading over 350 ms, so the pointer glides through
   the exact place. While a button is held the recorded path is shown.

6. **An unused pointer fades out** after `hide_when_idle_ms`, and is back
   before it moves again. Clicks and scrolling count as use.

7. **Automatic zooms** (`br-render::autozoom`), from clicks and typing.
   - The camera has arrived when the click happens, and leaves 1.6 s after
     the last one. Clicks less than 2.5 s apart share a zoom, as do zooms
     that would leave less than 1.2 s between them.
   - Clicks in the last second are ignored: they stop the recording.
   - They are made once, when a recording ends or is repaired. Afterwards
     only the user asks for them again; zooms the user made or changed
     (`ZoomOrigin::Manual`) are kept.

8. **Editing.** The page sends the whole list of zooms in integers, which is
   validated and applied as a whole or not at all, and saved like the scene.
   In the app, zooms do not overlap.

9. **Typing** (`br-render::typing`, `br-input::win::caret`). While text is
   typed, zooms that follow the pointer follow the text caret.
   - A zoom opens with the caret at 30 % of the view, which leaves room for
     the text to come. The camera moves once the caret passes 75 %, and
     never leaves for the next line before the current one is finished.
   - The caret's place comes from the application: the system caret, else the
     one published for magnifiers (browsers and Electron applications), else
     UI Automation. A small field without a caret stands for it. The requests
     run on a thread of their own, at most every 120 ms.
   - **Privacy.** The keyboard hook only tells that thread that some key was
     pressed. `input.bin` gets places and times (`InputKind::Caret`), never
     keys. A caret outside the recorded area is dropped, as are Win32 password
     fields and those UI Automation reports. A browser's password field is not
     recognized; its caret then shows no more than the video does.
   - Older recordings have no caret places: their zooms use clicks only.

10. **Even frame times** (`FrameClock`). While playing, the preview draws at
    times spaced by the measured frame period instead of the moment each frame
    was started, which varied by some milliseconds and made motion shake.

## Tests

- Camera: no overshoot, no jump, never inside its frame's edges with an
  erratic pointer and chained zooms, pointer kept near the middle.
- Cursor: exact at clicks, during drags and when still; no jump.
- Typing: the caret stays in the picture over two lines; places recorded from
  a real text field, none from a password field.
- On the GPU: the enlarged video and its cursor land within 0.6 px of where
  the layout says.
- Bundles: zooms made once, kept when changed, not recreated when deleted.

## Not verified

- Typing in applications other than a Win32 text field; Edge was checked by
  hand for the caret's place only.
- The feel of the motion on long, real recordings.
- Zooms triggered by the pointer settling without a click are not made.

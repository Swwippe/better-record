# ADR 0013: Tilt, motion blur and click animation

Status: accepted

## Decisions

1. **One composer** (`br-render::recording::Recording::picture`): time, canvas
   size and edit in; layout, shutter, cursor and clicks out. The preview uses
   it and the export will, so that both show the same picture.

2. **Tilt comes from the camera's movement.** The speed of the picture, in its
   widths per second, goes through `tanh` (bounded) and a spring (no jumps)
   when the camera is simulated. It is zero at rest: a still picture is flat
   and as sharp as before. Full strength is 14 degrees, the default half.

3. **The tilt is a projective map** about the canvas's centre
   (`layout::Projection`). The video and its shadow are drawn by a full-canvas
   pass that maps each pixel back; the cursor and the clicks are moved and
   resized with it, but keep facing the viewer. When tilted, the video's edges
   may come slightly further in than decision 2 of ADR 0012 says.

4. **Motion blur averages a shutter interval** of at most 1/30 s centred on
   the frame, in linear light with premultiplied edges.
   - Video: positions between the layouts at opening and closing, one sample
     per 1.5 px of movement, 24 at most. Shadow and background are not blurred.
   - Cursor: the same along its path on the canvas, camera included.
   - Below half a pixel of movement a single sample is taken, so a still frame
     is exactly the unblurred one.
   - The blur is the camera's: movement inside the recorded video is not
     blurred, which would need motion vectors.

5. **Click animation**, one of five (`ClickEffect`), attached to the video and
   under the cursor, four shapes at most at the same time:
   - ring (480 ms), ripple (a second ring 140 ms later), pulse (a disc); the
     cursor shrinks by 18 % while pressed;
   - tilt: the cursor itself tips over in 3D around its hotspot, which stays
     on the click (`Projection::turn`, seen from close for a strong perspective);
   - none.

6. **Existing projects** keep the tilt they were saved with, which is none.
   Motion blur, absent from their file, takes its default.

## Not verified

- Frame rate of the preview with full blur on an integrated GPU.

# ADR 0009: Renderer v0 and cursor alignment (`br-render`)

Status: accepted

## Context

The editor draws the recorded video on a canvas: a background, padding,
rounded corners and a shadow. On top of it goes the cursor, re-drawn from
the input log, because capture excludes it (ADR 0003).

The cursor must land on what it pointed at, within one physical pixel:

- at 100 % and 150 % DPI;
- with odd window sizes;
- when a captured window is resized (letterboxed, ADR 0004) or dragged.

Edges must have no dark fringes. The same render graph must serve off-screen
targets (tests, export) and the preview swapchain (step 11).

## Decisions

1. **One placement, shared.**
   - `br_codec::nv12::Placement` is the only definition of where a captured
     picture lands in the encoded frame: odd edge cropped, other sizes
     letterboxed on even coordinates.
   - Three users share it:
     - the video processor;
     - the CPU fallback, which used to crop at the top-left instead
       (fixed, ADR 0004);
     - the renderer's mapping.

2. **Mapping (`br_render::mapping::CaptureMapping`).**
   - Input:
     - positions in physical desktop pixels;
     - the capture geometry over time (initial geometry plus
       `geometry.json`);
     - the placement.
   - Output: encoded video pixels.
   - Positions are continuous: a pointer at `(x, y)` covers pixel `(x, y)`
     with its hotspot pixel.
   - Window moves are interpolated between geometry samples. Size and scale
     changes are steps.

3. **Sampling the pointer and the window together.**
   - The capture geometry is polled in the hook thread's 8 ms tick, right
     after the pointer, and both carry the same timestamp (ADR 0006).
   - Before, it was polled every 50 ms on the writer thread and timed
     before that thread's disk writes. A dragged window then drifted
     against the pointer by several pixels.
   - Positions are only written when they change. Two samples more than
     25 ms apart therefore mean the value held still in between: it is
     held, not interpolated. Interpolating across such a gap made a still
     pointer drift towards its next position before it moved (measured:
     2 px over 400 ms).

4. **Colour and premultiplied alpha.**
   - The video arrives as RGBA from the playback pipeline: NV12 BT.709
     limited range, converted with the `colr` matrix (ADR 0008). It is
     sampled through an sRGB view, so samples are linear light.
   - Every layer outputs premultiplied, linear-light colour and blends with
     premultiplied "over" on an sRGB target. The GPU blends in linear light
     and encodes on store.
   - Cursor images are uploaded premultiplied in linear light, as `Rgba16Float`,
     so that filtering a transparent texel adds nothing. That is what keeps
     fringes away from cursor edges and rounded corners.
   - The gradient is interpolated in sRGB, like CSS, then converted.

5. **Layers v0** (one render pass):
   1. the gradient or solid background;
   2. the analytic shadow: a rounded box convolved with a Gaussian, exact
      along x with `erf`, and 4-step numeric integration along y within
      3 sigma;
   3. the video with `sdRoundedBox` coverage;
   4. the cursor sprite.

   Frame lengths are fractions of the canvas's shorter side.

6. **Cursor shapes.**
   - Standard kinds are re-drawn from our own vector descriptions, at the
     exact size they are shown at:
     - arrow, text, pointer and crosshair;
     - the four resize arrows, move and not-allowed.

     The descriptions are signed distance fields in a 32-unit box, black
     with a white outline, with their own hotspot. The box's physical size
     is the captured bitmap's width (which follows the user's cursor size
     setting) or 32 times the display scale.
   - Wait, progress, help and custom cursors use the PNG captured into
     `cursors/`.
   - `CursorArt::Captured` keeps the captured bitmaps for every shape.
   - At a 1:1 scale the sprite snaps to whole pixels, so a captured bitmap
     stays sharp; the hotspot then moves by at most half a pixel.

7. **Target-agnostic graph.**
   - `Compositor::render` draws into any view of an sRGB format: an
     off-screen texture in tests and export, or an sRGB view of the
     swapchain.
   - `VideoPlayback`'s output declares the sRGB view format the compositor
     samples it through.

## Verified

- **Mapping, on GPU** (off-screen, read back, WARP on CI): the drawn
  hotspot against the expected position, in physical pixels.

  | Case | Error |
  | --- | --- |
  | Display at 100 % | 0.00 |
  | Display left of the primary at 150 %, negative x | 0.00 |
  | Odd 641x361 window | 0.00 |
  | Window resized to 960x360, letterboxed by 2/3 | 0.25 |
  | Dragged window between geometry samples | 0.00 |
  | Canvas at 2.25x with padding | 0.01 |

- **End to end on Windows 11, Intel Iris Xe:**
  - A real window in another process paints a white 8x8 marker. The
    pointer is put on its centre with `SetCursorPos`, then the window and
    the pointer are dragged together at 1 px per 4 ms.
  - The bundle is recorded with `RecordingSession`, decoded with
    `VideoPlayback`, and the marker is located in each decoded frame.
  - Still frames: error 0.01 px. This shows the Windows Graphics Capture
    window frame starts at the visible frame bounds recorded in
    `geometry.json`.
  - Steady drag: over 20 consecutive runs, every frame was within 1 px
    (0.01 to 0.99 px).
  - The first and last 30 ms of the drag are not checked. When the speed
    changes, linear interpolation between samples 8 ms apart is off by up
    to speed times period: one stop frame measured 3.3 px at 250 px/s.
    The extended frame bounds that DWM reports also follow `SetWindowPos`
    by up to a composition. This is a limit of sampling: on the real
    screen, a dragged window lags the pointer too.
  - The simulated drag moves the window, then the pointer. A sample taken
    between the two calls sees them one step apart. Before the fixes of
    decision 3, dragged frames reached 1.4 to 8 px.
  - The test requires:
    - every still frame within 1 px;
    - 90 % of steady dragged frames within 1 px, and none beyond 2.5 px.
  - The test window repaints only a blinking pixel. When it repainted its
    whole client area, DWM sometimes composed it half-way through
    `WM_PAINT`, marker erased: about 1 run in 5, on CI too, until a
    diagnostic showed the mapping on the marker's place and the marker
    missing from the frame.
- **Cursor art:** a standard arrow at 100 % and 150 % has its tip on the
  hotspot pixel, nothing beyond the outline, and a black body. Vector
  rasters are premultiplied.
- **Colour:** eight sRGB colours pass through the video layer within 1/255.
  The gradient is monotonic, with its ends on the stops and mid-grey in the
  middle.
- **Fringes:** on white, rounded corners and a soft white cursor drawn at
  3.37x with fractional offsets leave no pixel below 254/255.
- **Shadow:** darker just below the frame, fading with distance, absent far
  away and inside the frame.

## Not verified

- A real DPI change: the machine is at 100 %. The 150 % cases are
  synthetic, but the mapping only uses physical pixels.
- A window crossing between monitors with different scales during a
  recording (a geometry step, not interpolated).
- The look of our cursor art next to the system's at large zoom levels;
  this is a design review.
- A drag performed by Windows itself (title bar held with the mouse): the
  test moves the window and the pointer by program.
- Cursor smoothing (`CursorStyle::smoothing`) and motion blur: later steps.

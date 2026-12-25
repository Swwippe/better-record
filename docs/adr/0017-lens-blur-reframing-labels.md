# ADR 0017: Lens, blurred areas, reframing, labels, countdown

Status: accepted

## Decisions

1. **A zoom has a style** (`ZoomStyle`): the camera goes closer, or a round
   lens over the video magnifies what is under the cursor. The cursor is drawn
   inside the lens; the rim refracts.

2. **Blurred areas** (`Edit::blurs`) are rectangles of the recording with a
   time range. They are applied to the recorded picture, before the camera and
   the lens, so nothing magnifies what they hide. The recording itself keeps
   the original picture: only the exported video is safe to share.

3. **Filling a frame of another shape** (`Fit::Cover`): the recording is
   cropped to the canvas, and the crop follows the cursor (`reframe.rs`). 9:16
   fills by default.

4. **Text on the video** is laid out with `cosmic-text` and the fonts of the
   system, and rasterised once per label (`label.rs`). Shortcuts use it.

5. **Own pictures** as backgrounds are copied into the project. JPEG and PNG
   up to 60 MB.

6. **The voice** goes through a high-pass filter, a light equaliser, an
   automatic level and quieter pauses (`voice.rs`), after noise reduction.

7. **The countdown is a window of its own**: transparent, over the source,
   never clickable, destroyed before the first frame is captured. If it cannot
   be opened, the recording still starts after the same time.

## Verified

- Pixel tests for the lens, the blur, the crop and the labels.
- A loud and a quiet voice end at the same level; rumble and pauses get
  quieter.

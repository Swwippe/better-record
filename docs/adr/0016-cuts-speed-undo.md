# ADR 0016: Cuts, speed, undo

Status: accepted

## Decisions

1. **Clips are ranges of the recording** (`Edit::clips`: start, end, speed from
   0.25 to 16), played in order. The media files are never changed. No clip
   means the whole recording.

2. **Two times.** The player, the timeline and the export are in the time of
   the edited video. Zooms, clips and events are stored in the time of the
   recording, so that cutting does not move them. `br_project::Timeline`
   converts, and `lib/clips.ts` does the same in the page.

3. **The camera and the cursor are computed on the recording**, then read
   through the timeline: a zoom inside a faster clip moves faster.

4. **An edit keeps the picture**: when clips change, the playhead stays on the
   same moment of the recording.

5. **Undo lives in the page**, for the zooms, clips, sound and appearance.
   Changes of the same setting in a row (dragging a slider) are one step. It is
   not kept after the project is closed.

## Verified

- An exported video with a cut and a faster clip has the expected frames, and
  sound of the same length.

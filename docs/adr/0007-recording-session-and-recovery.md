# ADR 0007: Recording session, bundle lock and crash recovery (`br-engine`)

Status: accepted

## Context

A recording ties together capture (ADR 0003), the H.264 encoder (ADR 0004),
the fMP4 muxer (ADR 0005) and input recording (ADR 0006) in one `.brec`
bundle. It must:

- end in a bundle the editor can open, whether it stops cleanly or the
  process is killed (`kill -9`, power loss);
- never be written by two processes at once;
- keep video and input on one timeline, even when the first frame is late.

## Decisions

1. **Status lifecycle.** `project.json` is written as `recording` before the
   first frame. It becomes:
   - `complete` after a clean stop;
   - `recovered` when a stop hit an error, or when a bundle found as
     `recording` was repaired.

   Each change is an atomic replace of `project.json`.

2. **Start gate and timeline.**
   - Bundle, lock, capture session (`prepare`) and encoder are created
     first. Their start-up time is not part of the recording.
   - Then a single origin is taken (`SystemClock`). It is the origin of
     `input.bin` and, through `MfH264Encoder::set_origin`, of the video.
   - Input hooks start and capture begins right after it.
   - Video samples keep their absolute time on that timeline: the first MP4
     `tfdt` is the first frame's time, nothing is shifted to zero.
   - `screen.start_offset` is the first frame's time, written when the MP4
     starts and set again from the file when the session ends. A late first
     frame shows as a larger offset, never as drift.
   - Frames timed before the origin are skipped and counted.
   - Measured: 12 to 15 ms on a static 144 Hz display. ffprobe's
     `start_time` equals `start_offset_ns`.

3. **Stop sequence.** Each step runs even if an earlier one failed:
   1. Input hooks are removed, the input writer drains its ring and syncs
      `input.bin`.
   2. Capture stops: no new frames, every buffer returned.
   3. The encoder drains, with a 10 s timeout (`CodecError::DrainTimeout`).
      The remaining packets are muxed.
   4. The last fragment is written and the MP4 is synced.
   5. Segment duration is set to the latest of: the stop request, the end of
      the last video sample, and the last input event. Clip and
      `start_offset` are set from the files on disk, and `project.json`
      becomes `complete`.
   6. The lock is released.

   On any error, step 5 still runs from what reached the disk. The status
   is then `recovered` and the first error is returned.

   Every wait is bounded, in one of two ways:
   - a timeout (the encoder drain);
   - a join on a thread whose remaining work is bounded: at most 32,768 ring
     events for input, and at most one GOP pending in the muxer.

4. **Keyframes by time.** The encoder GOP counts frames. On a still screen,
   capture drops to about 10 fps, so a GOP could last many seconds, and its
   whole fragment would be lost on a crash. A keyframe is therefore
   requested once `keyframe_interval` (1 s) passes without one (ADR 0004).
   A crash loses at most about one second of video and 250 ms of input.

5. **Bundle lock.**
   - **Lock file:** `.lock` in the bundle, held with the OS file lock
     (`File::try_lock`: `LockFileEx` / `flock`). The OS releases it when the
     process dies, so a killed owner can never block the bundle.
   - **Owner file:** `.lock-owner` holds `{pid, since}`. It is a separate
     file because a locked range cannot be read by others on Windows.
   - **Clean release:** both files are removed.
   - **Orphan:** finding `.lock` at acquisition means the last owner died.
     It is reported (`LockOutcome::Orphaned`), never treated as held.
   - **Live owner:** a second process gets `EngineError::Locked` with the
     owner's pid. Checked across processes and between two handles in one
     process.

6. **Recovery (`br_engine::recover`, `br recover`).** It locks the bundle,
   then acts on the status:
   - not `recording`: nothing is changed;
   - `recording`: each segment is repaired.

   Repairing a segment:
   - **MP4:** cut to its last complete fragment.
   - **`input.bin`:** a torn last record is cut, and the file is synced.
   - **Project fields:** duration, `start_offset` and size are read back
     from the files.
   - **No complete fragment:** the segment is removed from the project. Its
     files stay in the bundle.
   - **Clips:** one per segment, if there were none.

   The status then becomes `recovered`. Running it again changes nothing:
   the files and `project.json` stay byte for byte the same.

7. **A failed start leaves nothing.** If anything fails after the bundle is
   created but before recording runs, the bundle is removed. Two examples:
   the target is gone, or no encoder is available. The bundle was created
   by the same call, so it holds nothing else.

8. **Bounded queues to the end.**

   | Stage | Bound | When full |
   | --- | --- | --- |
   | Capture | 4 pool buffers, channel of 2 | `dropped_backpressure` |
   | Encoder input | 6 NV12 surfaces | `dropped_no_slot`, never waits |
   | Encoded packets | Drained after every frame, and at least every 50 ms | — |
   | Muxer | One GOP | — |
   | Input | Ring of 32,768, merge buffer of 8,192 | `ring_overflows` |

   `br record --out` prints all of these at the end, with `late_events` and
   `polled_moves`; `--json` gives the full `SessionSummary`.

## Verified

Windows 11, Intel Quick Sync, 144 Hz display:

- **Clean recordings:**
  - `br record --out "<dir>/my recording.brec" --duration 2` gives a
    `complete` bundle and no lock files.
  - The MP4 decodes fully with ffmpeg, and its `start_time` matches
    `start_offset_ns`.
  - Recording again into an existing bundle is refused.
- **Killed recording:**
  - A recording of a test window that repaints every 10 ms is killed with
    `TerminateProcess` after two fragments.
  - While it runs, `br recover` is refused with the recorder's pid.
  - After the kill, the status is still `recording` and the lock file is
    still there.
  - `br recover` reports the orphan and gives a readable MP4 with the
    reported sample count. A second run changes nothing.
- **Synthetic crash:**
  - The bundle has a torn fragment header and a 13-byte torn input record,
    and is recovered exactly.
  - Duration is the last input event, after the last video fragment.
  - A bundle killed before its first fragment loses its segment.
  - A held bundle is refused.
- **Failed start:** an unknown window leaves no bundle.
- **Keyframes by time:** frames 400 ms apart give a keyframe every 1.2 s,
  with Quick Sync and with the software encoder.

## Not verified

- Power loss. The sync points are the same as for a kill, but the OS write
  cache and the disk were not tested.
- Ctrl+C in `br record`. It sets the same stop flag as `--duration`, whose
  path is tested, but the console handler itself was not exercised: a
  console control event cannot be sent to a child process from the test
  without sharing its console.
- A source lost in the middle of a recording through the session. It is
  covered by the capture tests (ADR 0003), and the session then stops and
  finalizes like a normal stop.

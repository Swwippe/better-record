# ADR 0006: Input recording on Windows (`br-input`)

Status: accepted

## Context

The editor re-renders the cursor, zooms on clicks and shows shortcut badges.
This needs, for each segment:

- pointer positions, buttons and wheel steps;
- keyboard shortcuts, but never typed text;
- the cursor shape;
- the position of the captured area over time.

All of it on the capture clock, in `input.bin`, `cursors/` and
`geometry.json` (ADR 0003, `br-project`).

## Decisions

1. **One hook thread.** It installs `WH_MOUSE_LL` and `WH_KEYBOARD_LL`, and
   runs a thread timer (about 64 Hz) for the cursor poll.
   - Windows calls low-level hook callbacks on the installing thread, inside
     its `GetMessage`.
   - Every source is therefore timestamped (QPC, at callback entry) in the
     order of a single thread, so the stream is monotonic by construction.
   - `GetTickCount`-based hook times (10 to 16 ms resolution) are not used.

2. **Non-blocking callbacks.** A callback does three things:
   1. it reads QPC;
   2. for a key, it updates the modifier state and filters;
   3. it pushes a `Copy` event into a preallocated `rtrb` SPSC ring.

   - The state lives in a const-initialized `thread_local!` `RefCell`: no
     lazy allocation, and re-entry is skipped, not a panic.
   - A full ring drops the event and counts it (`ring_overflows`); none was
     observed.
   - Windows silently removes slow hooks (`LowLevelHooksTimeout`).

3. **Strict shortcut filter, inside the callback.** Key presses that are not
   shortcuts never leave the callback, so typed text is never in memory
   outside it. A key is kept only when one of these holds:
   - it is Escape or F1–F24 on its own;
   - it is held with Ctrl, left Alt or Windows.

   Always dropped:
   - Shift + key (typing);
   - AltGr (right Alt, also arriving as a synthetic left Ctrl);
   - Ctrl + Alt without Windows (AltGr to Windows: `@`, `€` on AZERTY);
   - Enter and Tab alone (their rhythm can reveal password or chat input);
   - auto-repeat.

   Since ADR 0012 the callback also sets a flag when any other key is pressed,
   so that the place of the text caret (not the text) can be sampled.

   Keys are stored as USB HID usages, following the active layout, so
   Ctrl+Z on AZERTY is Z.

4. **Bounded merge buffer before `input.bin`.**
   - It holds events for 30 ms, up to 8,192 of them, and releases them in
     time order.
   - An event older than what was already written is moved to that time and
     counted (`late_events`), never rejected.
   - It is a safety net for sources on other threads and other OS backends;
     with the single hook thread it is a pass-through.

5. **Cursor shapes.** The poll reports a change of handle or visibility, and
   the writer resolves it:
   - **Known handle:** reuse its id.
   - **Standard system cursor:** recognized from the `LoadCursor(NULL, IDC_*)`
     handles, which gives the `kind`.
   - **New image:** rendered on black and on white (to recover straight
     alpha for colour, alpha and monochrome cursors), hashed, and
     de-duplicated against already captured images. A PNG is written only
     for an image never seen before (atomic write). It records the hotspot
     and the scale of the display under the cursor.
   - **Hidden cursor:** `HIDDEN_CURSOR` (`u16::MAX`), not in the index.

6. **Coordinates and geometry.**
   - Positions are physical virtual-desktop pixels: LL hooks report them
     whatever the DPI awareness, and the hook thread is per-monitor v2 for
     `GetCursorInfo`.
   - The captured window or display is checked in the same 8 ms timer tick
     as the cursor poll, on the hook thread, with the same timestamp
     (visible frame bounds and DPI). A move, resize or DPI change goes
     through the ring and is appended to `geometry.json`.
   - Until ADR 0009, it was checked every 50 ms on the writer thread, and
     timed before that thread's writes. A dragged window then drifted
     against the pointer by several pixels.
   - A minimized window keeps its last geometry.

7. **Flushing.**
   - Every 250 ms: buffered events go to the OS, and changed JSON files are
     rewritten atomically.
   - At stop: the log is synced.
   - A crash loses at most 250 ms of input, and `br-project` drops a torn
     last record.

## UIPI limitation

The hooks of a normal process are not called for input going to an elevated
(Administrator) window. While such a window has focus:

- **Lost:** clicks, wheel and shortcuts.
- **Kept:** positions, through the cursor poll at about 64 Hz.

Positions the hook did not report are counted (`polled_moves`) and can
signal this state. Lifting the limit needs `uiAccess` (a signed binary in a
secure location), which is out of scope for Phase 1.

## Verified

Windows 11, real hooks, input injected with `SendInput`:

- clicks at the exact physical pointer position, wheel;
- exactly two shortcuts (Ctrl+F13, F14), and a typed `a` / `A` not
  recorded;
- the hand and I-beam cursors over two test windows: 12 alternations
  recorded, each shape captured once, and the PNG decodes with its hotspot
  inside;
- events readable from disk 400 ms into a recording;
- window move and resize appended to `geometry.json`;
- the start and stop path also runs without injection.

## Not verified

- An elevated window in focus (the UIPI behaviour above is documented, not
  tested).
- Mixed-DPI setups with a second monitor (coordinates follow from per-monitor
  v2, as in ADR 0002).
- Animated cursors (each frame is a different image: one capture per
  distinct frame).

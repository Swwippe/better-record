# 0025 - Recording a Wayland desktop

## Context

Under Wayland no program may look at the screen, list the windows, or follow
the pointer and the keys. `xdg-desktop-portal` is the one way: the desktop asks
the user what to share, then sends it through PipeWire. X11 (ADR 0021) goes on
working as before where the session is X11.

## Decision

- `br_capture::portal` asks (`pick`) and receives (`PortalCapture`). The dialog
  comes before the countdown. The recording page shows one card for displays
  and one for windows, since neither can be listed.
- The pictures are taken in memory (`MemFd`), not as DMA-BUF: the encoder runs
  on the processor and would have to read them back anyway.
- A desktop sends a picture when something changed. The last one is kept until
  its turn, so a 144 Hz desktop recorded at 60 loses none of what it shows last.
- The pointer comes beside the picture (`SPA_META_Cursor`), with its own path to
  the input recording (`PointerFeed`): the same clock and the same pixels as the
  pictures. A desktop that can only draw it in gives a video with its own
  pointer, and none of ours.
- The desktop sends a picture of the pointer, not its name. It is compared with
  the installed cursor themes, so that ours can take its place.
- Buttons and wheels are read from `/dev/input` when the user may read it (the
  `input` group), from devices that have a left button. Keyboards are never
  opened: without this right, or for the keys, nothing is recorded.
- The shortcut that starts and stops a recording goes through the portal's
  `GlobalShortcuts`: the desktop shows it, lets the user change the keys, and
  tells us when they are pressed. No keyboard is read. A desktop without this
  portal has no shortcut from other apps, and the log says so.

## Consequences

- Without access to the mouse there are no clicks, so no automatic zooms on
  them. They can still be placed by hand.
- The controls are not shown over a recorded display: the window of the app,
  opened again, has them.
- PipeWire's library becomes a dependency of the Linux packages. Every desktop
  that has Wayland has it.

## Verified

On GNOME's compositor (Mutter 46) without a screen, with a stand-in for its
dialog: 1280 x 720, up to 60 pictures per second, none dropped, first picture 1 ms after
the start; pointer followed; the app from the choice of the source to the
editor. The shortcut, with a stand-in for the desktop's portal. Not verified: a physical computer, KDE, Hyprland and Sway, the reading of
a real mouse, a window (Mutter's window streams come with a crop).

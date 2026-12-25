# 0023 - The app's window on Linux and macOS

## Context

The preview is a native window drawn by `br-render` next to the page, never
under or over it (ADR of the viewport). On Windows it is a child window with a
DirectComposition swapchain.

## Decision

- `viewport/host/` holds one small host per system with the same functions:
  a child `HWND` (Windows), a child X11 window (Linux), a layer-backed
  `NSView` (macOS). Everything above it is shared.
- On Linux the app runs on X11, through XWayland on a Wayland desktop: Wayland
  has no way to place a foreign surface inside a GTK window that GTK would
  leave alone.
- What the system does (trash, reveal in the file manager, folders) goes
  through its own means, not through a shell.

## Consequences

- Recording other windows of a Wayland desktop does not go through X11 and
  needs the desktop portal: it is a separate capture backend.

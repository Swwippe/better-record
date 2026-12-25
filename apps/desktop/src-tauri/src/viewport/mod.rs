//! The native preview: a child window of the Tauri window, drawn by
//! `br-render` (through a DirectComposition swapchain on Windows: ADR 0002,
//! ADR 0010; for the other systems, ADR 0023).
//!
//! Layout contract: the web UI describes the preview as distances (CSS px)
//! from the edges of the window's client area. They do not change when the
//! window is resized or moved between monitors, so the native side follows
//! those by itself, without IPC (synchronously on Windows, in `WM_SIZE` and
//! `WM_DPICHANGED`). The UI
//! only sends a new layout when its own layout changes.
//!
//! The web UI never draws over the preview: the child window is above the
//! WebView, and is hidden when there is nothing to show.

mod host;
mod renderer;

pub use host::Viewport;
pub use renderer::Shared;

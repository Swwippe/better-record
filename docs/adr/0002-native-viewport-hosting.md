# ADR 0002: Native viewport hosting inside Tauri (Windows)

Status: accepted

## Context

The editor preview must render through wgpu at display refresh rate, while the
rest of the UI is React in a WebView2. Video pixels must never go through the
WebView. Option B (a dedicated child HWND placed in a slot of the React layout)
was chosen in principle and validated with `spikes/viewport-hwnd`.

## Decision

1. **Child HWND, sibling of the WebView2 container**, created on the UI thread.
   It is kept at `HWND_TOP`. wry creates its container without
   `WS_CLIPSIBLINGS` and never re-orders it after creation.
2. **Layout as insets, not as a rect.** React sends the CSS-px distances from the
   client-area edges, and only when its own layout changes. A subclass of the
   Tauri window (`SetWindowSubclass`) places the child synchronously in
   `WM_SIZE` / `WM_DPICHANGED`, using `GetDpiForWindow`. A window resize needs
   no IPC.
3. **Lock-step resize**: after moving the child, the UI thread waits (at most
   50 ms) until a frame at the new size has been presented. While it waits it
   only services cross-thread *sent* messages
   (`PeekMessage(PM_QS_SENDMESSAGE)`), so the driver cannot deadlock it.
4. **DirectComposition presentation** (`Dx12SwapchainKind::DxgiFromVisual`)
   with an **over-allocated swapchain**: buffer dimensions are rounded up to
   256 px and only grow during a live resize. They are trimmed after the size
   has been stable for 1 s. The composition swapchain is shown 1:1 and clipped
   by the child window, so the extra area is never visible and is never
   stretched. Rendering uses a viewport and scissor limited to the visible
   region.
5. **One render thread** owns every wgpu object. Device loss rebuilds the whole
   GPU context (at most 3 consecutive init failures). The renderer is shut down
   in the parent's `WM_DESTROY`, before the child HWND is destroyed.

## Measurements

Machine: Windows 11 26300, RTX 4070 Laptop (Optimus) + Iris Xe, one 1920x1080
144 Hz panel at 100 %. Release build.

Resize stress test: 120 programmatic `SetWindowPos` calls with varying sizes.
"Resize step" is how long each call blocked the caller, lock-step wait
included.

| Configuration | Resize step p50 / p95 | `configure` calls | Sync timeouts |
|---|---|---|---|
| dGPU, HWND swapchain (wgpu default) | 58.4 / 63.9 ms | 89 (44 ms avg, max 145 ms) | 47 |
| **dGPU, DComp + over-allocation** | **13.9 / 15.0 ms** | **1** | **0** |
| iGPU, HWND swapchain | 14.1 / 23.6 ms | 121 (7.3 ms avg) | 0 |
| iGPU, DComp + over-allocation | 27.6 / 35.3 ms | 1 | 0 |

- Steady state (dGPU, DComp): 144.0 FPS, p99 7.6 ms. With the HWND swapchain
  the p99 was 13 ms.
- On a hybrid laptop, `ResizeBuffers` on the discrete GPU costs 25 to 165 ms
  because of cross-adapter presentation. This is why the default wgpu surface
  drops to about 11 FPS during a resize.
- Minimized: no frames are rendered and the GPU is idle. Restore, maximize and
  close all behave correctly, and the app exits in under 5 s.
- Memory (private bytes, app process only): 116 MB on the iGPU, 379 MB on the
  dGPU. The ~260 MB difference is NVIDIA's D3D12 driver. App + WebView2 total:
  536 MB. CPU at idle preview: 0.25 % of the machine.

## Consequences

- **Exactly one D3D12 device per process.** Preview, decode and export must
  share it. A second device on NVIDIA costs about 260 MB.
- The preview adapter choice is a real trade-off on Optimus laptops (cheap
  present on the iGPU, compute on the dGPU). `br-gpu` will pick the adapter
  that drives the window's monitor by default, and this will be re-evaluated
  when decoding and compositing load are measured (Phase 1, steps 9 to 10).
- The deferred trim causes one isolated hitch of about 60 ms on Optimus.
  Done in ADR 0010: the app trims only on a monitor change or when
  the over-allocation exceeds 2x the visible area.
- The editor layout must keep the preview slot anchored by fixed-size panels so
  that insets stay constant across window resizes. A panel animation drives the
  insets through IPC at most once per animation frame, so it lags by about one
  frame.

## Manual validation (2026-12-21)

- Live scale change from 100 % to 150 %: the border stays aligned and the
  checkerboard stays crisp.
- Animated sidebar toggle: the viewport follows the panel.

## Not yet verified

- Real device loss (for example `dxcap -forcetdr`). Step 9 covers a removed
  D3D12 device (`ID3D12Device5::RemoveDevice`) and the rebuild of the video
  pipeline on a new device (ADR 0008). A real TDR is still untested.

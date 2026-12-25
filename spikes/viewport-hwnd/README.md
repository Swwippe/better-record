# Spike: native wgpu viewport inside Tauri (Windows)

Throwaway code that validates ADR 0002. It is not part of the workspace.

```sh
pnpm install
pnpm tauri dev                       # dev, with hot reload
# measurements (release, embedded frontend):
pnpm build && cargo build --release --features tauri/custom-protocol --manifest-path src-tauri/Cargo.toml
```

Environment switches:

| Variable | Values | Effect |
|---|---|---|
| `BR_SPIKE_PRESENT` | `visual` (default), `hwnd` | DirectComposition swapchain with over-allocation, or a plain HWND swapchain |
| `BR_SPIKE_POWER` | `high` (default), `low` | Discrete or integrated adapter |
| `RUST_LOG` | e.g. `info,viewport::stats=debug,viewport::timing=debug` | Per-500 ms frame stats, and timings of slow `configure`, acquire and present calls |

The UI shows frame pacing, stale frames (presented at a superseded size) and
lock-step timeouts. The manual checklist is in the bottom panel.

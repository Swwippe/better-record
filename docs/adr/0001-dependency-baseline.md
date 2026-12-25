# ADR 0001: Dependency baseline (verified 2026-12-21)

Status: accepted

## Context

The research report cited crates and versions that could not be taken on trust.
Each one was checked against crates.io (latest stable version, license, MSRV,
and the versions of the key transitive dependencies).

## Decision

| Area | Crate | Version | License | Notes |
|---|---|---|---|---|
| GPU | `wgpu` | 31.0.1 | MIT/Apache-2.0 | `wgpu-hal` 31 uses `windows` 0.62 |
| Win32 / COM | `windows`, `windows-core` | **0.62.2** | MIT/Apache-2.0 | Pinned to 0.62, not the newer 0.101: `wgpu-hal`, `tauri`, `windows-capture` and `wgpu-external-frame` all use 0.62, and COM types must be the same crate version to cross API boundaries |
| UI shell | `tauri` / `tauri-build` | 2.13.1 / 2.8.1 | MIT/Apache-2.0 | |
| IPC typing | `tauri-specta` / `specta` | **2.0.0-rc.30 / 2.0.0-rc.29** | MIT | The stable 1.x line targets Tauri v1. The 2.x line is still a pre-release; pin exact versions |
| Dialogs | `tauri-plugin-dialog` | 2.9.0 | MIT/Apache-2.0 | Added in ADR 0010; 3.x is an alpha |
| Capture (Windows) | `windows-capture` | 2.0.1 | MIT | |
| Capture (macOS) | `screencapturekit` | 12.0.2 | MIT/Apache-2.0 | |
| Capture (Wayland) | `lamco-wayland` / `lamco-pipewire` | 0.15.0 / 0.13.0 | MIT/Apache-2.0 | Few downloads so far, MSRV 1.95. Re-evaluate in Phase 2 |
| Encoding (macOS) | `videotoolbox` | 0.23.0 | MIT/Apache-2.0 | |
| Encoding (Linux) | `gpu-video` (formerly `vk-video`) | 0.5.0 | MIT | **Depends on wgpu 30**, one major version behind our wgpu 31. Blocking for Phase 2 unless it is upgraded |
| Interop | `wgpu-external-frame` | 0.5.0 | MIT/Apache-2.0 | Uses wgpu 31 and windows 0.62. Candidate for the import path |
| Audio | `nnnoiseless` | 0.5.2 | BSD-3-Clause | Noise reduction. WASAPI is called through `windows` (ADR 0015) |
| Queues | `rtrb` | 0.4.1 | MIT/Apache-2.0 | |
| Text | `cosmic-text` | 0.19.0 | MIT/Apache-2.0 | Text drawn on the video (ADR 0017) |
| Images | `zune-jpeg` | 0.5.17 | MIT/Apache-2.0/Zlib | Decodes the embedded wallpapers (ADR 0011) |
| MP4 | `shiguredo_mp4` | 2026.5.0 | Apache-2.0 | Maintained by a company, MSRV 1.93 |
| MP4 | `muxide` | 0.5.0 | MIT/Apache-2.0 | Not adopted, see below |

Toolchain: Rust 1.96.1 stable, Node 25, pnpm 10.33, tauri-cli 2.10.1.

Frontend (ADR 0010, exact versions in `apps/desktop/package.json`): React
19.3, Vite 8.4, Tailwind CSS 4.3, Vitest 5.1, ESLint 10 with `typescript-eslint` 8.77,
and **TypeScript 6.0**, not 7: `typescript-eslint` supports TypeScript below
6.1 only, and its type-aware rules are part of the frontend checks. The page
also uses `motion` (MIT) and the DM Sans font (`@fontsource-variable/dm-sans`,
OFL-1.1).

## Consequences

- `muxide` is not used. It has a single maintainer and 8 dependents, its
  timestamps are `f64` seconds, and nothing shows that its fragmented output is
  flushed fragment by fragment (needed for crash recovery). `br-mux` will be a
  thin fMP4 writer of our own, using `shiguredo_mp4` for box encoding if its
  API fits. This is decided in step 6.
- `gpu-video`'s wgpu version must be watched before Phase 2 (Linux).
- Every version above is pinned in `[workspace.dependencies]`.

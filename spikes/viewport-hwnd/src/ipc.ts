import { invoke } from "@tauri-apps/api/core";
import { listen, type UnlistenFn } from "@tauri-apps/api/event";

/** Mirrors `viewport::Insets` (CSS px from each client-area edge). */
export type Insets = { left: number; top: number; right: number; bottom: number };

/** Mirrors `viewport::stats::StatsReport`. */
export type ViewportStats = {
  fps: number;
  p50Ms: number;
  p95Ms: number;
  p99Ms: number;
  maxMs: number;
  hitches: number;
  staleFrames: number;
  syncTimeouts: number;
  configures: number;
  deviceRecoveries: number;
  width: number;
  height: number;
  scale: number;
  adapter: string;
  presentMode: string;
};

/** Mirrors the `Serialize` impl of `viewport::ViewportError`. */
export type ViewportError = { code: string; message: string };

export const setViewportInsets = (insets: Insets): Promise<void> =>
  invoke("viewport_set_insets", { insets });

export const setSyncResize = (enabled: boolean): Promise<void> =>
  invoke("viewport_set_sync_resize", { enabled });

export const onViewportStats = (cb: (s: ViewportStats) => void): Promise<UnlistenFn> =>
  listen<ViewportStats>("viewport://stats", (e) => cb(e.payload));

export const onViewportError = (cb: (message: string) => void): Promise<UnlistenFn> =>
  listen<string>("viewport://error", (e) => cb(e.payload));

export function describeError(err: unknown): string {
  if (typeof err === "object" && err !== null && "message" in err) {
    return String((err as ViewportError).message);
  }
  return String(err);
}

import type { ZoomBlock } from "../ipc";
import { addSpan, moveSpan, resizeSpan } from "./spans";

/** The shortest zoom that can be made by hand. */
export const MIN_ZOOM_MS = 500;
const NEW_ZOOM_MS = 3000;
/** The camera has arrived this long after a zoom starts (`ENTRY` in br-render). */
export const ARRIVAL_MS = 800;

/** The scales the app accepts, percent. */
export const SCALE = { min: 110, max: 500, initial: 180 } as const;

/** The size of the magnifying glass, percent of the shorter side of the video. */
export const GLASS = { min: 30, max: 120, initial: 94 } as const;

/** Changes one zoom, which then belongs to the user. */
export function changeZoom(zooms: readonly ZoomBlock[], id: string, change: Partial<Omit<ZoomBlock, "id" | "auto">>): ZoomBlock[] {
  return zooms.map((z) => (z.id === id ? { ...z, ...change, auto: false } : z));
}

const own = (z: ZoomBlock): ZoomBlock => ({ ...z, auto: false });

/** Moves a zoom as close to `startMs` as its neighbours allow. */
export const moveZoom = (zooms: readonly ZoomBlock[], id: string, startMs: number, durationMs: number): ZoomBlock[] =>
  moveSpan(zooms, id, startMs, durationMs, own);

/** Moves one end of a zoom, up to its neighbour or its shortest length. */
export const resizeZoom = (
  zooms: readonly ZoomBlock[],
  id: string,
  edge: "start" | "end",
  timeMs: number,
  durationMs: number,
): ZoomBlock[] => resizeSpan(zooms, id, edge, timeMs, durationMs, MIN_ZOOM_MS, own);

/** Adds a zoom that starts at `timeMs`, or earlier if the next one is close; `null` without room there. */
export const addZoom = (zooms: readonly ZoomBlock[], id: string, timeMs: number, durationMs: number): ZoomBlock[] | null =>
  addSpan(zooms, timeMs, durationMs, MIN_ZOOM_MS, NEW_ZOOM_MS, (startMs, endMs) => ({
    id,
    startMs,
    endMs,
    scale: SCALE.initial,
    focus: { kind: "cursor" },
    style: "camera",
    size: GLASS.initial,
    auto: false,
  }));

/** `180` as `1.8x`. */
export const formatScale = (scale: number) => `${(scale / 100).toFixed(1)}x`;

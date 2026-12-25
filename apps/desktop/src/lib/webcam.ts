import type { WebcamBlock } from "../ipc";
import { addSpan, moveSpan, resizeSpan } from "./spans";
import { t } from "../i18n";

const SHORTEST_MS = 700;
const NEW_MS = 3000;

export type WebcamPlace = WebcamBlock["layout"];

export const places = {
  full: { label: t("Full screen"), icon: "person" },
  split: { label: t("Side by side"), icon: "split" },
  hidden: { label: t("Hidden"), icon: "hidden" },
} as const satisfies Record<WebcamPlace, { label: string; icon: string }>;

export const moveLayout = (layouts: readonly WebcamBlock[], id: string, startMs: number, durationMs: number) =>
  moveSpan(layouts, id, startMs, durationMs);

export const resizeLayout = (
  layouts: readonly WebcamBlock[],
  id: string,
  edge: "start" | "end",
  timeMs: number,
  durationMs: number,
) => resizeSpan(layouts, id, edge, timeMs, durationMs, SHORTEST_MS);

/** Adds a layout from `timeMs`; `null` without room there. */
export const addLayout = (
  layouts: readonly WebcamBlock[],
  id: string,
  layout: WebcamPlace,
  timeMs: number,
  durationMs: number,
) => addSpan(layouts, timeMs, durationMs, SHORTEST_MS, NEW_MS, (startMs, endMs) => ({ id, startMs, endMs, layout }));

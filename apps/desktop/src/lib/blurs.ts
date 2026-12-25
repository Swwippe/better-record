import type { BlurBlock } from "../ipc";

/** The shortest time an area can be blurred for. */
export const MIN_BLUR_MS = 200;
const NEW_BLUR_MS = 4000;
/** The smallest side of an area, in thousandths of the picture. */
export const MIN_SIDE = 20;

const clamp = (v: number, low: number, high: number) => Math.round(Math.min(Math.max(v, low), high));

const change = (blurs: readonly BlurBlock[], id: string, by: (b: BlurBlock) => Partial<BlurBlock>): BlurBlock[] =>
  blurs.map((b) => (b.id === id ? { ...b, ...by(b) } : b));

export const changeBlur = (blurs: readonly BlurBlock[], id: string, to: Partial<Omit<BlurBlock, "id">>): BlurBlock[] =>
  change(blurs, id, () => to);

/** Moves a blur in time, inside the recording. */
export const moveBlur = (blurs: readonly BlurBlock[], id: string, startMs: number, durationMs: number): BlurBlock[] =>
  change(blurs, id, (b) => {
    const length = b.endMs - b.startMs;
    const start = clamp(startMs, 0, durationMs - length);
    return { startMs: start, endMs: start + length };
  });

export const resizeBlur = (
  blurs: readonly BlurBlock[],
  id: string,
  edge: "start" | "end",
  timeMs: number,
  durationMs: number,
): BlurBlock[] =>
  change(blurs, id, (b) => {
    const shortest = Math.min(MIN_BLUR_MS, b.endMs - b.startMs);
    return edge === "start"
      ? { startMs: clamp(timeMs, 0, b.endMs - shortest) }
      : { endMs: clamp(timeMs, b.startMs + shortest, durationMs) };
  });

/** A new blur in the middle of the picture, from `timeMs`. */
export function newBlur(id: string, timeMs: number, durationMs: number): BlurBlock {
  const length = Math.min(NEW_BLUR_MS, durationMs);
  const startMs = clamp(timeMs, 0, durationMs - length);
  return { id, startMs, endMs: startMs + length, x: 350, y: 400, width: 300, height: 200, strength: 60 };
}

/** The rectangle between two corners, at least `MIN_SIDE` wide and tall, inside the picture. */
export function areaBetween(x0: number, y0: number, x1: number, y1: number): Pick<BlurBlock, "x" | "y" | "width" | "height"> {
  const side = (a: number, b: number): [number, number] => {
    const [low, high] = [clamp(Math.min(a, b), 0, 1000), clamp(Math.max(a, b), 0, 1000)];
    const start = Math.min(low, 1000 - MIN_SIDE);
    return [start, Math.max(high - start, MIN_SIDE)];
  };
  const [x, width] = side(x0, x1);
  const [y, height] = side(y0, y1);
  return { x, y, width, height };
}

/** A row for each block, so that those at the same time are not on top of each other. */
export function lanes(blocks: readonly { startMs: number; endMs: number }[], most: number): number[] {
  const ends: number[] = [];
  const order = blocks.map((_, i) => i).sort((a, b) => (blocks[a]?.startMs ?? 0) - (blocks[b]?.startMs ?? 0));
  const rows = blocks.map(() => 0);
  for (const i of order) {
    const block = blocks[i];
    if (!block) continue;
    const free = ends.findIndex((end) => end <= block.startMs);
    const row = free !== -1 ? free : Math.min(ends.length, most - 1);
    ends[row] = Math.max(ends[row] ?? 0, block.endMs);
    rows[i] = row;
  }
  return rows;
}

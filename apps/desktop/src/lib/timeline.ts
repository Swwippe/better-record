/**
 * Which frame each tile of a clip `width` px wide shows, for tiles
 * `tileWidth` px wide and `frames` evenly spaced frames: the one nearest to
 * the middle of the tile. `from` and `to` are the part of the recording the
 * clip shows (0 to 1).
 */
export function stripTiles(width: number, tileWidth: number, frames: number, from = 0, to = 1): number[] {
  if (width <= 0 || tileWidth <= 0 || frames <= 0) return [];
  return Array.from({ length: Math.ceil(width / tileWidth) }, (_, i) => {
    const middle = Math.min(((i + 0.5) * tileWidth) / width, 1);
    return Math.min(Math.floor((from + middle * (to - from)) * frames), frames - 1);
  });
}

type Timed = { timeMs: number };

// Seeking lands on whole milliseconds: an event this close is the current one.
const HERE_MS = 1;

/** The time of the last event before `timeMs`, or `null`. */
export function previousEvent(events: readonly Timed[], timeMs: number): number | null {
  return events.reduce<number | null>((found, e) => (e.timeMs < timeMs - HERE_MS ? e.timeMs : found), null);
}

/** The time of the first event after `timeMs`, or `null`. */
export function nextEvent(events: readonly Timed[], timeMs: number): number | null {
  return events.find((e) => e.timeMs > timeMs + HERE_MS)?.timeMs ?? null;
}

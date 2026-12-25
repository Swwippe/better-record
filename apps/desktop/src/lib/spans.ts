/** Something on the timeline that lasts from one time to another. */
export type Span = { id: string; startMs: number; endMs: number };

const clamp = (v: number, low: number, high: number) => Math.round(Math.min(Math.max(v, low), high));

/** The free time around the span at `index`: they never overlap and are in order. */
function room(spans: readonly Span[], index: number, durationMs: number): [number, number] {
  return [spans[index - 1]?.endMs ?? 0, spans[index + 1]?.startMs ?? durationMs];
}

const same = <T>(span: T) => span;

/** Moves a span as close to `startMs` as its neighbours allow. */
export function moveSpan<T extends Span>(
  spans: readonly T[],
  id: string,
  startMs: number,
  durationMs: number,
  changed: (span: T) => T = same,
): T[] {
  const i = spans.findIndex((s) => s.id === id);
  const span = spans[i];
  if (!span) return [...spans];
  const [low, high] = room(spans, i, durationMs);
  const length = span.endMs - span.startMs;
  const start = clamp(startMs, low, high - length);
  return spans.map((s) => (s.id === id ? changed({ ...s, startMs: start, endMs: start + length }) : s));
}

/** Moves one end of a span, up to its neighbour or its shortest length. */
export function resizeSpan<T extends Span>(
  spans: readonly T[],
  id: string,
  edge: "start" | "end",
  timeMs: number,
  durationMs: number,
  shortestMs: number,
  changed: (span: T) => T = same,
): T[] {
  const i = spans.findIndex((s) => s.id === id);
  const span = spans[i];
  if (!span) return [...spans];
  const [low, high] = room(spans, i, durationMs);
  // One that is already shorter may stay so.
  const shortest = Math.min(shortestMs, span.endMs - span.startMs);
  const times =
    edge === "start"
      ? { startMs: clamp(timeMs, low, span.endMs - shortest) }
      : { endMs: clamp(timeMs, span.startMs + shortest, high) };
  return spans.map((s) => (s.id === id ? changed({ ...s, ...times }) : s));
}

/** Adds a span that starts at `timeMs`, or earlier if the next one is close; `null` without room there. */
export function addSpan<T extends Span>(
  spans: readonly T[],
  timeMs: number,
  durationMs: number,
  shortestMs: number,
  lengthMs: number,
  make: (startMs: number, endMs: number) => T,
): T[] | null {
  const next = spans.findIndex((s) => s.endMs > timeMs);
  const at = next === -1 ? spans.length : next;
  const low = spans[at - 1]?.endMs ?? 0;
  const high = spans[at]?.startMs ?? durationMs;
  if (high < timeMs || high - low < shortestMs) return null;
  const length = Math.min(lengthMs, high - low);
  const start = clamp(timeMs, low, high - length);
  return [...spans.slice(0, at), make(start, start + length), ...spans.slice(at)];
}

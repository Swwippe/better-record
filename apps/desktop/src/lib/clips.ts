import type { ClipBlock } from "../ipc";

/** The shortest clip that can be made by hand, in the recording's time. */
export const MIN_CLIP_MS = 100;

/** Percent. */
export const SPEEDS = [50, 100, 150, 200, 400, 800] as const;

/** `150` as `1.5x`. */
export const formatSpeed = (speed: number) => `${(speed / 100).toString()}x`;

export type PlacedClip = { clip: ClipBlock; start: number; length: number };

/** Where each clip plays in the edited video, in milliseconds. */
export function placeClips(clips: readonly ClipBlock[]): PlacedClip[] {
  let at = 0;
  return clips.map((clip) => {
    const length = ((clip.endMs - clip.startMs) * 100) / clip.speed;
    const placed = { clip, start: at, length };
    at += length;
    return placed;
  });
}

/** Length of the edited video. */
export function editedDuration(clips: readonly ClipBlock[]): number {
  const last = placeClips(clips).at(-1);
  return last ? last.start + last.length : 0;
}

/** The clip playing at `timeMs` of the edited video (the last one at its end). */
export function clipAt(clips: readonly ClipBlock[], timeMs: number): PlacedClip | undefined {
  const placed = placeClips(clips);
  return placed.find((p) => timeMs < p.start + p.length) ?? placed.at(-1);
}

/** The moment of the recording shown at `timeMs` of the edited video. */
export function toSource(clips: readonly ClipBlock[], timeMs: number): number {
  const p = clipAt(clips, timeMs);
  if (!p) return timeMs;
  const inside = Math.min(Math.max(timeMs - p.start, 0), p.length);
  return p.clip.startMs + (inside * p.clip.speed) / 100;
}

/** When a moment of the recording is shown, or `null` if it was cut out. */
export function shownAt(clips: readonly ClipBlock[], sourceMs: number): number | null {
  const p = placeClips(clips).find((c) => sourceMs >= c.clip.startMs && sourceMs < c.clip.endMs);
  return p ? p.start + ((sourceMs - p.clip.startMs) * 100) / p.clip.speed : null;
}

/** Like `shownAt`; what was cut out gives the start of what follows. */
export function toOutput(clips: readonly ClipBlock[], sourceMs: number): number {
  return (
    shownAt(clips, sourceMs) ??
    placeClips(clips).find((c) => c.clip.startMs > sourceMs)?.start ??
    editedDuration(clips)
  );
}

/** Cuts the clip playing at `timeMs` in two; `null` too close to its ends. */
export function splitClip(clips: readonly ClipBlock[], timeMs: number, id: string): ClipBlock[] | null {
  const at = Math.round(toSource(clips, timeMs));
  const i = clips.findIndex((c) => at - c.startMs >= MIN_CLIP_MS && c.endMs - at >= MIN_CLIP_MS);
  const clip = clips[i];
  if (!clip) return null;
  return [...clips.slice(0, i), { ...clip, endMs: at }, { ...clip, id, startMs: at }, ...clips.slice(i + 1)];
}

/** Moves one end of a clip, up to its neighbour: back out, it restores what was cut. */
export function trimClip(
  clips: readonly ClipBlock[],
  id: string,
  edge: "start" | "end",
  sourceMs: number,
  recordingMs: number,
): ClipBlock[] {
  return clips.map((c, i) => {
    if (c.id !== id) return c;
    const shortest = Math.min(MIN_CLIP_MS, c.endMs - c.startMs);
    const low = edge === "start" ? (clips[i - 1]?.endMs ?? 0) : c.startMs + shortest;
    const high = edge === "start" ? c.endMs - shortest : (clips[i + 1]?.startMs ?? recordingMs);
    const at = Math.round(Math.min(Math.max(sourceMs, low), high));
    return edge === "start" ? { ...c, startMs: at } : { ...c, endMs: at };
  });
}

/** Takes a clip out of the video; the last one stays. */
export function removeClip(clips: readonly ClipBlock[], id: string): ClipBlock[] | null {
  const rest = clips.filter((c) => c.id !== id);
  return rest.length > 0 && rest.length < clips.length ? rest : null;
}

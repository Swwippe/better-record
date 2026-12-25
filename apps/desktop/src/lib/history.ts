/** Changes of the same kind closer than this are undone together (a drag). */
const GROUP_MS = 700;
const LIMIT = 200;

/** The states before and after the current one. */
export type History<T> = {
  past: readonly T[];
  future: readonly T[];
  last: { kind: string; at: number } | null;
};

export const emptyHistory = { past: [], future: [], last: null } as const satisfies History<never>;

/** Remembers `before`, which a change of this kind is about to replace. */
export function record<T>(history: History<T>, before: T, kind: string, now: number): History<T> {
  const { last, past } = history;
  const same = last?.kind === kind && now - last.at < GROUP_MS;
  return { past: same ? past : [...past.slice(1 - LIMIT), before], future: [], last: { kind, at: now } };
}

/** Goes one step back; `null` at the beginning. */
export function undo<T>({ past, future }: History<T>, current: T): { history: History<T>; state: T } | null {
  const state = past.at(-1);
  if (state === undefined) return null;
  return { state, history: { past: past.slice(0, -1), future: [current, ...future], last: null } };
}

/** Goes one step forward again; `null` when nothing was undone. */
export function redo<T>({ past, future }: History<T>, current: T): { history: History<T>; state: T } | null {
  const [state, ...rest] = future;
  if (state === undefined) return null;
  return { state, history: { past: [...past, current], future: rest, last: null } };
}

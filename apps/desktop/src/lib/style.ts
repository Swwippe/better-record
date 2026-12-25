import type { Appearance } from "../ipc";

/** What the user keeps for their next recordings, on this computer. */
const STYLE = "style";
/** Recordings that ended and were not opened yet: they still have to take it. */
const WAITING = "styleWaiting";
const MAX_WAITING = 100;

type Store = Pick<Storage, "getItem" | "setItem" | "removeItem">;

/** What belongs to one recording: the shortcuts used, and whether it was drawn on. */
const OWN: readonly string[] = ["hiddenShortcuts", "showDrawings"] satisfies (keyof Appearance)[];

/** A picture of the user's belongs to its recording too. */
function styleOf(appearance: Appearance): Partial<Appearance> {
  const style: Partial<Appearance> = { ...appearance };
  delete style.hiddenShortcuts;
  delete style.showDrawings;
  if (appearance.background.kind === "image") delete style.background;
  return style;
}

function parsed(text: string | null): unknown {
  try {
    return JSON.parse(text ?? "null");
  } catch {
    return null;
  }
}

export function savedStyle(store: Store = localStorage): Partial<Appearance> | null {
  const value = parsed(store.getItem(STYLE));
  return typeof value === "object" && value !== null && !Array.isArray(value) ? value : null;
}

export function saveStyle(appearance: Appearance | null, store: Store = localStorage): void {
  if (appearance) store.setItem(STYLE, JSON.stringify(styleOf(appearance)));
  else store.removeItem(STYLE);
}

/**
 * `appearance` in the saved style. Settings that this version does not know,
 * or that another version kept in another form, are left as they are.
 */
export function withStyle(appearance: Appearance, style: Partial<Appearance>): Appearance {
  const kept = new Map<string, unknown>(Object.entries(style));
  const changed = Object.entries(appearance)
    .filter(([key, now]) => !OWN.includes(key) && typeof kept.get(key) === typeof now && kept.get(key) !== null)
    .map(([key]) => [key, kept.get(key)] as const);
  return { ...appearance, ...(Object.fromEntries(changed) as Partial<Appearance>) };
}

/** Whether both look the same, but for what a style does not hold. */
export const sameStyle = (appearance: Appearance, style: Partial<Appearance>): boolean =>
  JSON.stringify(withStyle(appearance, style)) === JSON.stringify(appearance);

function waiting(store: Store): string[] {
  const value = parsed(store.getItem(WAITING));
  return Array.isArray(value) ? value.filter((v) => typeof v === "string") : [];
}

/** A recording ended: it takes the saved style when it is first opened. */
export function awaitStyle(path: string, store: Store = localStorage): void {
  if (savedStyle(store)) store.setItem(WAITING, JSON.stringify([...waiting(store), path].slice(-MAX_WAITING)));
}

/** The style that `path` still has to take, once. */
export function takeStyle(path: string, store: Store = localStorage): Partial<Appearance> | null {
  const paths = waiting(store);
  if (!paths.includes(path)) return null;
  store.setItem(WAITING, JSON.stringify(paths.filter((p) => p !== path)));
  return savedStyle(store);
}

import { isMac } from "./system";

type Pressed = Pick<KeyboardEvent, "key" | "code" | "ctrlKey" | "shiftKey" | "altKey" | "metaKey">;

/** Keys that a shortcut may end with, besides letters, digits and F1 to F24. */
const others = ["Space", "Insert", "Delete", "Home", "End", "PageUp", "PageDown", "Pause", "PrintScreen", "ScrollLock"];

/** The key as the app names it, or `null` for one that cannot end a shortcut. */
function keyOf({ key, code }: Pressed): string | null {
  // Letters are where the keyboard's layout puts them, except on macOS.
  if (!isMac && /^[a-z]$/i.test(key)) return `Key${key.toUpperCase()}`;
  return /^(Key[A-Z]|Digit\d|F\d{1,2})$/.test(code) || others.includes(code) ? code : null;
}

/**
 * The shortcut that was pressed, as `Ctrl+Shift+KeyR`. `null` while only
 * modifiers are held, and for a key that would be taken from what is typed.
 */
export function shortcutOf(e: Pressed): string | null {
  const key = keyOf(e);
  if (key === null) return null;
  if (!(e.ctrlKey || e.altKey || e.metaKey) && !/^F\d/.test(key)) return null;
  const held = [e.ctrlKey && "Ctrl", e.altKey && "Alt", e.shiftKey && "Shift", e.metaKey && "Super"];
  return [...held.filter((m) => m !== false), key].join("+");
}

/** `Ctrl+Shift+KeyR` as `Ctrl + Shift + R`. */
export const formatShortcut = (keys: string) =>
  keys
    .split("+")
    .map((k) => (k === "Super" ? (isMac ? "Cmd" : "Win") : k.replace(/^(Key|Digit)(?=.$)/, "")))
    .join(" + ");

/** Whether the key that goes with commands is held: Cmd on a Mac, Ctrl elsewhere. */
export const commandHeld = (e: Pick<KeyboardEvent, "ctrlKey" | "altKey" | "metaKey">, mac = isMac) =>
  !e.altKey && (mac ? e.metaKey && !e.ctrlKey : e.ctrlKey && !e.metaKey);

/** A label that ends with its shortcut, with the keys of this computer. */
export const withKeys = (label: string, mac = isMac) =>
  mac ? label.replace(/(?:Ctrl|Strg)\+Y/, "Shift+Cmd+Z").replace(/(?:Ctrl|Strg)\+/, "Cmd+") : label;

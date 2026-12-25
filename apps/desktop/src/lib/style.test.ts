import { describe, expect, it } from "vitest";

import type { Appearance } from "../ipc";
import { awaitStyle, sameStyle, savedStyle, saveStyle, takeStyle, withStyle } from "./style";

const appearance = {
  background: { kind: "wallpaper", name: "dusk" },
  padding: 80,
  closeText: true,
  hiddenShortcuts: [12],
  showDrawings: true,
  drawingColor: "#8B6BFF",
} as unknown as Appearance;

function memory(start: Record<string, string> = {}) {
  const values = new Map(Object.entries(start));
  return {
    getItem: (k: string) => values.get(k) ?? null,
    setItem: (k: string, v: string) => void values.set(k, v),
    removeItem: (k: string) => void values.delete(k),
  };
}

describe("my style", () => {
  it("is taken once by each new recording", () => {
    const store = memory();
    awaitStyle("before", store);
    saveStyle({ ...appearance, padding: 10 }, store);
    awaitStyle("a", store);
    expect(takeStyle("before", store)).toBeNull();
    const style = takeStyle("a", store);
    expect(style && withStyle(appearance, style)).toEqual({ ...appearance, padding: 10 });
    expect(takeStyle("a", store)).toBeNull();
    saveStyle(null, store);
    expect(savedStyle(store)).toBeNull();
  });
  it("leaves the shortcuts and the picture of a recording", () => {
    const store = memory();
    saveStyle({ ...appearance, background: { kind: "image", path: "x.png" }, hiddenShortcuts: [] }, store);
    const style = savedStyle(store);
    expect(style && withStyle(appearance, style)).toEqual(appearance);
    expect(style && sameStyle(appearance, style)).toBe(true);
  });
  it("ignores what is damaged or unknown", () => {
    expect(savedStyle(memory({ style: "{" }))).toBeNull();
    expect(savedStyle(memory({ style: "[1]" }))).toBeNull();
    const odd = { padding: "wide", glitter: 3, background: null } as unknown as Partial<Appearance>;
    expect(withStyle(appearance, odd)).toEqual(appearance);
  });
});

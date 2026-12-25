import { expect, it } from "vitest";

import { gradients, sameBackground, solids, toCss } from "./scenes";

it("writes gradients as CSS", () => {
  expect(toCss({ kind: "solid", color: "#102030" })).toBe("#102030");
  expect(
    toCss({ kind: "gradient", angle: 90, stops: [{ color: "#000000", position: 0 }, { color: "#FFFFFF", position: 1000 }] }),
  ).toBe("linear-gradient(90deg, #000000 0%, #FFFFFF 100%)");
});

it("has distinct presets with valid stops", () => {
  const all = [...gradients, ...solids];
  expect(new Set(all.map((p) => p.name)).size).toBe(all.length);
  for (const [i, a] of all.entries()) {
    expect(all.findIndex((b) => sameBackground(a.background, b.background))).toBe(i);
    if (a.background.kind === "gradient") {
      const positions = a.background.stops.map((s) => s.position);
      expect(positions[0]).toBe(0);
      expect(positions.at(-1)).toBe(1000);
      expect([...positions].sort((x, y) => x - y)).toEqual(positions);
    }
  }
});

it("shows wallpapers by name", () => {
  expect(toCss({ kind: "wallpaper", name: "dusk" })).toMatch(/^url\(".*dusk.*"\) center \/ cover$/);
  expect(toCss({ kind: "wallpaper", name: "unknown" })).toBe("#000000");
  expect(sameBackground({ kind: "wallpaper", name: "dusk" }, { kind: "wallpaper", name: "dusk" })).toBe(true);
  expect(sameBackground({ kind: "wallpaper", name: "a" }, { kind: "wallpaper", name: "b" })).toBe(false);
  expect(sameBackground({ kind: "wallpaper", name: "a" }, { kind: "solid", color: "#000000" })).toBe(false);
});

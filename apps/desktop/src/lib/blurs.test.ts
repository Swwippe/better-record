import { describe, expect, it } from "vitest";

import { areaBetween, lanes, moveBlur, newBlur, resizeBlur } from "./blurs";

describe("blurs", () => {
  it("stays inside the recording", () => {
    const blur = newBlur("a", 9000, 10_000);
    expect([blur.startMs, blur.endMs]).toEqual([6000, 10_000]);
    expect(newBlur("a", 500, 1000)).toMatchObject({ startMs: 0, endMs: 1000 });
    expect(moveBlur([blur], "a", -50, 10_000)[0]).toMatchObject({ startMs: 0, endMs: 4000 });
    expect(resizeBlur([blur], "a", "start", 9990, 10_000)[0]).toMatchObject({ startMs: 9800, endMs: 10_000 });
    expect(resizeBlur([blur], "a", "end", 99_999, 10_000)[0]).toMatchObject({ endMs: 10_000 });
  });

  it("makes a rectangle from any two corners", () => {
    expect(areaBetween(600, 500, 200, 100)).toEqual({ x: 200, y: 100, width: 400, height: 400 });
    expect(areaBetween(1000, 1000, 1200, 1000)).toEqual({ x: 980, y: 980, width: 20, height: 20 });
  });

  it("puts blurs of the same time on different rows", () => {
    const at = (startMs: number, endMs: number) => ({ startMs, endMs });
    expect(lanes([at(0, 10), at(5, 15), at(10, 20)], 3)).toEqual([0, 1, 0]);
    expect(lanes([at(0, 10), at(1, 10), at(2, 10)], 2)).toEqual([0, 1, 1]);
  });
});

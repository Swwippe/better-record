import { describe, expect, it } from "vitest";

import { nextEvent, previousEvent, stripTiles } from "./timeline";

describe("stripTiles", () => {
  it("picks the frame nearest to each tile's middle", () => {
    expect(stripTiles(400, 100, 16)).toEqual([2, 6, 10, 14]);
    expect(stripTiles(1600, 100, 16)).toEqual(Array.from({ length: 16 }, (_, i) => i));
  });
  it("stays within the frames on a cut last tile", () => {
    expect(stripTiles(101, 100, 4)).toEqual([1, 3]);
    expect(stripTiles(0, 100, 4)).toEqual([]);
  });
});

describe("event jumps", () => {
  const events = [{ timeMs: 100 }, { timeMs: 500 }, { timeMs: 900 }];
  it("skips the event under the playhead", () => {
    expect(previousEvent(events, 500)).toBe(100);
    expect(nextEvent(events, 500)).toBe(900);
    expect(nextEvent(events, 499)).toBe(900);
  });
  it("stops at the ends", () => {
    expect(previousEvent(events, 50)).toBeNull();
    expect(nextEvent(events, 900)).toBeNull();
  });
});

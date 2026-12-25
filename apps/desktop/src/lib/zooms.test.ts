import { describe, expect, it } from "vitest";

import type { ZoomBlock } from "../ipc";
import { addZoom, changeZoom, formatScale, moveZoom, resizeZoom } from "./zooms";

const zoom = (id: string, startMs: number, endMs: number): ZoomBlock => ({
  id,
  startMs,
  endMs,
  scale: 180,
  focus: { kind: "cursor" },
  style: "camera", size: 94,
  auto: true,
});
const zooms = [zoom("a", 1000, 3000), zoom("b", 5000, 6000), zoom("c", 8000, 10_000)];
const DURATION = 12_000;
const spans = (list: ZoomBlock[] | null) => list?.map((z) => [z.startMs, z.endMs]);

describe("editing zooms", () => {
  it("keeps the others and makes the changed one the user's", () => {
    const changed = changeZoom(zooms, "b", { scale: 250 });
    expect(changed.map((z) => [z.scale, z.auto])).toEqual([
      [180, true],
      [250, false],
      [180, true],
    ]);
  });
  it("moves between the neighbours, keeping the length", () => {
    expect(spans(moveZoom(zooms, "b", 4000.4, DURATION))?.[1]).toEqual([4000, 5000]);
    expect(spans(moveZoom(zooms, "b", 0, DURATION))?.[1]).toEqual([3000, 4000]);
    expect(spans(moveZoom(zooms, "b", 99_000, DURATION))?.[1]).toEqual([7000, 8000]);
    expect(spans(moveZoom(zooms, "c", 99_000, DURATION))?.[2]).toEqual([10_000, 12_000]);
  });
  it("resizes down to the shortest length and up to the neighbours", () => {
    expect(spans(resizeZoom(zooms, "b", "start", 0, DURATION))?.[1]).toEqual([3000, 6000]);
    expect(spans(resizeZoom(zooms, "b", "start", 5900, DURATION))?.[1]).toEqual([5500, 6000]);
    expect(spans(resizeZoom(zooms, "b", "end", 9000, DURATION))?.[1]).toEqual([5000, 8000]);
    expect(spans(resizeZoom(zooms, "b", "end", 0, DURATION))?.[1]).toEqual([5000, 5500]);
  });
  it("adds where there is room, in order", () => {
    expect(spans(addZoom(zooms, "n", 6500, DURATION))?.[2]).toEqual([6000, 8000]);
    expect(spans(addZoom(zooms, "n", 0, DURATION))?.[0]).toEqual([0, 1000]);
    expect(spans(addZoom(zooms, "n", 12_000, DURATION))?.[3]).toEqual([10_000, 12_000]);
    expect(spans(addZoom([], "n", 2000, DURATION))).toEqual([[2000, 5000]]);
    expect(addZoom(zooms, "n", 2000, DURATION)).toBeNull();
    expect(addZoom([zoom("a", 300, 12_000)], "n", 100, DURATION)).toBeNull();
  });
  it("formats scales", () => {
    expect(formatScale(180)).toBe("1.8x");
  });
});

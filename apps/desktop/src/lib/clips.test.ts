import { describe, expect, it } from "vitest";

import type { ClipBlock } from "../ipc";
import { editedDuration, removeClip, shownAt, splitClip, toOutput, toSource, trimClip } from "./clips";

const clip = (id: string, startMs: number, endMs: number, speed = 100): ClipBlock => ({ id, startMs, endMs, speed });
const cut = [clip("a", 1000, 3000), clip("b", 5000, 9000, 200)];

describe("clips", () => {
  it("maps times both ways", () => {
    expect(editedDuration(cut)).toBe(4000);
    expect(toSource(cut, 1999)).toBe(2999);
    expect(toSource(cut, 2000)).toBe(5000);
    expect(toSource(cut, 9999)).toBe(9000);
    expect(shownAt(cut, 7000)).toBe(3000);
    expect(shownAt(cut, 4000)).toBeNull();
    expect([0, 4000, 9500].map((t) => toOutput(cut, t))).toEqual([0, 2000, 4000]);
  });

  it("splits under the playhead, not at the ends", () => {
    const parts = splitClip(cut, 3000, "c");
    expect(parts).toEqual([cut[0], clip("b", 5000, 7000, 200), clip("c", 7000, 9000, 200)]);
    expect(editedDuration(parts ?? [])).toBe(4000);
    expect(splitClip(cut, 2010, "c")).toBeNull();
  });

  it("trims up to the neighbours and keeps one clip", () => {
    expect(trimClip(cut, "b", "start", 0, 10_000)[1]?.startMs).toBe(3000);
    expect(trimClip(cut, "b", "end", 99_999, 10_000)[1]?.endMs).toBe(10_000);
    expect(trimClip(cut, "a", "end", 0, 10_000)[0]?.endMs).toBe(1100);
    expect(removeClip(cut, "a")).toEqual([cut[1]]);
    expect(removeClip([clip("a", 0, 10)], "a")).toBeNull();
  });
});

import { describe, expect, it } from "vitest";

import { seasonNow } from "./seasons";

describe("seasonNow", () => {
  it("knows each season and the time between", () => {
    expect(seasonNow(new Date(2027, 9, 31))).toBe("halloween");
    expect(seasonNow(new Date(2027, 11, 25))).toBe("christmas");
    expect(seasonNow(new Date(2027, 6, 1))).toBe("summer");
    expect(seasonNow(new Date(2027, 11, 27))).toBeNull();
    expect(seasonNow(new Date(2027, 2, 1))).toBeNull();
  });
});

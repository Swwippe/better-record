import { describe, expect, it } from "vitest";

import { ageInDays, formatClock, formatDate, formatDuration, formatTime } from "./time";

describe("times", () => {
  it("formats positions, lengths and clocks", () => {
    expect(formatTime(65_390)).toBe("1:05.3");
    expect(formatTime(-5)).toBe("0:00.0");
    expect(formatTime(3_723_900)).toBe("1:02:03");
    expect(formatDuration(59_600)).toBe("1:00");
    expect(formatDuration(3_600_000)).toBe("1:00:00");
    expect(formatClock(59_999)).toBe("00:59");
    expect(formatClock(3_661_000)).toBe("1:01:01");
  });

  it("formats dates relative to now, by calendar day", () => {
    const now = new Date(2026, 11, 22, 0, 30);
    const iso = (...d: [number, number, number, number, number]) => new Date(...d).toISOString();
    expect(formatDate(iso(2026, 11, 22, 0, 5), now)).toBe("Today, 00:05");
    expect(formatDate(iso(2026, 11, 21, 23, 50), now)).toBe("Yesterday, 23:50");
    expect(formatDate(iso(2026, 10, 3, 12, 0), now)).toBe("Nov 3");
    expect(formatDate(iso(2025, 10, 3, 12, 0), now)).toBe("Nov 3, 2025");
    expect(formatDate("nonsense", now)).toBe("");
    expect(ageInDays("nonsense", now)).toBe(Number.POSITIVE_INFINITY);
  });
});

import { describe, expect, it } from "vitest";

import { badges } from "./badges";

const at = (hour: number, name: string, ending = "mp4") => ({
  path: `${name}.${ending}`,
  name,
  screenshot: ending !== "mp4",
  modifiedMs: new Date(2026, 5, 10, hour).getTime(),
});

describe("badges", () => {
  it("counts what has been captured", () => {
    const got = badges([at(2, "FiveM 2026-06-10 02-00-00"), at(12, "ARC 2026-06-10 12-00-00", "png")]);
    const have = Object.fromEntries(got.map((b) => [b.id, b.have]));
    expect(have).toMatchObject({ clip1: 1, shot1: 1, gif1: 0, night: 1, early: 0, games: 2, day: 2 });
  });
});

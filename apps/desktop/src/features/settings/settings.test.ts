import { describe, expect, it } from "vitest";

import { readSettings } from "./useSettings";

const from = (saved: Record<string, string>) => readSettings((key) => saved[key] ?? null);

describe("readSettings", () => {
  it("has defaults, also for what it does not know", () => {
    expect(from({})).toMatchObject({ countdown: "3", minimize: true, openEditor: true, toured: false });
    expect(from({ countdown: "7", recordingRate: "fps999" })).toEqual(from({}));
  });
  it("keeps the choices, and the countdown of older versions", () => {
    expect(from({ countdown: "off" }).countdown).toBe("0");
    expect(from({ countdown: "on" }).countdown).toBe("3");
    expect(from({ minimize: "off", exportResolution: "uhd" })).toMatchObject({ minimize: false, exportResolution: "uhd" });
  });
});

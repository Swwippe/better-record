import { describe, expect, it } from "vitest";

import { pickLanguage, t } from ".";

describe("pickLanguage", () => {
  it("follows the computer, whatever the region", () => {
    expect(pickLanguage(["fr-CA", "en-US"])).toBe("fr");
    expect(pickLanguage(["pt-BR"])).toBe("pt");
  });
  it("tries the next languages, then English", () => {
    expect(pickLanguage(["ja-JP", "de-AT"])).toBe("de");
    expect(pickLanguage(["ja-JP"])).toBe("en");
    expect(pickLanguage([])).toBe("en");
  });
});

describe("t", () => {
  it("fills the names in", () => {
    expect(t("Today, {time}", { time: "14:03" })).toBe("Today, 14:03");
  });
});

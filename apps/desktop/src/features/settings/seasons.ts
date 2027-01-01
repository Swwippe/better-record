/** Themes that put themselves on for a while every year. */
export type Season = "halloween" | "christmas" | "summer";

export function seasonNow(now = new Date()): Season | null {
  const month = now.getMonth() + 1;
  if (month === 10) return "halloween";
  if (month === 12 && now.getDate() <= 26) return "christmas";
  if (month >= 6 && month <= 8) return "summer";
  return null;
}

/** This year's run of a season, so that turning it down lasts until it ends. */
export const seasonKey = (season: Season, now = new Date()) => `${season}-${String(now.getFullYear())}`;

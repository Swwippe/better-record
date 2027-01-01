import { t } from "../../i18n";
import type { MediaItem } from "../../ipc/bindings";

export type Tier = "bronze" | "silver" | "gold" | "legend";
export const POINTS: Record<Tier, number> = { bronze: 10, silver: 25, gold: 50, legend: 100 };

export type Badge = { id: string; tier: Tier; icon: string; title: string; detail: string; have: number; need: number };

const DATE = / \d{4}-\d{2}-\d{2} \d{2}-\d{2}-\d{2}( \(\d+\))?$/;

/** Every badge, and how far along it is, from what has been captured. */
export function badges(items: MediaItem[]): Badge[] {
  const gifs = items.filter((i) => i.path.endsWith(".gif"));
  const shots = items.filter((i) => i.screenshot && !i.path.endsWith(".gif"));
  const clips = items.filter((i) => !i.screenshot);
  const dates = items.map((i) => new Date(i.modifiedMs ?? 0));
  const between = (from: number, to: number) => dates.filter((d) => d.getHours() >= from && d.getHours() < to).length;
  const days = new Map<string, number>();
  for (const d of dates) days.set(d.toDateString(), (days.get(d.toDateString()) ?? 0) + 1);
  // A capture is named after its window, then the time.
  const games = new Set([...clips, ...shots].filter((i) => DATE.test(i.name)).map((i) => i.name.replace(DATE, "")));

  // Badges not listed here are bronze.
  const tiers: Record<string, Tier> = {
    clip10: "silver",
    gif10: "silver",
    games: "silver",
    day: "silver",
    clip50: "gold",
    weekend: "silver",
    games10: "gold",
    newyear: "gold",
    shot100: "gold",
    clip100: "legend",
  };
  const weekend = dates.filter((d) => d.getDay() === 0 || d.getDay() === 6).length;

  const badge = (id: string, icon: string, title: string, detail: string, have: number, need: number): Badge => ({
    id,
    tier: tiers[id] ?? "bronze",
    icon,
    title,
    detail,
    have: Math.min(have, need),
    need,
  });
  return [
    badge("clip1", "🎬", t("First clip"), t("Save your first clip"), clips.length, 1),
    badge("clip10", "🎞️", t("Highlight reel"), t("Save 10 clips"), clips.length, 10),
    badge("clip50", "💎", t("Half century"), t("Save 50 clips"), clips.length, 50),
    badge("clip100", "🏆", t("Clip machine"), t("Save 100 clips"), clips.length, 100),
    badge("shot1", "📸", t("Say cheese"), t("Take your first screenshot"), shots.length, 1),
    badge("shot100", "🖼️", t("100 screenshots"), t("Take 100 screenshots"), shots.length, 100),
    badge("gif1", "✨", t("It moves"), t("Make your first GIF"), gifs.length, 1),
    badge("gif10", "🌀", t("GIF wizard"), t("Make 10 GIFs"), gifs.length, 10),
    badge("night", "🦉", t("Night owl"), t("Capture something between midnight and 5 am"), between(0, 5), 1),
    badge("early", "🐦", t("Early bird"), t("Capture something between 5 and 8 am"), between(5, 8), 1),
    badge("games", "🎮", t("Game hopper"), t("Capture from 3 different games or windows"), games.size, 3),
    badge("weekend", "🛋️", t("Weekend warrior"), t("Capture 10 things at weekends"), weekend, 10),
    badge("games10", "🌍", t("World tour"), t("Capture from 10 different games or windows"), games.size, 10),
    badge("day", "🔥", t("On a roll"), t("Capture 5 things in one day"), Math.max(0, ...days.values()), 5),
    badge(
      "newyear",
      "🎆",
      t("New year, new clips"),
      t("Capture something on 1 January"),
      dates.filter((d) => d.getMonth() === 0 && d.getDate() === 1).length,
      1,
    ),
  ];
}

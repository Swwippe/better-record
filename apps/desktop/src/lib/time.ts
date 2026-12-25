import { currentLanguage, t } from "../i18n";

/** `1:05.3`, or `1:02:03` past an hour: a playhead position. */
export function formatTime(ms: number): string {
  const total = Math.max(0, ms) / 1000;
  const hours = Math.floor(total / 3600);
  const minutes = Math.floor((total % 3600) / 60);
  const seconds = total % 60;
  if (hours > 0) {
    return `${hours}:${String(minutes).padStart(2, "0")}:${String(Math.floor(seconds)).padStart(2, "0")}`;
  }
  const tenths = Math.floor((seconds % 1) * 10);
  return `${minutes}:${String(Math.floor(seconds)).padStart(2, "0")}.${tenths}`;
}

/** `0:12`, `1:02:03`: a length, rounded to the second. */
export function formatDuration(ms: number): string {
  const total = Math.round(Math.max(0, ms) / 1000);
  const hours = Math.floor(total / 3600);
  const minutes = Math.floor((total % 3600) / 60);
  const seconds = String(total % 60).padStart(2, "0");
  return hours > 0 ? `${hours}:${String(minutes).padStart(2, "0")}:${seconds}` : `${minutes}:${seconds}`;
}

/** `00:12`, `1:02:03`: a running recording's elapsed time. */
export function formatClock(ms: number): string {
  const total = Math.floor(Math.max(0, ms) / 1000);
  const hours = Math.floor(total / 3600);
  const minutes = Math.floor((total % 3600) / 60);
  const seconds = total % 60;
  const mm = String(minutes).padStart(2, "0");
  const ss = String(seconds).padStart(2, "0");
  return hours > 0 ? `${hours}:${mm}:${ss}` : `${mm}:${ss}`;
}

const timeOfDay = new Intl.DateTimeFormat(currentLanguage(), { hour: "2-digit", minute: "2-digit", hourCycle: "h23" });
const dayMonth = new Intl.DateTimeFormat(currentLanguage(), { day: "numeric", month: "short" });
const dayMonthYear = new Intl.DateTimeFormat(currentLanguage(), { day: "numeric", month: "short", year: "numeric" });

/** `Today, 14:03`, `Yesterday, 09:12`, `21 Dec`, `21 Dec 2025`. */
export function formatDate(iso: string, now: Date = new Date()): string {
  const date = new Date(iso);
  if (Number.isNaN(date.getTime())) return "";
  const startOfDay = (d: Date) => new Date(d.getFullYear(), d.getMonth(), d.getDate()).getTime();
  const days = Math.round((startOfDay(now) - startOfDay(date)) / 86_400_000);
  if (days === 0) return t("Today, {time}", { time: timeOfDay.format(date) });
  if (days === 1) return t("Yesterday, {time}", { time: timeOfDay.format(date) });
  return date.getFullYear() === now.getFullYear() ? dayMonth.format(date) : dayMonthYear.format(date);
}

/** Days between `iso` and `now` (0 today). */
export function ageInDays(iso: string, now: Date = new Date()): number {
  const date = new Date(iso);
  if (Number.isNaN(date.getTime())) return Number.POSITIVE_INFINITY;
  return (now.getTime() - date.getTime()) / 86_400_000;
}

import type { ProjectSummary } from "../../ipc";
import { ageInDays } from "../../lib/time";

export type Range = "all" | "week" | "month";

const maxAge: Record<Range, number> = { all: Number.POSITIVE_INFINITY, week: 7, month: 30 };

export type SortKey = "date" | "title" | "duration";
export type Sort = { key: SortKey; descending: boolean };

const compare: Record<SortKey, (a: ProjectSummary, b: ProjectSummary) => number> = {
  date: (a, b) => Date.parse(a.createdAt) - Date.parse(b.createdAt),
  title: (a, b) => a.title.localeCompare(b.title, undefined, { numeric: true, sensitivity: "base" }),
  duration: (a, b) => a.durationMs - b.durationMs,
};

/** A sorted copy of `projects`. */
export function sortProjects(projects: readonly ProjectSummary[], { key, descending }: Sort): ProjectSummary[] {
  const sign = descending ? -1 : 1;
  return [...projects].sort((a, b) => sign * compare[key](a, b));
}

/** The recordings whose title contains `query`, no older than `range`. */
export function filterProjects(
  projects: readonly ProjectSummary[],
  query: string,
  range: Range,
  now: Date = new Date(),
): ProjectSummary[] {
  const q = query.trim().toLowerCase();
  return projects.filter(
    (p) => ageInDays(p.createdAt, now) <= maxAge[range] && (q === "" || p.title.toLowerCase().includes(q)),
  );
}

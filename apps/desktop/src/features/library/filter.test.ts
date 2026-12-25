import { expect, it } from "vitest";

import type { ProjectSummary } from "../../ipc";
import { filterProjects, sortProjects, type Sort } from "./filter";

const now = new Date("2026-12-22T12:00:00Z");
const project = (title: string, createdAt: string): ProjectSummary => ({
  path: `C:\\${title}.brec`,
  id: title,
  title,
  createdAt,
  durationMs: 1000,
  width: 640,
  height: 360,
  status: "complete",
  appearance: {
    aspect: "landscape",
    screenOnly: false,
    background: { kind: "solid", color: "#000000" },
    padding: 0,
    cornerRadius: 0,
    shadowOpacity: 0,
    shadowBlur: 0,
    cursorPack: "graphite",
    cursorSize: 100,
    cursorSmoothing: 65,
    cursorAutoHide: true,
    cursorMotionBlur: 50,
    clickEffect: "ring",
    follow: "natural",
    tilt: 50,
    motionBlur: 50,
    cover: false,
    cursorLean: 60,
    closeText: true,
    showShortcuts: false,
    hiddenShortcuts: [],
    showDrawings: true,
    drawingColor: "#8B6BFF",
  },
});
const projects = [
  project("Demo login", "2026-12-21T12:00:00Z"),
  project("Tour", "2026-12-05T12:00:00Z"),
  project("Old demo", "2025-01-01T12:00:00Z"),
];
const titles = (query: string, range: "all" | "week" | "month") =>
  filterProjects(projects, query, range, now).map((p) => p.title);

it("filters by title and age", () => {
  expect(titles("", "all")).toEqual(["Demo login", "Tour", "Old demo"]);
  expect(titles(" DEMO ", "all")).toEqual(["Demo login", "Old demo"]);
  expect(titles("", "week")).toEqual(["Demo login"]);
  expect(titles("", "month")).toEqual(["Demo login", "Tour"]);
  expect(titles("tour", "week")).toEqual([]);
});

it("sorts by date, title or duration, both ways", () => {
  const clips = [
    { ...project("clip 10", "2026-12-05T12:00:00Z"), durationMs: 3000 },
    { ...project("Clip 2", "2026-12-21T12:00:00Z"), durationMs: 1000 },
    { ...project("alpha", "2025-01-01T12:00:00Z"), durationMs: 2000 },
  ];
  const sorted = (key: Sort["key"], descending: boolean) => sortProjects(clips, { key, descending }).map((p) => p.title);
  expect(sorted("date", true)).toEqual(["Clip 2", "clip 10", "alpha"]);
  expect(sorted("date", false)).toEqual(["alpha", "clip 10", "Clip 2"]);
  expect(sorted("title", false)).toEqual(["alpha", "Clip 2", "clip 10"]);
  expect(sorted("duration", true)).toEqual(["clip 10", "alpha", "Clip 2"]);
  expect(clips[0]?.title).toBe("clip 10");
});

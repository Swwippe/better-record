import type { CSSProperties } from "react";

import type { Filmstrip, ProjectInfo } from "../../ipc";

/** A box showing the recording at `timeMs`, from the filmstrip. */
export function stillStyle(project: ProjectInfo, strip: Filmstrip | null, timeMs: number): CSSProperties {
  const aspectRatio = `${project.width.toString()} / ${project.height.toString()}`;
  if (!strip) return { aspectRatio };
  const frame = Math.min(Math.floor((timeMs / Math.max(project.durationMs, 1)) * strip.frames), strip.frames - 1);
  return {
    aspectRatio,
    backgroundImage: `url(${strip.url})`,
    backgroundSize: `${(strip.frames * 100).toString()}% 100%`,
    backgroundPosition: `${((frame / Math.max(strip.frames - 1, 1)) * 100).toFixed(3)}% 0`,
  };
}

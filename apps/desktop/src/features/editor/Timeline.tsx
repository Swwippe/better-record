import { memo, useEffect, useLayoutEffect, useRef, useState, type KeyboardEvent, type PointerEvent } from "react";

import type { BlurBlock, ClipBlock, Filmstrip, ProjectInfo, TimelineEvent, WebcamBlock, ZoomBlock } from "../../ipc";
import { editedDuration, formatSpeed, placeClips, trimClip, type PlacedClip } from "../../lib/clips";
import { formatTime } from "../../lib/time";
import { stripTiles } from "../../lib/timeline";
import { cn } from "../../ui";
import type { Player } from "./usePlayer";
import { Handle } from "./BlockTrack";
import { BlurTrack } from "./BlurTrack";
import { WebcamTrack } from "./WebcamTrack";
import { ZoomTrack } from "./ZoomTrack";
import { t } from "../../i18n";

type Props = {
  project: ProjectInfo;
  /** In the edited video's time, like the player. */
  events: readonly TimelineEvent[];
  strip: Filmstrip | null;
  player: Player;
  enabled: boolean;
  /** Magnification of the time axis. */
  zoom: number;
  selected: string | null;
  onSelect: (id: string | null) => void;
  onZooms: (zooms: ZoomBlock[]) => void;
  onClips: (clips: ClipBlock[]) => void;
  onBlurs: (blurs: BlurBlock[]) => void;
  onWebcamLayouts: (layouts: WebcamBlock[]) => void;
};

/** A press that moves less than this is a click. */
const THRESHOLD = 3;
/** The frames inside the screen clip, and the space between them. */
const FRAME_HEIGHT = 42;
const FRAME_GAP = 6;

const position = (ms: number, duration: number) =>
  `${((Math.min(Math.max(ms, 0), duration) / duration) * 100).toFixed(3)}%`;

function useWidth<T extends HTMLElement>() {
  const ref = useRef<T>(null);
  const [width, setWidth] = useState(0);
  useLayoutEffect(() => {
    const el = ref.current;
    if (!el) return;
    const observer = new ResizeObserver(() => {
      setWidth(el.clientWidth);
    });
    observer.observe(el);
    return () => {
      observer.disconnect();
    };
  }, []);
  return [ref, width] as const;
}

/**
 * The edited video on a time axis: marks for clicks and shortcuts, the clips,
 * and the zooms. Click or drag beside the zooms to move the playhead (a click
 * also selects the clip), drag the ends of a clip to trim it;
 * arrow keys step by a second (Shift: 10 s).
 */
export function Timeline({ project, events, strip, player, enabled, zoom, selected, onSelect, onZooms, onClips, onBlurs, onWebcamLayouts }: Props) {
  const scroller = useRef<HTMLDivElement>(null);
  const [area, width] = useWidth<HTMLDivElement>();
  const [dragging, setDragging] = useState(false);
  const { state, seek, setScrubbing } = player;
  // While an end is dragged, the scale stays: the rest must not run away.
  const [frozen, setFrozen] = useState<number | null>(null);
  const duration = Math.max(frozen ?? editedDuration(project.clips), 1);
  const press = useRef<{ x: number; clip: string | null } | null>(null);

  // Zooming keeps the playhead in the middle; playing and jumping keep it in view.
  const time = useRef(state.timeMs);
  useEffect(() => {
    time.current = state.timeMs;
  }, [state.timeMs]);
  useLayoutEffect(() => {
    const el = scroller.current;
    if (el) el.scrollLeft = (time.current / duration) * width - el.clientWidth / 2;
  }, [zoom, width, duration]);
  useEffect(() => {
    const el = scroller.current;
    if (!el || dragging) return;
    const x = (state.timeMs / duration) * width;
    if (x < el.scrollLeft || x > el.scrollLeft + el.clientWidth - 48) el.scrollLeft = x - 48;
  }, [dragging, state.timeMs, width, duration]);

  const seekAt = (clientX: number) => {
    const rect = area.current?.getBoundingClientRect();
    if (!rect || rect.width <= 0) return;
    seek(Math.min(Math.max((clientX - rect.left) / rect.width, 0), 1) * duration);
  };
  const onPointerDown = (e: PointerEvent<HTMLDivElement>) => {
    if (!enabled || e.button !== 0) return;
    e.currentTarget.setPointerCapture(e.pointerId);
    const clip = (e.target as HTMLElement).closest<HTMLElement>("[data-clip]")?.dataset["clip"] ?? null;
    press.current = { x: e.clientX, clip };
    setDragging(true);
    setScrubbing(true);
    seekAt(e.clientX);
  };
  const end = (e: PointerEvent<HTMLDivElement>) => {
    if (!dragging) return;
    e.currentTarget.releasePointerCapture(e.pointerId);
    setDragging(false);
    setScrubbing(false);
    const p = press.current;
    if (p && Math.abs(e.clientX - p.x) < THRESHOLD) onSelect(p.clip);
  };
  const onKeyDown = (e: KeyboardEvent<HTMLDivElement>) => {
    const step = e.shiftKey ? 10_000 : 1000;
    const targets: Partial<Record<string, number>> = {
      ArrowLeft: state.timeMs - step,
      ArrowRight: state.timeMs + step,
      Home: 0,
      End: duration,
    };
    const target = targets[e.key];
    if (target === undefined || !enabled) return;
    e.preventDefault();
    seek(Math.min(Math.max(target, 0), duration));
  };

  return (
    <section aria-label={t("Timeline")} className="min-h-timeline shrink-0">
      <div ref={scroller} className="min-h-timeline overflow-x-auto overflow-y-hidden px-7">
        <div
          ref={area}
          onPointerDown={onPointerDown}
          onPointerMove={(e) => {
            if (dragging) seekAt(e.clientX);
          }}
          onPointerUp={end}
          onPointerCancel={end}
          className={cn("relative min-h-timeline pb-3", enabled ? "cursor-pointer" : "cursor-not-allowed")}
          style={{ width: `${(zoom * 100).toString()}%` }}
        >
          <div
            role="slider"
            tabIndex={enabled ? 0 : -1}
            aria-label={t("Playhead")}
            aria-valuemin={0}
            aria-valuemax={duration}
            aria-valuenow={state.timeMs}
            aria-valuetext={`${formatTime(state.timeMs)} of ${formatTime(duration)}`}
            onKeyDown={onKeyDown}
            className="pt-7"
          >
            <Marks events={events} duration={duration} />
            <Clips
              project={project}
              strip={strip}
              width={width}
              duration={duration}
              enabled={enabled}
              selected={selected}
              onSelect={onSelect}
              onChange={onClips}
              onTrimming={(trimming) => { setFrozen(trimming ? duration : null); }}
            />
          </div>
          <ZoomTrack
            zooms={project.zooms}
            clips={project.clips}
            recordingMs={project.durationMs}
            duration={duration}
            width={width}
            enabled={enabled}
            selected={selected}
            onSelect={onSelect}
            onChange={onZooms}
          />
          {project.hasWebcam && project.webcam.show && (
            <WebcamTrack
              layouts={project.webcam.layouts}
              clips={project.clips}
              recordingMs={project.durationMs}
              duration={duration}
              width={width}
              enabled={enabled}
              selected={selected}
              onSelect={onSelect}
              onChange={onWebcamLayouts}
            />
          )}
          {project.blurs.length > 0 && (
            <BlurTrack
              blurs={project.blurs}
              clips={project.clips}
              recordingMs={project.durationMs}
              duration={duration}
              width={width}
              enabled={enabled}
              selected={selected}
              onSelect={onSelect}
              onChange={onBlurs}
            />
          )}
          <div
            className="pointer-events-none absolute inset-y-0 z-20 w-px -translate-x-1/2 bg-record"
            style={{ left: position(state.timeMs, duration) }}
            aria-hidden="true"
          >
            <span className="absolute top-1 left-1/2 size-4 -translate-x-1/2 rounded-full bg-record" />
          </div>
        </div>
      </div>
    </section>
  );
}

type ClipsProps = {
  project: ProjectInfo;
  strip: Filmstrip | null;
  width: number;
  duration: number;
  enabled: boolean;
  selected: string | null;
  onSelect: (id: string | null) => void;
  onChange: (clips: ClipBlock[]) => void;
  onTrimming: (trimming: boolean) => void;
};

/** The parts of the recording that play, as blocks to select and trim. */
function Clips({ project, strip, width, duration, enabled, selected, onSelect, onChange, onTrimming }: ClipsProps) {
  const trim = useRef<{ clip: ClipBlock; edge: "start" | "end"; x: number; clips: readonly ClipBlock[]; scale: number } | null>(null);
  const placed = placeClips(project.clips);
  const onPointerDown = (e: PointerEvent<HTMLElement>, clip: ClipBlock) => {
    const edge = (e.target as HTMLElement).closest<HTMLElement>("[data-edge]")?.dataset["edge"];
    if (!enabled || e.button !== 0 || (edge !== "start" && edge !== "end")) return;
    // Not a seek of the timeline behind.
    e.stopPropagation();
    e.currentTarget.setPointerCapture(e.pointerId);
    trim.current = { clip, edge, x: e.clientX, clips: project.clips, scale: duration / Math.max(width, 1) };
    onSelect(clip.id);
    onTrimming(true);
  };
  const onPointerMove = (e: PointerEvent<HTMLElement>) => {
    const t = trim.current;
    if (!t) return;
    const by = ((e.clientX - t.x) * t.scale * t.clip.speed) / 100;
    onChange(trimClip(t.clips, t.clip.id, t.edge, (t.edge === "start" ? t.clip.startMs : t.clip.endMs) + by, project.durationMs));
  };
  const onEnd = () => {
    if (!trim.current) return;
    trim.current = null;
    onTrimming(false);
  };
  return (
    <div className="relative h-13" aria-hidden="true">
      {placed.map((p) => (
        <div
          key={p.clip.id}
          data-clip={p.clip.id}
          onPointerDown={(e) => { onPointerDown(e, p.clip); }}
          onPointerMove={onPointerMove}
          onPointerUp={onEnd}
          onPointerCancel={onEnd}
          className={cn(
            "group absolute inset-y-0 touch-none overflow-hidden rounded-lg bg-panel after:pointer-events-none after:absolute after:inset-0 after:rounded-lg after:ring-inset",
            p.clip.id === selected ? "after:ring-2 after:ring-fg" : "after:ring-1 after:ring-accent/60",
          )}
          style={{ left: position(p.start, duration), width: `calc(${((p.length / duration) * 100).toFixed(3)}% - ${placed.length > 1 ? "2px" : "0px"})` }}
        >
          <Frames project={project} strip={strip} placed={p} width={(p.length / duration) * width} />
          {p.clip.speed !== 100 && (
            <span className="absolute top-1/2 left-1/2 -translate-1/2 rounded-md bg-accent px-2 py-0.5 text-xs font-bold text-fg tabular">
              {formatSpeed(p.clip.speed)}
            </span>
          )}
          <span className={cn("transition-opacity", p.clip.id === selected ? "opacity-100" : "opacity-0 group-hover:opacity-100")}>
            <Handle edge="start" />
            <Handle edge="end" />
          </span>
        </div>
      ))}
    </div>
  );
}

type FramesProps = { project: ProjectInfo; strip: Filmstrip | null; placed: PlacedClip; width: number };

/** A clip as a strip of its own frames. */
const Frames = memo(
  function Frames({ project, strip, placed: { clip }, width }: FramesProps) {
    const tile = Math.max(24, (FRAME_HEIGHT * project.width) / Math.max(project.height, 1));
    const total = Math.max(project.durationMs, 1);
    return (
      <div className="flex h-full items-center" style={{ gap: FRAME_GAP }}>
        {strip &&
          stripTiles(width, tile + FRAME_GAP, strip.frames, clip.startMs / total, clip.endMs / total).map((frame, i) => (
            <span
              key={i}
              className="shrink-0"
              style={{
                width: tile,
                height: FRAME_HEIGHT,
                backgroundImage: `url(${strip.url})`,
                backgroundSize: `${(tile * strip.frames).toString()}px 100%`,
                backgroundPosition: `${(-tile * frame).toString()}px 0`,
              }}
            />
          ))}
      </div>
    );
  },
  (a, b) =>
    a.project.path === b.project.path &&
    a.strip === b.strip &&
    a.width === b.width &&
    a.placed.clip.startMs === b.placed.clip.startMs &&
    a.placed.clip.endMs === b.placed.clip.endMs,
);

/** When something was clicked or typed. */
const Marks = memo(function Marks({ events, duration }: { events: readonly TimelineEvent[]; duration: number }) {
  return (
    <div className="absolute inset-x-0 top-4 h-1" aria-hidden="true">
      {events.map((e, i) => (
        <span
          key={`${e.timeMs.toString()}-${i.toString()}`}
          className="absolute size-1 -translate-x-1/2 rounded-full bg-fg-subtle"
          style={{ left: position(e.timeMs, duration) }}
        />
      ))}
    </div>
  );
});

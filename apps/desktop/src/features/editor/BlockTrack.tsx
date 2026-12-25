import { useRef, type KeyboardEvent, type PointerEvent } from "react";

import type { ClipBlock } from "../../ipc";
import { toOutput, toSource } from "../../lib/clips";
import { formatTime } from "../../lib/time";
import { cn, Icon, type IconName } from "../../ui";
import { t } from "../../i18n";

/** Something that lasts from one time to another. */
type Block = { id: string; startMs: number; endMs: number };

/** What a track needs to know of the timeline. */
export type TrackFrame = {
  clips: readonly ClipBlock[];
  recordingMs: number;
  /** Of the edited video, which the track shows. */
  duration: number;
  width: number;
  enabled: boolean;
  selected: string | null;
  onSelect: (id: string) => void;
};

type Props<T extends Block> = TrackFrame & {
  /** In the recording's time, like `onChange`. */
  blocks: readonly T[];
  describe: (block: T) => { name: string; icon: IconName; text: string };
  move: (blocks: readonly T[], id: string, startMs: number, durationMs: number) => T[];
  resize: (blocks: readonly T[], id: string, edge: "start" | "end", timeMs: number, durationMs: number) => T[];
  onChange: (blocks: T[]) => void;
  /** Shown without blocks. */
  empty: { icon: IconName; text: string };
  /** The row of each block; one row without it. */
  rows?: readonly number[];
  /** Height of a row. */
  rowHeight: number;
  className?: string;
};

type Part = "body" | "start" | "end";
type Drag<T> = { id: string; part: Part; x: number; blocks: readonly T[]; moved: boolean };

/** A press that moves less than this is a click. */
const THRESHOLD = 3;
/** Arrow keys move a block by this (Shift: ten times). */
const NUDGE_MS = 100;

/** Blocks to move, stretch by their ends, and select. */
export function BlockTrack<T extends Block>({
  blocks,
  describe,
  move,
  resize,
  onChange,
  empty,
  rows,
  rowHeight,
  className,
  clips,
  recordingMs,
  duration,
  width,
  enabled,
  selected,
  onSelect,
}: Props<T>) {
  const drag = useRef<Drag<T> | null>(null);
  const small = rowHeight < 40;

  const onPointerDown = (e: PointerEvent<HTMLElement>, id: string) => {
    if (!enabled || e.button !== 0) return;
    // Not a seek of the timeline behind.
    e.stopPropagation();
    const part = (e.target as HTMLElement).closest<HTMLElement>("[data-edge]")?.dataset["edge"];
    e.currentTarget.setPointerCapture(e.pointerId);
    drag.current = { id, part: part === "start" || part === "end" ? part : "body", x: e.clientX, blocks, moved: false };
  };
  const onPointerMove = (e: PointerEvent<HTMLElement>) => {
    const d = drag.current;
    if (!d || width <= 0) return;
    const dx = e.clientX - d.x;
    if (!d.moved && Math.abs(dx) < THRESHOLD) return;
    d.moved = true;
    const block = d.blocks.find((z) => z.id === d.id);
    if (!block) return;
    const by = (dx / width) * duration;
    const moved = (sourceMs: number) => toSource(clips, toOutput(clips, sourceMs) + by);
    onChange(
      d.part === "body"
        ? move(d.blocks, d.id, moved(block.startMs), recordingMs)
        : resize(d.blocks, d.id, d.part, moved(d.part === "start" ? block.startMs : block.endMs), recordingMs),
    );
  };
  const onPointerUp = () => {
    const d = drag.current;
    drag.current = null;
    if (d) onSelect(d.id);
  };
  const onKeyDown = (e: KeyboardEvent<HTMLElement>, block: T) => {
    if (e.key === "Enter" || e.key === " ") {
      e.preventDefault();
      onSelect(block.id);
    }
    const by = { ArrowLeft: -NUDGE_MS, ArrowRight: NUDGE_MS }[e.key];
    if (by === undefined) return;
    e.preventDefault();
    onChange(move(blocks, block.id, block.startMs + by * (e.shiftKey ? 10 : 1), recordingMs));
  };

  const lines = Math.max(1, ...(rows ?? []).map((r) => r + 1));
  return (
    <div className={cn("relative rounded-lg bg-panel/60", className)} style={{ height: lines * rowHeight }}>
      {blocks.length === 0 && (
        <span className="pointer-events-none flex h-full items-center justify-center gap-2 text-xs text-fg-faint">
          <Icon name={empty.icon} size={18} />
          {empty.text}
        </span>
      )}
      {blocks.map((b, i) => {
        const [start, end] = [toOutput(clips, b.startMs), toOutput(clips, b.endMs)];
        // Entirely in what was cut out.
        if (end - start <= 1) return null;
        const { name, icon, text } = describe(b);
        return (
          <button
            key={b.id}
            type="button"
            disabled={!enabled}
            aria-label={t("{name} from {start} to {end}", { name, start: formatTime(start), end: formatTime(end) })}
            aria-pressed={b.id === selected}
            onPointerDown={(e) => { onPointerDown(e, b.id); }}
            onPointerMove={onPointerMove}
            onPointerUp={onPointerUp}
            onPointerCancel={() => { drag.current = null; }}
            onKeyDown={(e) => { onKeyDown(e, b); }}
            className={cn(
              "@container absolute cursor-grab touch-none overflow-hidden bg-linear-to-b from-block-from to-block-to text-fg active:cursor-grabbing",
              small ? "rounded-md" : "rounded-lg",
              b.id === selected ? "z-10 ring-2 ring-fg ring-inset" : "ring-1 ring-fg/30 ring-inset hover:brightness-110",
            )}
            style={{
              left: `${((start / duration) * 100).toFixed(3)}%`,
              width: `${(((end - start) / duration) * 100).toFixed(3)}%`,
              top: (rows?.[i] ?? 0) * rowHeight,
              height: rowHeight - (small ? 2 : 0),
            }}
          >
            <Handle edge="start" small={small} />
            <span className={cn("flex h-full items-center justify-center gap-1.5 px-4 font-semibold", small ? "text-xs" : "text-sm")}>
              <Icon name={icon} size={small ? 15 : 20} className="shrink-0 @max-[52px]:hidden" />
              <span className="@max-[92px]:hidden">{text}</span>
            </span>
            <Handle edge="end" small={small} />
          </button>
        );
      })}
    </div>
  );
}

export function Handle({ edge, small = false }: { edge: "start" | "end"; small?: boolean }) {
  return (
    <span
      data-edge={edge}
      className={cn("absolute inset-y-0 flex w-3 cursor-ew-resize items-center justify-center", edge === "start" ? "left-0" : "right-0")}
    >
      <span className={cn("w-1 rounded-full bg-fg/80", small ? "h-3" : "h-5")} />
    </span>
  );
}

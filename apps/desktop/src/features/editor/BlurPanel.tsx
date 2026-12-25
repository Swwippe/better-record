import { useRef, type PointerEvent } from "react";

import type { BlurBlock, Filmstrip, ProjectInfo } from "../../ipc";
import { areaBetween, changeBlur } from "../../lib/blurs";
import { toOutput } from "../../lib/clips";
import { formatTime } from "../../lib/time";
import { Button, Icon, Panel, Slider } from "../../ui";
import { PrivacySearch } from "./PrivacySearch";
import { stillStyle } from "./still";
import type { SearchingPrivacy } from "./usePrivacy";
import { t } from "../../i18n";

type Props = {
  project: ProjectInfo;
  strip: Filmstrip | null;
  selected: string | null;
  onSelect: (id: string | null) => void;
  onChange: (blurs: BlurBlock[]) => void;
  onAdd: () => void;
  searching: SearchingPrivacy;
  /** Goes to a moment of the recording. */
  onSeek: (recordedMs: number) => void;
  onRemove: (id: string) => void;
};

/** The hidden parts of the picture, or the settings of the selected one. */
export function BlurPanel({ project, strip, selected, onSelect, onChange, onAdd, onRemove, searching, onSeek }: Props) {
  const { blurs } = project;
  const blur = blurs.find((b) => b.id === selected);
  if (blur) {
    const set = (to: Partial<Omit<BlurBlock, "id">>) => {
      onChange(changeBlur(blurs, blur.id, to));
    };
    return (
      <Panel
        title={t("Blur")}
        className="h-full"
        action={
          <Button variant="ghost" size="sm" onClick={() => { onSelect(null); }}>
            {t("Done")}
          </Button>
        }
      >
        <div className="flex flex-col gap-6">
          <section aria-label={t("Area")} className="flex flex-col gap-3">
            <h3 className="text-xs font-medium text-fg">{t("Area")}</h3>
            <AreaPicker project={project} strip={strip} blur={blur} onChange={set} />
            <p className="text-xs text-fg-subtle">{t("Draw a rectangle over what to hide, or drag the one there to move it.")}</p>
          </section>
          <Slider
            label={t("Strength")}
            value={blur.strength}
            min={5}
            max={100}
            step={5}
            display={`${blur.strength.toString()}%`}
            onChange={(strength) => { set({ strength }); }}
          />
          <Button onClick={() => { set({ startMs: 0, endMs: project.durationMs }); }}>{t("Whole recording")}</Button>
          <Button icon="trash" onClick={() => { onRemove(blur.id); }}>
            {t("Delete blur")}
          </Button>
        </div>
      </Panel>
    );
  }
  return (
    <Panel title={t("Blur")} className="h-full" action={<span className="text-xs text-fg-subtle tabular">{blurs.length}</span>}>
      <div className="flex flex-col gap-2.5">
        <Button variant="primary" icon="blur" onClick={onAdd}>
          {t("Blur an area")}
        </Button>
        <p className="text-xs text-fg-subtle">{t("Hides a password, an address or a face for as long as you want.")}</p>
      </div>
      <div className="mt-6">
        <PrivacySearch
          key={project.path}
          searching={searching}
          shownAt={(ms) => toOutput(project.clips, ms)}
          onSeek={onSeek}
          onBlur={(found) => { onChange([...blurs, ...found]); }}
        />
      </div>
      <ol className="-mx-2 mt-5 flex flex-col gap-0.5">
        {blurs.map((b) => (
          <li key={b.id}>
            <button
              type="button"
              onClick={() => { onSelect(b.id); }}
              className="flex w-full items-center gap-3 rounded-lg px-2.5 py-2 text-left text-xs font-medium text-fg-muted transition-colors hover:bg-hover hover:text-fg"
            >
              <span className="flex size-7 shrink-0 items-center justify-center rounded-md bg-raised text-fg">
                <Icon name="blur" size={18} />
              </span>
              <span className="flex-1">{`${b.strength.toString()}%`}</span>
              <span className="text-2xs text-fg-subtle tabular">{formatTime(toOutput(project.clips, b.startMs))}</span>
            </button>
          </li>
        ))}
      </ol>
    </Panel>
  );
}

type PickerProps = {
  project: ProjectInfo;
  strip: Filmstrip | null;
  blur: BlurBlock;
  onChange: (area: Pick<BlurBlock, "x" | "y" | "width" | "height">) => void;
};

type Drag = { kind: "draw"; x: number; y: number } | { kind: "move"; dx: number; dy: number };

/** A small picture of the recording to draw the area on. */
function AreaPicker({ project, strip, blur, onChange }: PickerProps) {
  const drag = useRef<Drag | null>(null);
  const at = (e: PointerEvent<HTMLDivElement>): [number, number] => {
    const rect = e.currentTarget.getBoundingClientRect();
    return [((e.clientX - rect.left) / rect.width) * 1000, ((e.clientY - rect.top) / rect.height) * 1000];
  };
  const inside = (x: number, y: number) =>
    x >= blur.x && x <= blur.x + blur.width && y >= blur.y && y <= blur.y + blur.height;
  const percent = (v: number) => `${(v / 10).toString()}%`;
  return (
    <div
      onPointerDown={(e) => {
        if (e.button !== 0) return;
        e.currentTarget.setPointerCapture(e.pointerId);
        const [x, y] = at(e);
        drag.current = inside(x, y) ? { kind: "move", dx: x - blur.x, dy: y - blur.y } : { kind: "draw", x, y };
      }}
      onPointerMove={(e) => {
        const d = drag.current;
        if (!d) return;
        const [x, y] = at(e);
        if (d.kind === "draw") {
          onChange(areaBetween(d.x, d.y, x, y));
          return;
        }
        const place = (v: number, length: number) => Math.round(Math.min(Math.max(v, 0), 1000 - length));
        const { width, height } = blur;
        onChange({ x: place(x - d.dx, width), y: place(y - d.dy, height), width, height });
      }}
      onPointerUp={() => { drag.current = null; }}
      onPointerCancel={() => { drag.current = null; }}
      className="relative w-full cursor-crosshair touch-none overflow-hidden rounded-md bg-raised"
      style={stillStyle(project, strip, (blur.startMs + blur.endMs) / 2)}
    >
      <span
        aria-hidden="true"
        className="absolute cursor-move rounded-xs border-2 border-fg bg-accent/40 backdrop-blur-xs"
        style={{ left: percent(blur.x), top: percent(blur.y), width: percent(blur.width), height: percent(blur.height) }}
      />
    </div>
  );
}

import type { PointerEvent } from "react";

import type { Appearance, Filmstrip, ProjectInfo, ZoomBlock } from "../../ipc";
import { toOutput } from "../../lib/clips";
import { formatTime } from "../../lib/time";
import { stillStyle } from "./still";
import { changeZoom, formatScale, GLASS, SCALE } from "../../lib/zooms";
import { Button, cn, Icon, Panel, SegmentedControl, Slider, Toggle } from "../../ui";
import { t } from "../../i18n";

type Props = {
  project: ProjectInfo;
  strip: Filmstrip | null;
  selected: string | null;
  onSelect: (id: string | null) => void;
  onChange: (zooms: ZoomBlock[]) => void;
  /** Adds one at the playhead; `null` when there is no room. */
  onAdd: ((style: ZoomBlock["style"]) => void) | null;
  onRemove: (id: string) => void;
  onSuggest: () => void;
  onAppearance: (appearance: Appearance) => void;
};

const focuses = [
  { value: "cursor", label: t("Cursor") },
  { value: "point", label: t("Fixed point") },
] as const;

const styles = [
  { value: "camera", label: t("Camera"), icon: "zoomIn" },
  { value: "lens", label: t("Circle"), icon: "lens" },
] as const;

const follows = [
  { value: "natural", label: t("Natural") },
  { value: "centered", label: t("Centered") },
] as const;

/** The zooms of the recording, or the settings of the selected one. */
export function ZoomPanel({ project, strip, selected, onSelect, onChange, onAdd, onRemove, onSuggest, onAppearance }: Props) {
  const zoom = project.zooms.find((z) => z.id === selected);
  const suggestable = project.events.some((e) => e.kind !== "shortcut");
  if (zoom) {
    const { focus } = zoom;
    const set = (change: Partial<ZoomBlock>) => {
      onChange(changeZoom(project.zooms, zoom.id, change));
    };
    return (
      <Panel
        title={t("Zoom")}
        className="h-full"
        action={
          <Button variant="ghost" size="sm" onClick={() => { onSelect(null); }}>
            {t("Done")}
          </Button>
        }
      >
        <div className="flex flex-col gap-6">
          <section aria-label={t("Zoom style")} className="flex flex-col gap-3">
            <SegmentedControl label={t("Zoom style")} options={styles} value={zoom.style} onChange={(style) => { set({ style }); }} />
            <p className="text-xs text-fg-subtle">
              {zoom.style === "lens" ? t("A round magnifying glass over the video.") : t("The whole picture comes closer.")}
            </p>
          </section>
          <Slider
            label={t("Strength")}
            value={zoom.scale}
            min={SCALE.min}
            max={SCALE.max}
            step={10}
            display={formatScale(zoom.scale)}
            onChange={(scale) => { set({ scale }); }}
          />
          {zoom.style === "lens" && (
            <Slider
              label={t("Circle size")}
              value={zoom.size}
              min={GLASS.min}
              max={GLASS.max}
              step={2}
              display={`${zoom.size.toString()}%`}
              onChange={(size) => { set({ size }); }}
            />
          )}
          <section aria-label={t("Follow")} className="flex flex-col gap-3">
            <h3 className="text-xs font-medium text-fg">{t("Follow")}</h3>
            <SegmentedControl
              label={t("Follow")}
              options={focuses}
              value={focus.kind}
              onChange={(kind) => {
                if (kind !== focus.kind) set({ focus: kind === "cursor" ? { kind } : { kind, x: 500, y: 500 } });
              }}
            />
            {focus.kind === "point" && (
              <PointPicker
                project={project}
                strip={strip}
                timeMs={(zoom.startMs + zoom.endMs) / 2}
                x={focus.x}
                y={focus.y}
                onChange={(x, y) => { set({ focus: { kind: "point", x, y } }); }}
              />
            )}
          </section>
          <Button icon="trash" onClick={() => { onRemove(zoom.id); }}>
            {t("Delete zoom")}
          </Button>
        </div>
      </Panel>
    );
  }
  const { appearance } = project;
  const strength = (value: number) => (value === 0 ? t("Off") : `${value.toString()}%`);
  return (
    <Panel
      title={t("Zoom")}
      className="h-full"
      action={<span className="text-xs text-fg-subtle tabular">{project.zooms.length}</span>}
    >
      <div className="flex flex-col gap-2.5">
        <Button variant="primary" icon="zoomIn" disabled={onAdd === null} onClick={() => onAdd?.("camera")}>
          {t("Add at playhead")}
        </Button>
        <Button icon="lens" disabled={onAdd === null} onClick={() => onAdd?.("lens")}>
          {t("Add a circle zoom")}
        </Button>
        <Button icon="sparkle" disabled={!suggestable} onClick={onSuggest}>
          {t("Zoom automatically")}
        </Button>
        <p className="text-xs text-fg-subtle">
          {suggestable ? t("Zooms on your clicks and on the text you type.") : t("There are no clicks or typing in this recording.")}
        </p>
      </div>
      <section aria-label={t("Camera movement")} className="mt-6 flex flex-col gap-6">
        <div className="flex flex-col gap-3">
          <h3 className="text-xs font-medium text-fg">{t("Cursor in the frame")}</h3>
          <SegmentedControl
            label={t("Cursor in the frame")}
            options={follows}
            value={appearance.follow}
            onChange={(follow) => { onAppearance({ ...appearance, follow }); }}
          />
          <p className="text-xs text-fg-subtle">
            {appearance.follow === "centered"
              ? t("Always in the middle, even near the edges.")
              : t("Ignores small moves and stops at the edges.")}
          </p>
        </div>
        <div className="flex items-center justify-between gap-4">
          <span className="flex flex-col gap-1">
            <span className="text-xs font-medium text-fg">{t("Closer when typing")}</span>
            <span className="text-xs text-fg-subtle">{t("Zooms further in on text and follows it.")}</span>
          </span>
          <Toggle
            label={t("Closer when typing")}
            checked={appearance.closeText}
            onChange={(closeText) => { onAppearance({ ...appearance, closeText }); }}
          />
        </div>
        <Slider
          label={t("3D tilt")}
          value={appearance.tilt}
          max={100}
          step={5}
          display={strength(appearance.tilt)}
          onChange={(tilt) => { onAppearance({ ...appearance, tilt }); }}
        />
        <Slider
          label={t("Motion blur")}
          value={appearance.motionBlur}
          max={100}
          step={5}
          display={strength(appearance.motionBlur)}
          onChange={(motionBlur) => { onAppearance({ ...appearance, motionBlur }); }}
        />
      </section>
      <ol className="-mx-2 mt-5 flex flex-col gap-0.5">
        {project.zooms.map((z) => (
          <li key={z.id}>
            <button
              type="button"
              onClick={() => { onSelect(z.id); }}
              className="flex w-full items-center gap-3 rounded-lg px-2.5 py-2 text-left text-xs font-medium text-fg-muted transition-colors hover:bg-hover hover:text-fg"
            >
              <span className="flex size-7 shrink-0 items-center justify-center rounded-md bg-raised text-fg">
                <Icon name={z.style === "lens" ? "lens" : "zoomIn"} size={18} />
              </span>
              <span className="flex-1">{formatScale(z.scale)}</span>
              <span className="text-2xs text-fg-subtle tabular">{formatTime(toOutput(project.clips, z.startMs))}</span>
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
  timeMs: number;
  x: number;
  y: number;
  onChange: (x: number, y: number) => void;
};

/** A small picture of the recording to choose the place on. */
function PointPicker({ project, strip, timeMs, x, y, onChange }: PickerProps) {
  const pick = (e: PointerEvent<HTMLDivElement>) => {
    const rect = e.currentTarget.getBoundingClientRect();
    const at = (v: number, size: number) => Math.round(Math.min(Math.max(v / size, 0), 1) * 1000);
    onChange(at(e.clientX - rect.left, rect.width), at(e.clientY - rect.top, rect.height));
  };
  return (
    <div
      onPointerDown={(e) => {
        if (e.button !== 0) return;
        e.currentTarget.setPointerCapture(e.pointerId);
        pick(e);
      }}
      onPointerMove={(e) => {
        if (e.currentTarget.hasPointerCapture(e.pointerId)) pick(e);
      }}
      className={cn("relative w-full cursor-crosshair touch-none overflow-hidden rounded-md bg-raised")}
      style={stillStyle(project, strip, timeMs)}
    >
      <span
        aria-hidden="true"
        className="pointer-events-none absolute size-5 -translate-x-1/2 -translate-y-1/2 rounded-full border-3 border-fg bg-accent shadow-pill"
        style={{ left: `${(x / 10).toString()}%`, top: `${(y / 10).toString()}%` }}
      />
    </div>
  );
}

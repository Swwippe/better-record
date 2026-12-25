import type { WebcamSettings } from "../../ipc";
import { places, type WebcamPlace } from "../../lib/webcam";
import { Button, cn, Panel, Slider, Toggle } from "../../ui";
import { t } from "../../i18n";

type Props = {
  /** `null` for a recording without a webcam. */
  webcam: WebcamSettings | null;
  selected: string | null;
  onSelect: (id: string | null) => void;
  onChange: (webcam: WebcamSettings) => void;
  /** Adds a layout at the playhead; `null` when there is no room. */
  onAdd: ((layout: WebcamPlace) => void) | null;
  onRemove: (id: string) => void;
  /** Places it from what is said; `null` without subtitles. */
  onAuto: (() => void) | null;
};

const options = (["full", "split", "hidden"] as const).map((value) => ({ value, ...places[value] }));

const corners = [
  { value: "topLeft", label: t("Top left"), place: "top-1.5 left-1.5" },
  { value: "topRight", label: t("Top right"), place: "top-1.5 right-1.5" },
  { value: "bottomLeft", label: t("Bottom left"), place: "bottom-1.5 left-1.5" },
  { value: "bottomRight", label: t("Bottom right"), place: "right-1.5 bottom-1.5" },
] as const;

/** Where the webcam is in the video, or the settings of the selected layout. */
export function WebcamPanel({ webcam, selected, onSelect, onChange, onAdd, onRemove, onAuto }: Props) {
  if (!webcam) {
    return (
      <Panel title={t("Webcam")} className="h-full">
        <p className="text-xs text-fg-subtle">{t("This recording has no webcam. Choose one before you record.")}</p>
      </Panel>
    );
  }
  const block = webcam.layouts.find((l) => l.id === selected);
  if (block) {
    return (
      <Panel
        title={t("Webcam")}
        className="h-full"
        action={
          <Button variant="ghost" size="sm" onClick={() => { onSelect(null); }}>
            {t("Done")}
          </Button>
        }
      >
        <div className="flex flex-col gap-6">
          <div role="radiogroup" aria-label={t("Layout")} className="flex flex-col gap-2">
            {options.map((o) => (
              <Button
                key={o.value}
                icon={o.icon}
                variant={o.value === block.layout ? "primary" : "secondary"}
                onClick={() => {
                  onChange({ ...webcam, layouts: webcam.layouts.map((l) => (l.id === block.id ? { ...l, layout: o.value } : l)) });
                }}
              >
                {o.label}
              </Button>
            ))}
          </div>
          <Button icon="trash" onClick={() => { onRemove(block.id); }}>
            {t("Back to the corner")}
          </Button>
        </div>
      </Panel>
    );
  }
  const set = (change: Partial<WebcamSettings>) => {
    onChange({ ...webcam, ...change });
  };
  return (
    <Panel
      title={t("Webcam")}
      className="h-full"
      action={<Toggle label={t("Show the webcam")} checked={webcam.show} onChange={(show) => { set({ show }); }} />}
    >
      <div className={cn("flex flex-col gap-6", !webcam.show && "pointer-events-none opacity-50")} inert={!webcam.show}>
        <section aria-label={t("Automatic")} className="flex flex-col gap-2">
          <h3 className="mb-1 text-xs font-medium text-fg">{t("Automatic")}</h3>
          <Button icon="auto" disabled={onAuto === null} onClick={() => onAuto?.()}>
            {t("Follow what I say")}
          </Button>
          <p className="text-xs text-fg-subtle">
            {onAuto
              ? t("Full screen when you only speak, beside the screen when you point at it, in its corner when you use it.")
              : t("Make the subtitles first: the webcam is placed from what you say.")}
          </p>
        </section>
        <section aria-label={t("Add at the playhead")} className="flex flex-col gap-2">
          <h3 className="mb-1 text-xs font-medium text-fg">{t("Add at the playhead")}</h3>
          {options.map((o) => (
            <Button key={o.value} icon={o.icon} disabled={onAdd === null} onClick={() => onAdd?.(o.value)}>
              {o.label}
            </Button>
          ))}
          <p className="text-xs text-fg-subtle">{t("The rest of the time, it is in its corner.")}</p>
        </section>
        <section aria-label={t("Corner")} className="flex flex-col gap-3">
          <h3 className="text-xs font-medium text-fg">{t("Corner")}</h3>
          <div role="radiogroup" aria-label={t("Corner")} className="grid grid-cols-4 gap-2">
            {corners.map((c) => (
              <button
                key={c.value}
                type="button"
                role="radio"
                aria-checked={c.value === webcam.corner}
                aria-label={c.label}
                title={c.label}
                onClick={() => { set({ corner: c.value }); }}
                className={cn(
                  "relative h-11 rounded-md transition-colors",
                  c.value === webcam.corner ? "bg-accent-soft text-accent-text ring-2 ring-accent-hover ring-inset" : "bg-raised text-fg-muted hover:bg-hover hover:text-fg",
                )}
              >
                <span className={cn("absolute size-3.5 rounded-full bg-current", c.place)} />
              </button>
            ))}
          </div>
        </section>
        <Slider label={t("Size")} value={webcam.size} min={10} max={70} step={2} display={`${webcam.size.toString()}%`} onChange={(size) => { set({ size }); }} />
        <Slider label={t("Roundness")} value={webcam.roundness} max={100} step={5} display={webcam.roundness === 100 ? t("Circle") : `${webcam.roundness.toString()}%`} onChange={(roundness) => { set({ roundness }); }} />
        <div className="flex items-center justify-between text-xs font-medium text-fg">
          {t("Mirror")}
          <Toggle label={t("Mirror")} checked={webcam.mirror} onChange={(mirror) => { set({ mirror }); }} />
        </div>
      </div>
    </Panel>
  );
}

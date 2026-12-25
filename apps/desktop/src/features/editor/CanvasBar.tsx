import type { Appearance } from "../../ipc";
import { cn, Icon, type IconName } from "../../ui";
import { t } from "../../i18n";

type Aspect = Appearance["aspect"];

const shapes: readonly { value: Aspect; label: string; icon: IconName }[] = [
  { value: "source", label: t("Auto"), icon: "auto" },
  { value: "landscape", label: "16:9", icon: "wide" },
  { value: "square", label: "1:1", icon: "square" },
  { value: "portrait", label: "9:16", icon: "tall" },
];

type Shape = Pick<Appearance, "aspect" | "cover" | "screenOnly">;

type Props = Shape & { onChange: (shape: Shape) => void; enabled: boolean };

/** Above the preview: the canvas's shape, and whether the recording fills it. */
export function CanvasBar({ aspect: chosen, cover, screenOnly, onChange, enabled }: Props) {
  // With nothing around it, a recording that is not cropped keeps its own shape.
  const aspect = screenOnly && !cover ? "source" : chosen;
  const button = (selected: boolean) =>
    cn(
      "flex h-8 items-center gap-2 rounded-md px-3 text-xs font-semibold transition-colors",
      selected ? "bg-raised text-fg" : "text-fg-subtle hover:text-fg",
    );
  return (
    <div className="flex h-11 shrink-0 items-center justify-center gap-1">
    <div role="radiogroup" aria-label={t("Canvas shape")} className="flex gap-1">
      {shapes.map((o) => (
        <button
          key={o.value}
          type="button"
          role="radio"
          aria-checked={o.value === aspect}
          disabled={!enabled}
          onClick={() => {
            // A wide recording would be tiny in a tall frame: fill it by default.
            if (o.value !== aspect) onChange({ aspect: o.value, cover: o.value !== "source" && (screenOnly || o.value === "portrait"), screenOnly });
          }}
          className={button(o.value === aspect)}
        >
          <Icon name={o.icon} size={18} />
          {o.label}
        </button>
      ))}
    </div>
      <span className="mx-2 h-4 w-px bg-line-strong" aria-hidden="true" />
      {aspect !== "source" && !screenOnly && (
          <button
            type="button"
            aria-pressed={cover}
            title={t("Fill the frame and follow the cursor, instead of showing the whole recording")}
            disabled={!enabled}
            onClick={() => {
              onChange({ aspect, cover: !cover, screenOnly });
            }}
            className={button(cover)}
          >
            <Icon name="maximize" size={18} />
            {t("Fill")}
          </button>
      )}
      <button
        type="button"
        aria-pressed={screenOnly}
        title={t("Only the recording, edge to edge: no background and no webcam")}
        disabled={!enabled}
        onClick={() => {
          onChange({ aspect: chosen, cover, screenOnly: !screenOnly });
        }}
        className={button(screenOnly)}
      >
        <Icon name="display" size={18} />
        {t("Screen only")}
      </button>
    </div>
  );
}

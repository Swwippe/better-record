import type { Appearance, SceneAssets } from "../../ipc";
import { Button, cn, Icon, Panel, SegmentedControl, Slider, Swatch, Toggle } from "../../ui";
import { t } from "../../i18n";

type Props = {
  appearance: Appearance;
  cursors: SceneAssets["cursors"];
  onChange: (appearance: Appearance) => void;
};

/** The defaults of a new recording (`CursorStyle::default` in br-project). */
const defaults = {
  cursorPack: "graphite",
  cursorSize: 140,
  cursorSmoothing: 65,
  cursorMotionBlur: 50,
  cursorAutoHide: true,
  cursorLean: 60,
  clickEffect: "ring",
} as const;

const clickEffects = [
  { value: "press", label: t("Simple") },
  { value: "tilt", label: t("3D tilt") },
  { value: "ring", label: t("Ring") },
  { value: "ripple", label: t("Ripple") },
  { value: "pulse", label: t("Pulse") },
  { value: "none", label: t("Off") },
] as const;

/** The first is `DrawingStyle::default` in br-project. */
const inks = [
  { color: "#8B6BFF", label: t("Violet") },
  { color: "#FF3B5C", label: t("Red") },
  { color: "#FFC93C", label: t("Yellow") },
  { color: "#34D399", label: t("Green") },
  { color: "#FFFFFF", label: t("White") },
] as const;

/** How the recorded pointer is drawn: its movement and its style. */
export function CursorPanel({ appearance, cursors, onChange }: Props) {
  const { cursorPack, cursorSize, cursorSmoothing, cursorMotionBlur, cursorAutoHide, cursorLean, clickEffect, showDrawings, drawingColor } = appearance;
  const choose = (pack: Appearance["cursorPack"]) => {
    onChange({ ...appearance, cursorPack: pack });
  };
  return (
    <Panel
      title={t("Cursor")}
      className="h-full"
      action={
        <Button
          variant="ghost"
          size="sm"
          disabled={
            cursorPack === defaults.cursorPack &&
            cursorSize === defaults.cursorSize &&
            cursorSmoothing === defaults.cursorSmoothing &&
            cursorMotionBlur === defaults.cursorMotionBlur &&
            cursorAutoHide === defaults.cursorAutoHide &&
            cursorLean === defaults.cursorLean &&
            clickEffect === defaults.clickEffect
          }
          onClick={() => {
            onChange({ ...appearance, ...defaults });
          }}
        >
          {t("Reset")}
        </Button>
      }
    >
      <div className="flex flex-col gap-6">
        <Slider
          label={t("Size")}
          value={cursorSize}
          min={50}
          max={400}
          step={10}
          display={`${(cursorSize / 100).toFixed(1)}x`}
          onChange={(size) => {
            onChange({ ...appearance, cursorSize: size });
          }}
        />
        <Slider
          label={t("Smoothing")}
          value={cursorSmoothing}
          max={100}
          step={5}
          display={cursorSmoothing === 0 ? t("Off") : `${cursorSmoothing.toString()}%`}
          onChange={(smoothing) => {
            onChange({ ...appearance, cursorSmoothing: smoothing });
          }}
        />
        <Slider
          label={t("Motion blur")}
          value={cursorMotionBlur}
          max={100}
          step={5}
          display={cursorMotionBlur === 0 ? t("Off") : `${cursorMotionBlur.toString()}%`}
          onChange={(blur) => {
            onChange({ ...appearance, cursorMotionBlur: blur });
          }}
        />
        <Slider
          label={t("Lean on big moves")}
          value={cursorLean}
          max={100}
          step={5}
          display={cursorLean === 0 ? t("Off") : `${cursorLean.toString()}%`}
          onChange={(lean) => {
            onChange({ ...appearance, cursorLean: lean });
          }}
        />
        <section aria-label={t("Click animation")} className="flex flex-col gap-3">
          <h3 className="text-xs font-medium text-fg">{t("Click animation")}</h3>
          <SegmentedControl
            label={t("Click animation")}
            columns={3}
            options={clickEffects}
            value={clickEffect}
            onChange={(effect) => {
              onChange({ ...appearance, clickEffect: effect });
            }}
          />
        </section>
        <section aria-label={t("Drawings")} className="flex flex-col gap-3">
          <div className="flex items-center justify-between text-xs font-medium text-fg">
            {t("Drawings")}
            <Toggle
              label={t("Drawings")}
              checked={showDrawings}
              onChange={(show) => {
                onChange({ ...appearance, showDrawings: show });
              }}
            />
          </div>
          <p className="text-xs text-fg-subtle">{t("What you drew by holding Ctrl and Alt while recording.")}</p>
          {showDrawings && (
            <div role="radiogroup" aria-label={t("Color")} className="flex gap-2.5">
              {inks.map((ink) => (
                <Swatch
                  key={ink.color}
                  label={ink.label}
                  background={ink.color}
                  selected={drawingColor === ink.color}
                  onSelect={() => {
                    onChange({ ...appearance, drawingColor: ink.color });
                  }}
                />
              ))}
            </div>
          )}
        </section>
        <div className="flex items-center justify-between text-xs font-medium text-fg">
          {t("Hide when not used")}
          <Toggle
            label={t("Hide when not used")}
            checked={cursorAutoHide}
            onChange={(hide) => {
              onChange({ ...appearance, cursorAutoHide: hide });
            }}
          />
        </div>
        <div role="radiogroup" aria-label={t("Cursor style")} className="grid grid-cols-2 gap-2.5">
          {cursors.map((c) => (
            <Tile
              key={c.pack}
              label={c.pack.charAt(0).toUpperCase() + c.pack.slice(1)}
              selected={c.pack === cursorPack}
              onSelect={() => {
                choose(c.pack);
              }}
            >
              <img src={c.arrow} alt="" draggable={false} className="size-13" />
              <img src={c.pointer} alt="" draggable={false} className="-ml-2 size-13" />
            </Tile>
          ))}
          <Tile
            label={t("As recorded")}
            selected={cursorPack === "system"}
            onSelect={() => {
              choose("system");
            }}
          >
            <Icon name="display" size={30} className="text-fg-muted" />
          </Tile>
        </div>
      </div>
    </Panel>
  );
}

type TileProps = { label: string; selected: boolean; onSelect: () => void; children: React.ReactNode };

function Tile({ label, selected, onSelect, children }: TileProps) {
  return (
    <button
      type="button"
      role="radio"
      aria-checked={selected}
      onClick={onSelect}
      className={cn(
        "flex flex-col items-center gap-0.5 rounded-lg pt-2 pb-2.5 text-xs font-semibold transition-colors",
        selected ? "bg-accent-soft text-fg ring-2 ring-accent-hover ring-inset" : "bg-raised text-fg-muted hover:bg-hover hover:text-fg",
      )}
    >
      <span className="flex h-15 items-center justify-center">{children}</span>
      {label}
    </button>
  );
}

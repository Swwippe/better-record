import { call, commands, describe, type Appearance, type SceneBackground } from "../../ipc";
import { Button, cn, ColorField, Panel, SegmentedControl, Slider, Swatch } from "../../ui";
import { gradients, sameBackground, solids, toCss } from "./scenes";
import { StyleSection } from "./StyleSection";
import { useBackgroundCss } from "./useBackgroundCss";
import { t, translated } from "../../i18n";

type Props = {
  /** Path of the project, which holds the user's own picture. */
  project: string;
  appearance: Appearance;
  wallpapers: readonly string[];
  onChange: (appearance: Appearance) => void;
  onError: (message: string) => void;
};

type Kind = Exclude<SceneBackground["kind"], "image">;

const kinds = [
  { value: "wallpaper", label: t("Images") },
  { value: "gradient", label: t("Gradients") },
  { value: "solid", label: t("Colors") },
] as const;

/** The defaults of a new recording (`Edit::default` in br-project). */
const defaults: Pick<Appearance, "background" | "padding" | "cornerRadius" | "shadowOpacity" | "shadowBlur"> = {
  background: { kind: "wallpaper", name: "dusk" },
  padding: 80,
  cornerRadius: 12,
  shadowOpacity: 450,
  shadowBlur: 30,
};

const percent = (perMille: number) => `${(perMille / 10).toFixed(perMille % 10 === 0 ? 0 : 1)}%`;

/** What surrounds the recording: background, frame, shadow. */
export function ScenePanel({ project, appearance, wallpapers, onChange, onError }: Props) {
  const { background } = appearance;
  const kind: Kind = background.kind === "image" ? "wallpaper" : background.kind;
  const current = useBackgroundCss(project, background);
  const set = (change: Partial<Appearance>) => {
    // Choosing what is around the recording is wanting to see it.
    onChange({ ...appearance, ...change, screenOnly: false });
  };
  const pictures = wallpapers.map((name) => ({
    name: name.charAt(0).toUpperCase() + name.slice(1),
    background: { kind: "wallpaper", name } as const,
  }));
  const presets = { wallpaper: pictures, gradient: gradients, solid: solids }[kind];
  const pickPicture = () => {
    call(commands.pickBackground(t("Choose a background"), t("Images")))
      .then((path) => {
        if (path !== null) set({ background: { kind: "image", path } });
      })
      .catch((e: unknown) => {
        onError(describe(e));
      });
  };
  const setKind = (next: Kind) => {
    const first = { wallpaper: pictures, gradient: gradients, solid: solids }[next][0];
    if (next !== kind && first) set({ background: first.background });
  };
  const isDefault =
    !appearance.screenOnly &&
    sameBackground(background, defaults.background) &&
    (["padding", "cornerRadius", "shadowOpacity", "shadowBlur"] as const).every(
      (k) => appearance[k] === defaults[k],
    );

  return (
    <Panel
      title={t("Scene")}
      className="h-full"
      action={
        <Button
          variant="ghost"
          size="sm"
          disabled={isDefault}
          onClick={() => {
            set(defaults);
          }}
        >
          {t("Reset")}
        </Button>
      }
    >
      <Group title={t("Background")}>
        <SegmentedControl label={t("Background type")} options={kinds} value={kind} onChange={setKind} />
        <div role="radiogroup" aria-label={t("Background")} className={cn("grid gap-2", kind === "wallpaper" ? "grid-cols-3" : "grid-cols-5")}>
          {presets.map((p) => (
            <Swatch
              key={p.name}
              label={translated(p.name)}
              wide={kind === "wallpaper"}
              background={toCss(p.background)}
              selected={sameBackground(p.background, background)}
              onSelect={() => {
                set({ background: p.background });
              }}
            />
          ))}
          {background.kind === "image" && (
            <Swatch label={t("My picture")} wide background={current} selected onSelect={() => undefined} />
          )}
        </div>
        {kind === "wallpaper" && (
          <Button icon="scene" onClick={pickPicture}>
            {t("Use my own picture")}
          </Button>
        )}
        {background.kind === "solid" ? (
          <ColorField
            label={t("Color")}
            value={background.color}
            onChange={(color) => {
              set({ background: { kind: "solid", color } });
            }}
          />
        ) : background.kind === "gradient" ? (
          <>
            <div className={cn("grid gap-2", background.stops.length === 3 ? "grid-cols-3" : "grid-cols-2")}>
              {background.stops.map((s, i) => (
                <ColorField
                  key={i}
                  label={t("Gradient color {n}", { n: i + 1 })}
                  value={s.color}
                  onChange={(color) => {
                    const stops = background.stops.map((t, j) => (j === i ? { ...t, color } : t));
                    set({ background: { ...background, stops } });
                  }}
                />
              ))}
            </div>
            <Slider
              label={t("Angle")}
              value={background.angle}
              max={359}
              display={`${background.angle.toString()}°`}
              onChange={(angle) => {
                set({ background: { ...background, angle } });
              }}
            />
          </>
        ) : null}
      </Group>

      <Group title={t("Frame")}>
        <Slider label={t("Padding")} value={appearance.padding} max={250} step={5} display={percent(appearance.padding)} onChange={(padding) => { set({ padding }); }} />
        <Slider label={t("Corners")} value={appearance.cornerRadius} max={100} step={2} display={percent(appearance.cornerRadius)} onChange={(cornerRadius) => { set({ cornerRadius }); }} />
        <Slider label={t("Shadow")} value={appearance.shadowOpacity} max={1000} step={10} display={percent(appearance.shadowOpacity)} onChange={(shadowOpacity) => { set({ shadowOpacity }); }} />
        <Slider label={t("Softness")} value={appearance.shadowBlur} max={100} step={2} display={percent(appearance.shadowBlur)} onChange={(shadowBlur) => { set({ shadowBlur }); }} />
      </Group>

      <Group title={t("My style")}>
        <StyleSection appearance={appearance} onChange={onChange} />
      </Group>
    </Panel>
  );
}

function Group({ title, children }: { title: string; children: React.ReactNode }) {
  return (
    <section aria-label={title} className="flex flex-col gap-4 py-3 first:pt-0 last:pb-0">
      <h3 className="text-sm font-semibold text-fg">{title}</h3>
      {children}
    </section>
  );
}

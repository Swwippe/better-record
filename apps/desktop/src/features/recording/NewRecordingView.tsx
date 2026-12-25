import { motion } from "motion/react";
import { useEffect, useState, type KeyboardEvent, type ReactNode } from "react";

import type { SourceRef, Sources } from "../../ipc";
import { formatClock } from "../../lib/time";
import { Button, Callout, cn, Icon, Menu, Spinner, spring, type IconName, type MenuItem } from "../../ui";
import type { Settings } from "../settings/useSettings";
import type { SourcesState } from "../sources/useSources";
import { rememberChoice } from "./lastChoice";
import { usePreviews } from "./usePreviews";
import type { RecorderState } from "./useRecorder";
import { useSound, type SoundChoice } from "./useSound";
import { useWebcam, type WebcamChoice } from "./useWebcam";
import { t } from "../../i18n";

type Kind = "display" | "window";

const kinds = [
  { value: "display", label: t("Display"), icon: "display" },
  { value: "window", label: t("Window"), icon: "window" },
] as const;

type Card = { id: string; title: string; detail: string; ratio: number };

function cards(sources: Sources, kind: Kind): Card[] {
  if (sources.asked) {
    const title = kind === "display" ? t("Choose a display") : t("Choose a window");
    return [{ id: kind, title, detail: t("Your desktop asks which one when you start recording."), ratio: 16 / 9 }];
  }
  if (kind === "display") {
    return sources.displays.map((d) => ({
      id: d.id,
      title: d.name || t("Display"),
      detail: [`${d.width} × ${d.height}`, d.refreshHz ? `${d.refreshHz} Hz` : null, d.primary ? t("Primary") : null]
        .filter(Boolean)
        .join(" · "),
      ratio: d.width / Math.max(1, d.height),
    }));
  }
  return sources.windows.map((w) => ({
    id: w.id,
    title: w.title,
    detail: `${w.app ?? t("Unknown app")} · ${w.width} × ${w.height}`,
    ratio: w.width / Math.max(1, w.height),
  }));
}

/** How many sources are laid out on each side of the selected one: the last is out of sight. */
const SIDE = 2;

type Props = { sources: SourcesState; recorder: RecorderState; settings: Settings };

/** Choose a display or a window from its live picture, record it, stop. */
export function NewRecordingView({ sources, recorder, settings }: Props) {
  const [kind, setKind] = useState<Kind>("display");
  const [selected, setSelected] = useState<SourceRef | null>(null);
  const sound = useSound();
  const webcam = useWebcam();
  const list = sources.sources ? cards(sources.sources, kind) : [];
  const idle = recorder.status === "idle";

  // The displays come primary first, the windows front to back: the first one
  // stands in until a choice is made, or when the chosen window is gone.
  const chosen = selected?.kind === kind ? list.findIndex((c) => c.id === selected.id) : -1;
  const at = Math.max(0, chosen);
  const card = list[at] ?? null;
  const asked = sources.sources?.asked ?? false;
  const source: SourceRef | null = !card ? null : asked ? { kind: "asked", window: kind === "window" } : { kind, id: card.id };

  // What is there now: when the view opens, a recording ends, or the app is
  // used again after another one.
  const { refresh } = sources;
  const { refresh: refreshSound } = sound;
  const { refresh: refreshWebcam } = webcam;
  useEffect(() => {
    if (!idle) return;
    const all = () => {
      refresh();
      refreshSound();
      refreshWebcam();
    };
    all();
    window.addEventListener("focus", all);
    return () => {
      window.removeEventListener("focus", all);
    };
  }, [idle, refresh, refreshSound, refreshWebcam]);

  // Read again by the shortcut when it is pressed.
  useEffect(() => {
    if (source) rememberChoice({ source, sound: sound.sources, webcam: webcam.webcam?.id ?? null });
  });

  const previews = usePreviews(
    kind,
    card?.id ?? null,
    list.filter((_, i) => i !== at && Math.abs(i - at) <= SIDE).map((c) => c.id),
    sources.sources,
    { enabled: idle && !asked, withoutApp: settings.minimize },
  );

  if (recorder.status === "recording" || recorder.status === "stopping") {
    return <Recording recorder={recorder} />;
  }

  const select = (index: number) => {
    const next = list[index];
    if (next && idle) setSelected({ kind, id: next.id });
  };
  const onKeyDown = (e: KeyboardEvent) => {
    if (e.key === "ArrowLeft") select(at - 1);
    else if (e.key === "ArrowRight") select(at + 1);
  };

  return (
    <div className="flex h-full min-h-0 flex-col items-center gap-4 overflow-hidden pt-1 pb-7">
      <KindTabs kind={kind} onChange={setKind} disabled={!idle} />

      {(sources.error ?? recorder.error) && (
        <div className="w-full max-w-2xl shrink-0 px-6">
          {sources.error && <Callout tone="danger">{sources.error}</Callout>}
          {recorder.error && (
            <Callout tone="danger" onDismiss={recorder.clearError}>
              {recorder.error}
            </Callout>
          )}
        </div>
      )}

      {card ? (
        <>
          <section
            aria-label={kind === "display" ? t("Displays") : t("Windows")}
            onKeyDown={onKeyDown}
            className="[container-type:size] relative min-h-0 w-full flex-1"
          >
            {list.map((c, i) => (
              Math.abs(i - at) <= SIDE && (
                <Tile
                  key={`${kind} ${c.id}`}
                  card={c}
                  icon={kind}
                  offset={i - at}
                  picture={asked ? null : previews[c.id]}
                  disabled={!idle}
                  onSelect={() => {
                    select(i);
                  }}
                />
              )
            ))}
            {at > 0 && <Arrow side="left" disabled={!idle} onClick={() => { select(at - 1); }} />}
            {at < list.length - 1 && <Arrow side="right" disabled={!idle} onClick={() => { select(at + 1); }} />}
          </section>

          <div className="flex max-w-xl min-w-0 shrink-0 flex-col items-center px-6">
            {list.length > 1 ? (
              <Menu
                label={kind === "display" ? t("Displays") : t("Windows")}
                items={list.map((c, i) => ({ label: c.title, icon: kind, onSelect: () => { select(i); } }))}
                className="flex max-w-full items-center gap-2.5 rounded-full px-4 py-0.5 transition-colors hover:bg-panel"
              >
                <span className="truncate text-title font-bold text-fg">{card.title}</span>
                <Icon name="chevronDown" size={15} className="shrink-0 text-fg-subtle" />
              </Menu>
            ) : (
              <h1 className="max-w-full truncate text-title font-bold text-fg">{card.title}</h1>
            )}
            <span className="max-w-full truncate text-sm text-fg-subtle tabular">{card.detail}</span>
          </div>
        </>
      ) : (
        <div className="flex min-h-0 flex-1 flex-col items-center justify-center gap-4 text-base text-fg-subtle">
          {sources.loading ? (
            <span className="flex items-center gap-2">
              <Spinner /> {t("Looking for sources")}
            </span>
          ) : (
            <>
              <Icon name={kind} size={56} className="text-fg-faint" />
              {kind === "window" ? t("No window to record. Open one, then come back here.") : t("No display found.")}
            </>
          )}
        </div>
      )}

      <div className="flex max-w-full shrink-0 items-center gap-1 rounded-full bg-panel p-2.5 ring-1 ring-fg/10 ring-inset">
        <Extras sound={sound} webcam={webcam} settings={settings} displays={kind === "display" ? sources.sources?.displays.length ?? 0 : 0} canDraw={!sources.sources?.asked} disabled={!idle} />
        {recorder.status === "counting" ? (
          <Button size="lg" icon="close" className="ml-1 h-14 min-w-40 rounded-full! px-7" onClick={recorder.cancel}>
            {t("Cancel")}
          </Button>
        ) : (
          <Button
            variant="record"
            size="lg"
            icon="record"
            className="ml-1 h-14 min-w-40 rounded-full! px-7 font-bold"
            busy={recorder.status === "starting"}
            disabled={card === null || !idle}
            onClick={() => {
              if (source) recorder.start(source, sound.sources, webcam.webcam?.id ?? null);
            }}
          >
            {t("Record")}
          </Button>
        )}
      </div>
    </div>
  );
}

/** Two tabs of the same width: the gap between them is on the window's axis, under the navigation's. */
function KindTabs({ kind, onChange, disabled }: { kind: Kind; onChange: (kind: Kind) => void; disabled: boolean }) {
  return (
    <div role="radiogroup" aria-label={t("Source type")} className="grid shrink-0 grid-cols-2 gap-1 rounded-full bg-panel p-1">
      {kinds.map(({ value, label, icon }) => (
        <motion.button
          key={value}
          type="button"
          role="radio"
          aria-checked={value === kind}
          disabled={disabled}
          whileTap={{ scale: 0.95 }}
          transition={spring}
          onClick={() => {
            onChange(value);
          }}
          className={cn(
            "relative flex h-10 items-center justify-center gap-2.5 rounded-full px-6 text-sm font-semibold transition-colors duration-300",
            value === kind ? "text-fg" : "text-fg-subtle hover:text-fg",
          )}
        >
          {value === kind && (
            <motion.span layoutId="kind-selection" transition={spring} className="absolute inset-0 rounded-full bg-active" />
          )}
          <Icon name={icon} size={20} className="relative" />
          <span className="relative">{label}</span>
        </motion.button>
      ))}
    </div>
  );
}

type TileProps = {
  card: Card;
  icon: IconName;
  /** Places from the selected source: 0 is in the middle. */
  offset: number;
  /** `undefined` while it is being taken, `null` when it cannot be. */
  picture: string | null | undefined;
  disabled: boolean;
  onSelect: () => void;
};

function Tile({ card, icon, offset, picture, disabled, onSelect }: TileProps) {
  const active = offset === 0;
  const ratio = Math.min(3.6, Math.max(0.45, card.ratio));
  return (
    <motion.button
      type="button"
      aria-label={card.title}
      aria-current={active || undefined}
      tabIndex={Math.abs(offset) < SIDE ? 0 : -1}
      disabled={disabled}
      onClick={onSelect}
      initial={false}
      animate={{
        left: `${String(50 + offset * 50)}%`,
        scale: active ? 1 : 0.62,
        opacity: active ? 1 : Math.abs(offset) < SIDE ? 0.35 : 0,
      }}
      transition={spring}
      style={{ x: "-50%", y: "-50%", aspectRatio: ratio, height: `min(100cqh - 8px, 56cqw / ${String(ratio)})` }}
      className={cn(
        "absolute top-1/2 flex items-center justify-center rounded-card p-1.5 outline-offset-4 transition-shadow duration-300",
        active ? "z-10 ring-2 ring-accent" : "hover:ring-2 hover:ring-line-strong",
      )}
    >
      <span className="flex size-full items-center justify-center overflow-hidden rounded-[22px] bg-panel text-fg-faint">
        {picture ? (
          <img src={picture} alt="" draggable={false} className="size-full object-cover" />
        ) : picture === undefined ? (
          <Spinner size={22} />
        ) : (
          <Icon name={icon} size={64} />
        )}
      </span>
    </motion.button>
  );
}

function Arrow({ side, disabled, onClick }: { side: "left" | "right"; disabled: boolean; onClick: () => void }) {
  const label = side === "left" ? t("Previous") : t("Next");
  return (
    <button
      type="button"
      aria-label={label}
      title={label}
      disabled={disabled}
      onClick={onClick}
      className={cn(
        "absolute top-1/2 z-20 flex size-12 -translate-y-1/2 items-center justify-center rounded-full bg-raised text-fg shadow-card transition-colors hover:bg-active",
        side === "left" ? "left-6" : "right-6",
      )}
    >
      <Icon name={side === "left" ? "chevronLeft" : "chevronRight"} size={20} />
    </button>
  );
}

const countdowns = ["0", "3", "5", "10"] as const;
const seconds = (value: Settings["countdown"]) => (value === "0" ? t("Off") : t("{n} seconds", { n: value }));

type ExtrasProps = { sound: SoundChoice; webcam: WebcamChoice; settings: Settings; displays: number; canDraw: boolean; disabled: boolean };

/** What goes with the picture: sounds, webcam, countdown. */
function Extras({ sound, webcam: { webcams, webcam, setWebcam }, settings, displays, canDraw, disabled }: ExtrasProps) {
  const { system, setSystem, microphones, microphone, setMicrophone } = sound;
  const none = (found: number) => (found === 0 ? t("None found") : t("Off"));
  return (
    <div inert={disabled} className={cn("flex min-w-0 items-center transition-opacity", disabled && "opacity-50")}>
      {displays > 1 && (
        <button
          type="button"
          role="switch"
          aria-checked={settings.followPointer}
          aria-label={t("Follow the mouse")}
          title={t("Records the display where the mouse is, and goes with it from one to another.")}
          onClick={() => {
            settings.set("followPointer", !settings.followPointer);
          }}
          className={tool}
        >
          <ToolFace
            icon="follow"
            title={t("Follow the mouse")}
            detail={settings.followPointer ? t("All displays") : t("This display only")}
            on={settings.followPointer}
          />
        </button>
      )}
      {/* Wayland does not tell which keys are held. */}
      {canDraw && (
        <button
          type="button"
          role="switch"
          aria-checked={settings.drawing}
          aria-label={t("Draw")}
          title={t("Hold Ctrl and Alt and move the mouse to draw on the recording. It fades away by itself.")}
          onClick={() => {
            settings.set("drawing", !settings.drawing);
          }}
          className={tool}
        >
          <ToolFace icon="draw" title={t("Draw")} detail={settings.drawing ? t("Ctrl + Alt") : t("Off")} on={settings.drawing} />
        </button>
      )}
      <button
        type="button"
        role="switch"
        aria-checked={system}
        aria-label={t("Computer sound")}
        onClick={() => {
          setSystem(!system);
        }}
        className={tool}
      >
        <ToolFace icon="sound" title={t("Computer sound")} detail={system ? t("On") : t("Off")} on={system} />
      </button>
      <ToolMenu
        icon="microphone"
        title={t("Microphone")}
        detail={microphone?.name ?? none(microphones.length)}
        on={microphone !== null}
        items={[
          { label: t("No microphone"), icon: "close", onSelect: () => { setMicrophone(null); } },
          ...microphones.map((m) => ({ label: m.name, icon: "microphone" as const, onSelect: () => { setMicrophone(m.id); } })),
        ]}
      />
      <ToolMenu
        icon="webcam"
        title={t("Webcam")}
        detail={webcam?.name ?? none(webcams.length)}
        on={webcam !== null}
        items={[
          { label: t("No webcam"), icon: "close", onSelect: () => { setWebcam(null); } },
          ...webcams.map((w) => ({ label: w.name, icon: "webcam" as const, onSelect: () => { setWebcam(w.id); } })),
        ]}
      />
      <ToolMenu
        icon="timer"
        title={t("Countdown")}
        detail={seconds(settings.countdown)}
        on={settings.countdown !== "0"}
        items={countdowns.map((value) => ({
          label: seconds(value),
          icon: value === "0" ? "close" : "timer",
          onSelect: () => { settings.set("countdown", value); },
        }))}
      />
    </div>
  );
}

const tool = "flex min-w-0 items-center gap-3 rounded-full px-4 py-2 text-left transition-colors hover:bg-hover";

type Face = { icon: IconName; title: string; detail: string; on: boolean };

function ToolFace({ icon, title, detail, on, children }: Face & { children?: ReactNode }) {
  return (
    <>
      <Icon name={icon} size={25} className={cn("shrink-0 transition-colors", on ? "text-fg" : "text-fg-faint")} />
      <span className="flex max-w-36 min-w-0 flex-col max-xl:hidden">
        <span className={cn("truncate text-sm font-semibold", on ? "text-fg" : "text-fg-subtle")}>{title}</span>
        <span className="truncate text-2xs text-fg-subtle">{detail}</span>
      </span>
      {children}
    </>
  );
}

function ToolMenu({ items, ...face }: Face & { items: readonly MenuItem[] }) {
  return (
    <Menu label={face.title} items={items} className={tool}>
      <ToolFace {...face}>
        <Icon name="chevronDown" size={13} className="shrink-0 text-fg-faint" />
      </ToolFace>
    </Menu>
  );
}

/** While recording: the elapsed time, and Stop. */
function Recording({ recorder }: { recorder: RecorderState }) {
  const stopping = recorder.status === "stopping";
  return (
    <div className="flex h-full flex-col items-center justify-center gap-6 pb-12" aria-live="polite">
      <div className="flex items-center gap-2 text-base font-medium text-fg-muted">
        <span className={cn("size-3 rounded-full bg-record", recorder.paused ? "bg-fg-faint" : !stopping && "animate-pulse")} aria-hidden="true" />
        {stopping ? t("Finishing the recording") : recorder.paused ? t("Paused") : recorder.sourceLost ? t("The source was closed") : t("Recording")}
      </div>
      <div className="text-clock font-semibold text-fg tabular">{formatClock(recorder.elapsedMs)}</div>
      <div className="flex gap-3">
        <Button
          size="lg"
          icon={recorder.paused ? "play" : "pause"}
          className="min-w-40"
          disabled={stopping}
          onClick={() => {
            recorder.setPaused(!recorder.paused);
          }}
        >
          {recorder.paused ? t("Resume") : t("Pause")}
        </Button>
        <Button variant="record" size="lg" icon="stop" className="min-w-40" busy={stopping} onClick={recorder.stop}>
          {t("Stop recording")}
        </Button>
      </div>
      <p className="max-w-80 text-center text-xs text-fg-subtle">
        {recorder.microphoneLost && !stopping && (
          <span className="mb-2 block font-semibold text-danger">{t("The microphone is disconnected. Plug it back in to record your voice.")}</span>
        )}
        {recorder.webcamLost && !stopping && (
          <span className="mb-2 block font-semibold text-danger">{t("The webcam stopped. The screen is still being recorded.")}</span>
        )}
        {t("Closing the app also stops the recording and keeps it.")}
      </p>
    </div>
  );
}

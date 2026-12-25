import { useMemo, useState } from "react";

import type { CaptionBlock, CaptionSettings } from "../../ipc";
import { formatTime } from "../../lib/time";
import { Button, Callout, IconButton, Panel, ProgressBar, SegmentedControl, Select, Slider, Toggle } from "../../ui";
import type { MakingCaptions } from "./useCaptions";
import { currentLanguage, t } from "../../i18n";

type Props = {
  captions: CaptionSettings;
  /** Nothing was recorded but the picture. */
  silent: boolean;
  making: MakingCaptions;
  /** Of the recording. */
  timeMs: number;
  onChange: (captions: CaptionSettings) => void;
  /** Goes to a moment of the recording. */
  onSeek: (recordedMs: number) => void;
};

const spoken = [
  "ar", "ca", "cs", "da", "de", "el", "en", "es", "fi", "fr", "he", "hi", "hu", "id", "it", "ja", "ko",
  "nl", "no", "pl", "pt", "ro", "ru", "sk", "sv", "th", "tr", "uk", "vi", "zh",
] as const;
type Spoken = (typeof spoken)[number] | "auto";

const qualities = [
  { value: "fast", label: t("Fast") },
  { value: "precise", label: t("Precise") },
] as const;

/** What is said, written at the bottom of the video. */
export function CaptionPanel({ captions, silent, making, timeMs, onChange, onSeek }: Props) {
  const [again, setAgain] = useState(false);
  const { lines } = captions;
  const { state } = making;
  if (silent) {
    return (
      <Panel title={t("Subtitles")} className="h-full">
        <p className="text-xs text-fg-subtle">{t("This recording has no sound.")}</p>
      </Panel>
    );
  }
  if (state.kind === "running" || lines.length === 0 || again) {
    return (
      <Panel
        title={t("Subtitles")}
        className="h-full"
        action={
          lines.length > 0 && (
            <Button variant="ghost" size="sm" onClick={() => { setAgain(false); }}>
              {t("Done")}
            </Button>
          )
        }
      >
        <Make making={making} replaces={lines.length > 0} onStart={() => { setAgain(false); }} />
      </Panel>
    );
  }
  const set = (change: Partial<CaptionSettings>) => {
    onChange({ ...captions, ...change });
  };
  const current = lines.find((l) => l.startMs <= timeMs && timeMs < l.endMs)?.id;
  return (
    <Panel
      title={t("Subtitles")}
      className="h-full"
      action={<Toggle label={t("Show the subtitles")} checked={captions.show} onChange={(show) => { set({ show }); }} />}
    >
      <div className="flex flex-col gap-6">
        <Slider label={t("Size")} value={captions.size} min={25} max={100} step={5} display={`${Math.round((captions.size / 45) * 100).toString()}%`} onChange={(size) => { set({ size }); }} />
        <div className="flex items-center justify-between text-xs font-medium text-fg">
          {t("Light up the words as they are said")}
          <Toggle label={t("Light up the words as they are said")} checked={captions.follow} onChange={(follow) => { set({ follow }); }} />
        </div>
        <ol className="-mx-2 flex flex-col gap-1">
          {lines.map((line) => (
            <Line
              // Again from the start when the text changes elsewhere (undo).
              key={`${line.id} ${line.text}`}
              line={line}
              current={line.id === current}
              onSeek={onSeek}
              onText={(text) => {
                set({ lines: text === "" ? lines.filter((l) => l.id !== line.id) : lines.map((l) => (l.id === line.id ? { ...l, text } : l)) });
              }}
            />
          ))}
        </ol>
        <Button icon="refresh" onClick={() => { setAgain(true); }}>
          {t("Make them again")}
        </Button>
      </div>
    </Panel>
  );
}

type LineProps = {
  line: CaptionBlock;
  current: boolean;
  onSeek: (recordedMs: number) => void;
  /** An empty text removes the line. */
  onText: (text: string) => void;
};

function Line({ line, current, onSeek, onText }: LineProps) {
  const [text, setText] = useState(line.text);
  const commit = () => {
    const next = text.trim();
    if (next !== line.text) onText(next);
  };
  return (
    <li className="group flex items-start gap-1 [contain-intrinsic-size:auto_2.25rem] [content-visibility:auto]">
      <button
        type="button"
        onClick={() => { onSeek(line.startMs); }}
        aria-current={current ? "true" : undefined}
        className="w-11 shrink-0 rounded-md py-2 text-2xs leading-4 font-medium text-fg-subtle tabular transition-colors hover:bg-hover hover:text-fg aria-[current]:text-accent-text"
      >
        {formatTime(line.startMs)}
      </button>
      <textarea
        value={text}
        rows={1}
        maxLength={300}
        aria-label={t("Subtitle at {time}", { time: formatTime(line.startMs) })}
        onChange={(e) => { setText(e.target.value); }}
        onBlur={commit}
        onKeyDown={(e) => {
          if (e.key !== "Enter") return;
          e.preventDefault();
          e.currentTarget.blur();
        }}
        className="field-sizing-content min-w-0 resize-none py-2 flex-1 rounded-md bg-transparent px-2 text-xs font-medium text-fg transition-colors hover:bg-raised focus:bg-raised"
      />
      <span className="opacity-0 transition-opacity group-focus-within:opacity-100 group-hover:opacity-100">
        <IconButton size="sm" icon="trash" label={t("Delete this subtitle")} onClick={() => { onText(""); }} />
      </span>
    </li>
  );
}

function Make({ making, replaces, onStart }: { making: MakingCaptions; replaces: boolean; onStart: () => void }) {
  const { state, models, make, cancel } = making;
  const [quality, setQuality] = useState<"fast" | "precise">(() => (localStorage.getItem("captions-quality") === "fast" ? "fast" : "precise"));
  const [language, setLanguage] = useState<Spoken>(() => spoken.find((l) => l === localStorage.getItem("captions-language")) ?? "auto");
  const languages = useMemo(() => {
    const names = new Intl.DisplayNames([currentLanguage()], { type: "language" });
    const named = spoken.map((value) => {
      const name = names.of(value) ?? value;
      return { value, label: name.charAt(0).toLocaleUpperCase() + name.slice(1) };
    });
    named.sort((a, b) => a.label.localeCompare(b.label));
    return [{ value: "auto", label: t("Recognise it") } as const, ...named];
  }, []);
  if (state.kind === "running") {
    return (
      <div className="flex flex-col gap-3">
        <div className="flex justify-between text-xs font-medium text-fg tabular">
          <span>
            {state.cancelling
              ? t("Cancelling")
              : state.paused
                ? t("Paused while recording")
                : state.downloading
                  ? t("Downloading, only this time")
                  : t("Listening")}
          </span>
          {!state.cancelling && <span className="text-fg-subtle">{`${state.percent.toString()}%`}</span>}
        </div>
        <ProgressBar label={t("Subtitles")} value={state.percent} />
        <Button disabled={state.cancelling} onClick={cancel}>
          {t("Cancel")}
        </Button>
      </div>
    );
  }
  const model = models.find((m) => m.precise === (quality === "precise"));
  return (
    <div className="flex flex-col gap-6">
      <Select
        label={t("Spoken language")}
        options={languages}
        value={language}
        onChange={(l) => {
          setLanguage(l);
          localStorage.setItem("captions-language", l);
        }}
      />
      <section aria-label={t("Quality")} className="flex flex-col gap-3">
        <h3 className="text-xs font-medium text-fg">{t("Quality")}</h3>
        <SegmentedControl
          label={t("Quality")}
          options={qualities}
          value={quality}
          onChange={(q) => {
            setQuality(q);
            localStorage.setItem("captions-quality", q);
          }}
        />
      </section>
      <div className="flex flex-col gap-3">
        <Button
          variant="primary"
          icon="captions"
          onClick={() => {
            make(quality === "precise", language === "auto" ? null : language);
            onStart();
          }}
        >
          {t("Make subtitles")}
        </Button>
        <p className="text-xs text-fg-subtle">
          {t("Everything stays on your computer.")}
          {model && !model.downloaded && ` ${t("The first time, {size} MB are downloaded.", { size: model.megabytes })}`}
          {replaces && ` ${t("The current subtitles are replaced.")}`}
        </p>
      </div>
      {state.kind === "failed" && <Callout tone="danger">{state.message}</Callout>}
    </div>
  );
}

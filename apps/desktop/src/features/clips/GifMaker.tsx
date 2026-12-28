import { convertFileSrc } from "@tauri-apps/api/core";
import { useRef, useState } from "react";

import { t } from "../../i18n";
import { call, commands } from "../../ipc";
import type { MediaItem } from "../../ipc/bindings";
import { formatClock } from "../../lib/time";
import { makeGif } from "./makeGif";

const lengths = [3, 5, 10];
const sizes = [
  { width: 360, label: t("Small") },
  { width: 480, label: t("Medium") },
  { width: 640, label: t("Large") },
];
const chip = "rounded-full bg-raised px-4 py-2 text-sm font-semibold text-fg-muted aria-pressed:bg-accent aria-pressed:text-white";

type Props = { item: MediaItem; onDone: () => void; onClose: () => void; onError: (e: unknown) => void };

/** Choose a few seconds of a clip and save them as a GIF. */
export function GifMaker({ item, onDone, onClose, onError }: Props) {
  const video = useRef<HTMLVideoElement>(null);
  const [start, setStart] = useState(0);
  const [duration, setDuration] = useState(0);
  const [seconds, setSeconds] = useState(5);
  const [width, setWidth] = useState(480);
  const [done, setDone] = useState<number | null>(null);
  const busy = done !== null;
  const url = convertFileSrc(item.path);

  const make = async () => {
    setDone(0);
    try {
      const bytes = await makeGif(url, start, seconds, width, setDone);
      await call(commands.saveGif(item.name, Array.from(bytes)));
      onDone();
    } catch (e) {
      onError(e);
      setDone(null);
    }
  };

  const end = Math.min(start + seconds, duration);
  const from = duration > 0 ? (start / duration) * 100 : 0;
  const part = duration > 0 ? ((end - start) / duration) * 100 : 0;

  return (
    <div role="dialog" aria-label={t("Make GIF")} className="fixed inset-0 z-[60] flex items-center justify-center bg-bg p-6">
      <div className="flex h-full w-full max-w-250 flex-col gap-4 rounded-card bg-panel p-5 ring-1 ring-fg/10">
        <header className="flex items-center justify-between gap-4">
          <div className="min-w-0">
            <h2 className="text-xl font-bold text-fg">{t("Make GIF")}</h2>
            <p className="truncate text-sm text-fg-muted">{item.name}</p>
          </div>
          <button type="button" className={chip} disabled={busy} onClick={onClose}>
            ✕ {t("Close")}
          </button>
        </header>
        <video
          ref={video}
          src={url}
          muted
          autoPlay
          className="min-h-0 flex-1 rounded-lg bg-black object-contain"
          onLoadedMetadata={(e) => {
            setDuration(e.currentTarget.duration);
          }}
          // Round and round the part chosen.
          onTimeUpdate={(e) => {
            if (e.currentTarget.currentTime >= start + seconds) e.currentTarget.currentTime = start;
          }}
          onEnded={(e) => {
            e.currentTarget.currentTime = start;
            void e.currentTarget.play();
          }}
        />
        <section className="flex flex-col gap-2">
          <Step number="1" title={t("Choose where the GIF starts")} detail={`${clock(start)} – ${clock(end)} / ${clock(duration)}`} />
          {/* The bright stretch is the part that becomes the GIF. */}
          <div className="h-2.5 overflow-hidden rounded-full bg-raised">
            <div className="h-full rounded-full bg-accent" style={{ marginLeft: `${from.toString()}%`, width: `${part.toString()}%` }} />
          </div>
          <input
            type="range"
            aria-label={t("Start")}
            min={0}
            max={Math.max(0, duration - 1)}
            step={0.1}
            value={start}
            disabled={busy}
            className="w-full accent-accent"
            onChange={(e) => {
              const value = Number(e.target.value);
              setStart(value);
              if (video.current) video.current.currentTime = value;
            }}
          />
        </section>
        <div className="flex flex-wrap items-end gap-x-8 gap-y-3">
          <section className="flex flex-col gap-2">
            <Step number="2" title={t("How long")} />
            <div className="flex gap-2">
              {lengths.map((n) => (
                <button key={n} type="button" className={chip} aria-pressed={seconds === n} disabled={busy} onClick={() => { setSeconds(n); }}>
                  {n} s
                </button>
              ))}
            </div>
          </section>
          <section className="flex flex-col gap-2">
            <Step number="3" title={t("Picture size")} />
            <div className="flex gap-2">
              {sizes.map((s) => (
                <button key={s.width} type="button" className={chip} aria-pressed={width === s.width} disabled={busy} onClick={() => { setWidth(s.width); }}>
                  {s.label}
                </button>
              ))}
            </div>
          </section>
          <button type="button" className="ml-auto min-w-40 rounded-full bg-accent px-8 py-3 text-base font-bold text-white disabled:opacity-80" disabled={busy} onClick={() => void make()}>
            {busy ? `${Math.round(done * 100).toString()}%` : t("Make GIF")}
          </button>
        </div>
        <p className="text-xs text-fg-muted">{t("GIFs have no sound. Small and short is best for Discord.")}</p>
      </div>
    </div>
  );
}

/** Seconds as `1:05`. */
function clock(seconds: number) {
  return formatClock(seconds * 1000);
}

function Step({ number, title, detail }: { number: string; title: string; detail?: string }) {
  return (
    <div className="flex items-center gap-2">
      <span className="flex size-6 items-center justify-center rounded-full bg-accent text-xs font-bold text-white">{number}</span>
      <span className="text-sm font-semibold text-fg">{title}</span>
      {detail && <span className="ml-auto text-sm text-fg-muted tabular">{detail}</span>}
    </div>
  );
}

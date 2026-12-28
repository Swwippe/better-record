import { convertFileSrc } from "@tauri-apps/api/core";
import { useCallback, useEffect, useState } from "react";

import { t } from "../../i18n";
import { call, commands } from "../../ipc";
import type { MediaItem } from "../../ipc/bindings";
import { formatClock } from "../../lib/time";
import { GifMaker } from "./GifMaker";

const filters = [
  { id: "all", label: t("All") },
  { id: "clips", label: t("Clips") },
  { id: "screenshots", label: t("Screenshots") },
  { id: "gifs", label: "GIFs" },
] as const;

type Props = { onEdit: (bundle: string) => void; onError: (e: unknown) => void };

/** Everything captured, as a grid to play, rename, delete and edit. */
export function ClipsView({ onEdit, onError }: Props) {
  const [items, setItems] = useState<MediaItem[] | null>(null);
  const [filter, setFilter] = useState<(typeof filters)[number]["id"]>("all");
  const [open, setOpen] = useState<MediaItem | null>(null);
  const [gif, setGif] = useState<MediaItem | null>(null);
  const [busy, setBusy] = useState<string | null>(null);

  const refresh = useCallback(() => {
    call(commands.listMedia()).then(setItems).catch(onError);
  }, [onError]);

  // Again on coming back to the window: a clip may have been saved meanwhile.
  useEffect(() => {
    refresh();
    window.addEventListener("focus", refresh);
    return () => {
      window.removeEventListener("focus", refresh);
    };
    // Once: `onError` is a new function on every draw.
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, []);

  const kind = (i: MediaItem) => (i.path.endsWith(".gif") ? "gifs" : i.screenshot ? "screenshots" : "clips");
  const shown = (items ?? []).filter((i) => filter === "all" || kind(i) === filter);

  return (
    <div className="flex h-full flex-col gap-4 px-8 pt-4 pb-6">
      <div className="flex items-center gap-2">
        <h1 className="mr-auto text-3xl font-bold text-fg">{t("Clips")}</h1>
        {filters.map(({ id, label }) => (
          <button
            key={id}
            type="button"
            aria-pressed={filter === id}
            onClick={() => {
              setFilter(id);
            }}
            className="rounded-full bg-panel px-4 py-2 text-sm font-semibold text-fg-muted aria-pressed:bg-accent aria-pressed:text-white"
          >
            {label}
          </button>
        ))}
      </div>
      {items !== null && shown.length === 0 && <p className="m-auto text-fg-muted">{t("Nothing captured yet")}</p>}
      <div className="grid min-h-0 flex-1 auto-rows-max grid-cols-[repeat(auto-fill,minmax(230px,1fr))] gap-4 overflow-y-auto">
        {shown.map((item) => (
          <Card
            key={item.path}
            item={item}
            busy={busy === item.path}
            onOpen={() => {
              setOpen(item);
            }}
            onChanged={refresh}
            onGif={() => {
              setGif(item);
            }}
            onError={onError}
            onEdit={() => {
              setBusy(item.path);
              call(commands.editMedia(item.path))
                .then(onEdit)
                .catch(onError)
                .finally(() => {
                  setBusy(null);
                });
            }}
          />
        ))}
      </div>
      {gif && (
        <GifMaker
          item={gif}
          onError={onError}
          onClose={() => {
            setGif(null);
          }}
          onDone={() => {
            setGif(null);
            setFilter("gifs");
            refresh();
          }}
        />
      )}
      {open && (
        <div
          role="dialog"
          aria-label={open.name}
          className="fixed inset-0 z-50 flex flex-col items-center justify-center gap-3 bg-black/90 p-8"
          onClick={() => {
            setOpen(null);
          }}
        >
          <div
            className="flex min-h-0 flex-1 items-center"
            onClick={(e) => {
              e.stopPropagation();
            }}
          >
            {open.screenshot ? (
              <img src={convertFileSrc(open.path)} alt={open.name} className="max-h-full max-w-full" />
            ) : (
              <video src={convertFileSrc(open.path)} controls autoPlay className="max-h-full max-w-full" />
            )}
          </div>
          <button type="button" className="rounded-full bg-accent px-5 py-2 text-sm font-semibold text-white">
            {t("Close")}
          </button>
        </div>
      )}
    </div>
  );
}

type CardProps = {
  item: MediaItem;
  busy: boolean;
  onOpen: () => void;
  onEdit: () => void;
  onGif: () => void;
  onChanged: () => void;
  onError: (e: unknown) => void;
};

const action = "rounded-md bg-panel px-2 py-1 text-xs font-semibold text-fg-muted hover:bg-hover hover:text-fg";

function Card({ item, busy, onOpen, onEdit, onGif, onChanged, onError }: CardProps) {
  const [length, setLength] = useState<number | null>(null);
  const [name, setName] = useState<string | null>(null);
  const [sure, setSure] = useState(false);

  return (
    <article className="group flex flex-col gap-2 rounded-card bg-panel p-2 ring-1 ring-fg/10 transition-transform hover:-translate-y-1">
      <button type="button" aria-label={item.name} onClick={onOpen} className="relative aspect-video overflow-hidden rounded-lg bg-black">
        {item.screenshot ? (
          <img src={convertFileSrc(item.path)} alt="" loading="lazy" className="size-full object-cover" />
        ) : (
          <video
            // A moment in, so that the picture is not a black first frame.
            src={`${convertFileSrc(item.path)}#t=1`}
            preload="metadata"
            muted
            className="size-full object-cover"
            onLoadedMetadata={(e) => {
              setLength(e.currentTarget.duration);
            }}
          />
        )}
        {length !== null && (
          <span className="absolute right-1.5 bottom-1.5 rounded bg-black/75 px-1.5 text-xs text-white">
            {formatClock(length * 1000)}
          </span>
        )}
      </button>
      {name === null ? (
        <p className="truncate text-sm font-semibold text-fg" title={item.name}>
          {item.name}
        </p>
      ) : (
        <input
          autoFocus
          value={name}
          aria-label={t("Rename")}
          className="rounded-md bg-raised px-2 py-0.5 text-sm text-fg"
          onChange={(e) => {
            setName(e.target.value);
          }}
          onBlur={() => {
            setName(null);
          }}
          onKeyDown={(e) => {
            if (e.key === "Escape") setName(null);
            if (e.key !== "Enter") return;
            call(commands.renameMedia(item.path, name)).then(onChanged).catch(onError);
            setName(null);
          }}
        />
      )}
      <p className="text-xs text-fg-muted">{new Date(item.modifiedMs ?? 0).toLocaleString()}</p>
      <div className="flex flex-wrap gap-1 opacity-0 group-focus-within:opacity-100 group-hover:opacity-100">
        <button
          type="button"
          className={action}
          onClick={() => {
            setName(item.name);
          }}
        >
          {t("Rename")}
        </button>
        <button
          type="button"
          className={action}
          onClick={() => {
            call(commands.revealInFolder(item.path)).catch(onError);
          }}
        >
          {t("Folder")}
        </button>
        {!item.screenshot && (
          <button type="button" className={action} onClick={onGif}>
            GIF
          </button>
        )}
        {!item.screenshot && (
          <button type="button" className={action} disabled={busy} onClick={onEdit}>
            {busy ? "…" : t("Edit")}
          </button>
        )}
        <button
          type="button"
          className={action}
          onMouseLeave={() => {
            setSure(false);
          }}
          onClick={() => {
            if (!sure) setSure(true);
            else call(commands.deleteMedia(item.path)).then(onChanged).catch(onError);
          }}
        >
          {sure ? t("Sure?") : t("Delete")}
        </button>
      </div>
    </article>
  );
}

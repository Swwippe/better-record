import { useEffect, useState } from "react";

import { call, commands } from "../../ipc";

type Thumbnail = { url: string | null; failed: boolean };

// Thumbnails are cached on disk by the app; this keeps them across renders
// and views for the session. Keyed by path and length (a recovered
// recording gets a new one).
const loaded = new Map<string, string>();

/** The thumbnail of the recording at `path`, as an image URL once ready. */
export function useThumbnail(path: string, durationMs: number, enabled = true): Thumbnail {
  const key = `${path}#${durationMs}`;
  const [state, setState] = useState<{ key: string; url: string | null; failed: boolean }>(() => ({
    key,
    url: loaded.get(key) ?? null,
    failed: false,
  }));

  useEffect(() => {
    if (!enabled || loaded.has(key)) return;
    let cancelled = false;
    call(commands.projectThumbnail(path))
      .then((url) => {
        loaded.set(key, url);
        if (!cancelled) setState({ key, url, failed: false });
      })
      .catch(() => {
        if (!cancelled) setState({ key, url: null, failed: true });
      });
    return () => {
      cancelled = true;
    };
  }, [key, path, enabled]);

  const current = state.key === key ? state : { url: loaded.get(key) ?? null, failed: false };
  return { url: current.url, failed: current.failed };
}

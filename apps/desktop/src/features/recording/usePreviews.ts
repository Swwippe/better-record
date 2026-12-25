import { useEffect, useState } from "react";

import { call, commands } from "../../ipc";

/** Width asked for the picture in the middle, and for its neighbours. */
const LARGE = 1120;
const SMALL = 480;
/** Pause between two pictures of the selected window. */
const EVERY_MS = 3000;

/** `null` when a source cannot be pictured. */
export type Previews = Readonly<Record<string, string | null>>;

const pause = (ms: number) => new Promise((done) => setTimeout(done, ms));

/**
 * Pictures of the selected source, then of its neighbours, one at a time. A
 * window is pictured again and again while the app is in use; a display only
 * when `fresh` changes, because the app must leave the picture for it.
 */
export function usePreviews(
  kind: "display" | "window",
  selected: string | null,
  neighbours: readonly string[],
  fresh: unknown,
  { enabled, withoutApp }: { enabled: boolean; withoutApp: boolean },
): Previews {
  const [previews, setPreviews] = useState<Previews>({});
  const around = JSON.stringify(neighbours);

  useEffect(() => {
    if (!enabled || selected === null) return;
    let live = true;
    const stopped = () => !live;
    const others = JSON.parse(around) as string[];
    const picture = async (id: string, width: number) => {
      const url = await call(commands.sourcePreview({ kind, id }, width, withoutApp)).catch(() => null);
      if (stopped()) return;
      // Only what is on screen stays in memory.
      setPreviews((old) => {
        const kept = [selected, ...others].flatMap((k) => (k in old ? [[k, old[k] ?? null] as const] : []));
        return { ...Object.fromEntries(kept), [id]: url };
      });
    };
    void (async () => {
      await picture(selected, LARGE);
      for (const id of others) {
        if (stopped()) return;
        await picture(id, SMALL);
      }
      while (kind === "window") {
        await pause(EVERY_MS);
        if (stopped()) return;
        if (document.hasFocus()) await picture(selected, LARGE);
      }
    })();
    return () => {
      live = false;
    };
  }, [kind, selected, around, fresh, enabled, withoutApp]);
  return previews;
}

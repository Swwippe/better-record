import { useEffect, useState } from "react";

import { call, commands, type SceneBackground } from "../../ipc";
import { toCss } from "./scenes";

/** Samples of the user's pictures, for the session. A picture never changes under its name. */
const samples = new Map<string, string>();

/** `background` in CSS. The user's own picture appears once its small copy is read. */
export function useBackgroundCss(project: string, background: SceneBackground): string {
  const path = background.kind === "image" ? background.path : null;
  const key = `${project}#${path ?? ""}`;
  const [, setLoaded] = useState<string | null>(null);
  useEffect(() => {
    if (path === null || samples.has(key)) return;
    let cancelled = false;
    call(commands.backgroundSample(project, path))
      .then((url) => {
        samples.set(key, url);
        if (!cancelled) setLoaded(key);
      })
      // The plain background stays; the preview says what is wrong.
      .catch(() => undefined);
    return () => {
      cancelled = true;
    };
  }, [project, path, key]);
  const sample = path === null ? undefined : samples.get(key);
  return sample === undefined ? toCss(background) : `url("${sample}") center / cover`;
}

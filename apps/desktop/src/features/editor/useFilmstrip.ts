import { useEffect, useState } from "react";

import { call, commands, type Filmstrip } from "../../ipc";

/**
 * Frames of the open project for the timeline, once ready; `null` until
 * then, or if they cannot be made (the timeline works without them).
 */
export function useFilmstrip(path: string | null): Filmstrip | null {
  const [state, setState] = useState<{ path: string; strip: Filmstrip } | null>(null);
  useEffect(() => {
    if (path === null) return;
    let cancelled = false;
    call(commands.projectFilmstrip())
      .then((strip) => {
        if (!cancelled) setState({ path, strip });
      })
      .catch(() => undefined);
    return () => {
      cancelled = true;
    };
  }, [path]);
  return state?.path === path ? state.strip : null;
}

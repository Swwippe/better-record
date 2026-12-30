import { useCallback, useEffect, useState } from "react";

import { call, commands, describe, events, useEvent } from "../../ipc";

export type UpdateState =
  | { kind: "unknown" }
  | { kind: "checking" }
  /** This is the last version. */
  | { kind: "none" }
  /** `atStart`: found by the look the app takes by itself. */
  | { kind: "available"; version: string; atStart: boolean }
  | { kind: "installing"; version: string; percent: number }
  | { kind: "failed"; message: string };

export type Updating = { state: UpdateState; check: () => void; install: () => void };

/** The app starts without waiting for the network. */
const AFTER_MS = 4000;

/** Looks for a new version when the app starts, if `automatic`, and when asked. */
export function useUpdate(automatic: boolean): Updating {
  const [state, setState] = useState<UpdateState>({ kind: "unknown" });

  const look = useCallback((quietly: boolean) => {
    if (!quietly) setState({ kind: "checking" });
    call(commands.checkUpdate())
      .then((found) => {
        setState(found ? { kind: "available", version: found.version, atStart: quietly } : { kind: "none" });
      })
      .catch((e: unknown) => {
        // Without a network, nobody asked.
        if (!quietly) setState({ kind: "failed", message: describe(e) });
      });
  }, []);
  useEffect(() => {
    if (!automatic || import.meta.env.DEV) return;
    const timer = setTimeout(look, AFTER_MS, true);
    return () => {
      clearTimeout(timer);
    };
  }, [automatic, look]);
  useEvent(events.updateProgress, (p) => {
    setState((s) => (s.kind === "installing" ? { ...s, percent: p.percent } : s));
  });

  const check = useCallback(() => {
    look(false);
  }, [look]);
  const install = useCallback(() => {
    setState((s) => (s.kind === "available" ? { kind: "installing", version: s.version, percent: 0 } : s));
    // The app closes at the end.
    call(commands.installUpdate()).catch((e: unknown) => {
      setState({ kind: "failed", message: describe(e) });
    });
  }, []);

  return { state, check, install };
}

import { useCallback, useState } from "react";

import { call, commands, describe, events, useEvent, type ExportFinished, type ExportOptions } from "../../ipc";
import { t } from "../../i18n";

export type ExportState =
  | { kind: "idle" }
  /** The dialog asking where to save is open. */
  | { kind: "choosing" }
  | { kind: "running"; percent: number; remainingMs: number | null; paused: boolean; cancelling: boolean }
  | { kind: "done"; path: string }
  | { kind: "failed"; message: string };

export type Exporting = {
  state: ExportState;
  start: (options: ExportOptions) => void;
  cancel: () => void;
};

/** The export under way or last finished. It outlives the editor. */
export function useExport(onFinished: (f: ExportFinished) => void): Exporting {
  const [state, setState] = useState<ExportState>({ kind: "idle" });

  useEvent(events.exportProgress, (p) => {
    setState((s) => ({ kind: "running", percent: p.percent, remainingMs: p.remainingMs, paused: p.paused, cancelling: s.kind === "running" && s.cancelling }));
  });
  useEvent(events.exportFinished, (f) => {
    setState(f.error ? { kind: "failed", message: f.error.message } : f.cancelled ? { kind: "idle" } : { kind: "done", path: f.path });
    onFinished(f);
  });

  const start = useCallback((options: ExportOptions) => {
    setState({ kind: "choosing" });
    call(commands.startExport(t("Export"), options))
      .then((started) => {
        // Progress may already have arrived.
        setState((s) =>
          s.kind !== "choosing" ? s : started ? { kind: "running", percent: 0, remainingMs: null, paused: false, cancelling: false } : { kind: "idle" },
        );
      })
      .catch((e: unknown) => {
        setState({ kind: "failed", message: describe(e) });
      });
  }, []);
  const cancel = useCallback(() => {
    setState((s) => (s.kind === "running" ? { ...s, cancelling: true } : s));
    void commands.cancelExport();
  }, []);

  return { state, start, cancel };
}

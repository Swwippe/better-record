import { useCallback, useEffect, useState } from "react";

import { call, commands, describe, events, useEvent, type CaptionBlock, type VoiceModel } from "../../ipc";
import { t, translated } from "../../i18n";

export type CaptionsState =
  | { kind: "idle" }
  | { kind: "running"; percent: number; downloading: boolean; paused: boolean; cancelling: boolean }
  | { kind: "failed"; message: string };

export type MakingCaptions = {
  state: CaptionsState;
  /** Empty until they are known. */
  models: readonly VoiceModel[];
  make: (precise: boolean, language: string | null) => void;
  cancel: () => void;
};

const waiting = { kind: "running", percent: 0, downloading: false, paused: false, cancelling: false } as const;

/** Writing down what is said in the open project; stops with the editor. */
export function useCaptions(project: string | null, onLines: (lines: CaptionBlock[]) => void): MakingCaptions {
  const [state, setState] = useState<CaptionsState>({ kind: "idle" });
  const [models, setModels] = useState<readonly VoiceModel[]>([]);

  const running = state.kind === "running";
  useEffect(() => {
    if (running) return;
    call(commands.voiceModels()).then(setModels).catch(() => undefined);
  }, [running]);
  useEffect(
    () => () => {
      void commands.cancelCaptions();
    },
    [project],
  );

  useEvent(events.captionsProgress, (p) => {
    setState((s) => (s.kind === "running" ? { ...p, kind: "running", cancelling: s.cancelling } : s));
  });
  useEvent(events.captionsFinished, (f) => {
    if (f.project !== project) return;
    if (f.error) setState({ kind: "failed", message: translated(f.error.message) });
    else if (f.lines?.length === 0) setState({ kind: "failed", message: t("Nobody speaks in this recording.") });
    else setState({ kind: "idle" });
    if (f.lines && f.lines.length > 0) onLines(f.lines);
  });

  const make = useCallback((precise: boolean, language: string | null) => {
    setState(waiting);
    call(commands.makeCaptions(precise, language)).catch((e: unknown) => {
      setState({ kind: "failed", message: describe(e) });
    });
  }, []);
  const cancel = useCallback(() => {
    setState((s) => (s.kind === "running" ? { ...s, cancelling: true } : s));
    void commands.cancelCaptions();
  }, []);

  return { state, models, make, cancel };
}

import { useCallback, useState } from "react";

import { call, commands, describe, events, useEvent, type ShareFinished, type ShareService } from "../../ipc";
import { t, translated } from "../../i18n";

export type ShareState =
  | { kind: "idle" }
  | { kind: "running"; service: ShareService; percent: number; signingIn: boolean; cancelling: boolean }
  | { kind: "done"; service: ShareService; link: string }
  | { kind: "failed"; message: string };

export type Sharing = {
  state: ShareState;
  /** Sends the last exported video. */
  start: (service: ShareService) => void;
  cancel: () => void;
  /** Forgets the last link: another video is on its way. */
  clear: () => void;
};

export const serviceNames: Record<ShareService, string> = { googleDrive: "Google Drive", dropbox: "Dropbox" };

/** The video being sent or last sent. It outlives the editor. */
export function useShare(onFinished: (f: ShareFinished) => void): Sharing {
  const [state, setState] = useState<ShareState>({ kind: "idle" });

  useEvent(events.shareProgress, (p) => {
    setState((s) => (s.kind === "running" ? { ...s, percent: p.percent, signingIn: p.signingIn } : s));
  });
  useEvent(events.shareFinished, (f) => {
    setState(
      f.error
        ? { kind: "failed", message: translated(f.error.message) }
        : f.link === null
          ? { kind: "idle" }
          : { kind: "done", service: f.service, link: f.link },
    );
    onFinished(f);
  });

  const start = useCallback((service: ShareService) => {
    setState({ kind: "running", service, percent: 0, signingIn: false, cancelling: false });
    call(commands.shareExport(service, t("The account is connected. You can close this page."))).catch((e: unknown) => {
      setState({ kind: "failed", message: describe(e) });
    });
  }, []);
  const cancel = useCallback(() => {
    setState((s) => (s.kind === "running" ? { ...s, cancelling: true } : s));
    void commands.cancelShare();
  }, []);
  const clear = useCallback(() => {
    setState((s) => (s.kind === "running" ? s : { kind: "idle" }));
  }, []);

  return { state, start, cancel, clear };
}

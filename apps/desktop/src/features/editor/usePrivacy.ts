import { useCallback, useEffect, useState } from "react";

import { translated } from "../../i18n";
import { call, commands, describe, events, useEvent, type PrivateItem } from "../../ipc";

export type PrivacyState =
  | { kind: "idle" }
  | { kind: "running"; percent: number; paused: boolean; cancelling: boolean }
  /** Proposed to the user, until they answer. */
  | { kind: "found"; items: readonly PrivateItem[] }
  | { kind: "failed"; message: string };

export type SearchingPrivacy = {
  state: PrivacyState;
  /** Downloaded the first time, in megabytes; 0 for nothing. */
  download: number;
  search: () => void;
  cancel: () => void;
  close: () => void;
};

/** Looking for private information in the open project; stops with the editor. */
export function usePrivacy(project: string | null): SearchingPrivacy {
  const [state, setState] = useState<PrivacyState>({ kind: "idle" });
  const [download, setDownload] = useState(0);

  useEffect(() => {
    commands.privateDownload().then(setDownload).catch(() => undefined);
  }, []);
  useEffect(
    () => () => {
      void commands.cancelFindPrivate();
      setState({ kind: "idle" });
    },
    [project],
  );

  useEvent(events.privacyProgress, (p) => {
    setState((s) => (s.kind === "running" ? { ...s, ...p } : s));
  });
  useEvent(events.privacyFinished, (f) => {
    if (f.project !== project) return;
    if (f.error) setState({ kind: "failed", message: translated(f.error.message) });
    else setState(f.found ? { kind: "found", items: f.found } : { kind: "idle" });
  });

  const search = useCallback(() => {
    setState({ kind: "running", percent: 0, paused: false, cancelling: false });
    call(commands.findPrivate()).catch((e: unknown) => {
      setState({ kind: "failed", message: describe(e) });
    });
  }, []);
  const cancel = useCallback(() => {
    setState((s) => (s.kind === "running" ? { ...s, cancelling: true } : s));
    void commands.cancelFindPrivate();
  }, []);
  const close = useCallback(() => {
    setState({ kind: "idle" });
  }, []);

  return { state, download, search, cancel, close };
}

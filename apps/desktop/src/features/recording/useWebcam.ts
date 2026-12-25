import { useCallback, useEffect, useState } from "react";

import { call, commands, type WebcamSource } from "../../ipc";

const WEBCAM = "record-webcam";

export type WebcamChoice = {
  webcams: readonly WebcamSource[];
  /** The webcam to record, among those plugged in. */
  webcam: WebcamSource | null;
  setWebcam: (id: string | null) => void;
  refresh: () => void;
};

/** Which webcam to record, remembered on this computer. None at first. */
export function useWebcam(): WebcamChoice {
  const [id, setId] = useState(() => localStorage.getItem(WEBCAM));
  const [webcams, setWebcams] = useState<WebcamSource[]>([]);
  const refresh = useCallback(() => {
    call(commands.listWebcams())
      .then(setWebcams)
      .catch(() => {
        setWebcams([]);
      });
  }, []);
  useEffect(refresh, [refresh]);
  const setWebcam = useCallback((next: string | null) => {
    if (next === null) localStorage.removeItem(WEBCAM);
    else localStorage.setItem(WEBCAM, next);
    setId(next);
  }, []);
  return { webcams, webcam: webcams.find((w) => w.id === id) ?? null, setWebcam, refresh };
}

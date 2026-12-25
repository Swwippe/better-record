import { useCallback, useEffect, useState } from "react";

import { call, commands, type MicrophoneSource, type SoundSources } from "../../ipc";

const SYSTEM = "record-system-sound";
const MICROPHONE = "record-microphone";

export type SoundChoice = {
  system: boolean;
  setSystem: (on: boolean) => void;
  microphones: readonly MicrophoneSource[];
  /** The microphone to record, among those plugged in. */
  microphone: MicrophoneSource | null;
  setMicrophone: (id: string | null) => void;
  refresh: () => void;
  sources: SoundSources;
};

/** Which sounds to record, remembered on this computer. */
export function useSound(): SoundChoice {
  const [system, setSystemState] = useState(() => localStorage.getItem(SYSTEM) !== "off");
  const [id, setId] = useState(() => localStorage.getItem(MICROPHONE));
  const [microphones, setMicrophones] = useState<MicrophoneSource[]>([]);

  const refresh = useCallback(() => {
    call(commands.listMicrophones())
      .then(setMicrophones)
      .catch(() => {
        setMicrophones([]);
      });
  }, []);
  useEffect(refresh, [refresh]);

  const setSystem = useCallback((on: boolean) => {
    localStorage.setItem(SYSTEM, on ? "on" : "off");
    setSystemState(on);
  }, []);
  const setMicrophone = useCallback((next: string | null) => {
    if (next === null) localStorage.removeItem(MICROPHONE);
    else localStorage.setItem(MICROPHONE, next);
    setId(next);
  }, []);

  const microphone = microphones.find((m) => m.id === id) ?? null;
  return {
    system,
    setSystem,
    microphones,
    microphone,
    setMicrophone,
    refresh,
    sources: { system, microphone: microphone ? { kind: "device", id: microphone.id } : { kind: "none" } },
  };
}

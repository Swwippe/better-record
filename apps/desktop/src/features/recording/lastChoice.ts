import { call, commands, type SoundSources, type SourceRef } from "../../ipc";

export type Choice = { source: SourceRef; sound: SoundSources; webcam: string | null };

let last: Choice | null = null;

/** What the recording page shows, for the shortcut to record the same. */
export function rememberChoice(choice: Choice) {
  last = choice;
}

/** The last choice if it is still there, otherwise the main display. `null` without a display. */
export async function currentChoice(): Promise<Choice | null> {
  const sources = await call(commands.listSources());
  const { source, sound, webcam } = last ?? { source: null, ...(await saved()) };
  if (sources.asked) return { source: source?.kind === "asked" ? source : { kind: "asked", window: false }, sound, webcam };
  if (source?.kind === "asked") return null;
  const among = source?.kind === "window" ? sources.windows : sources.displays;
  if (source && among.some((s) => s.id === source.id)) return { source, sound, webcam };
  const display = sources.displays[0];
  return display ? { source: { kind: "display", id: display.id }, sound, webcam } : null;
}

/** The sounds and the webcam chosen before the app was closed. */
async function saved(): Promise<Pick<Choice, "sound" | "webcam">> {
  const [microphones, webcams] = await Promise.all([call(commands.listMicrophones()), call(commands.listWebcams())]);
  const microphone = microphones.find((m) => m.id === localStorage.getItem("record-microphone"));
  return {
    sound: {
      system: localStorage.getItem("record-system-sound") !== "off",
      microphone: microphone ? { kind: "device", id: microphone.id } : { kind: "none" },
    },
    webcam: webcams.find((w) => w.id === localStorage.getItem("record-webcam"))?.id ?? null,
  };
}

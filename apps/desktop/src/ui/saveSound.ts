/** The noise made when a clip or a screenshot is saved. */
export const sounds = ["off", "airhorn", "tada", "boing", "coin", "custom"] as const;
export type SaveSound = (typeof sounds)[number];

const CHOICE = "saveSound";
const FILE = "saveSoundFile";
/** The web view keeps about 5 MB in all. */
export const MAX_FILE = 1_500_000;

export const chosenSound = (): SaveSound => sounds.find((s) => s === localStorage.getItem(CHOICE)) ?? "off";
export const chooseSound = (sound: SaveSound) => {
  localStorage.setItem(CHOICE, sound);
};

/** Keeps the user's own file; false when it is too big or cannot be kept. */
export async function keepFile(file: File): Promise<boolean> {
  if (file.size > MAX_FILE) return false;
  const bytes = new Uint8Array(await file.arrayBuffer());
  let text = "";
  for (const byte of bytes) text += String.fromCharCode(byte);
  try {
    // Refuses what is not a sound.
    await new AudioContext().decodeAudioData(bytes.buffer.slice(0));
    localStorage.setItem(FILE, btoa(text));
  } catch {
    return false;
  }
  return true;
}

/** One note, gliding from one pitch to another. */
function note(audio: AudioContext, type: OscillatorType, from: number, to: number, start: number, length: number) {
  const tone = audio.createOscillator();
  const volume = audio.createGain();
  const at = audio.currentTime + start;
  tone.type = type;
  tone.frequency.setValueAtTime(from, at);
  tone.frequency.exponentialRampToValueAtTime(to, at + length);
  volume.gain.setValueAtTime(0.18, at);
  volume.gain.setValueAtTime(0.18, at + length * 0.8);
  volume.gain.exponentialRampToValueAtTime(0.001, at + length);
  tone.connect(volume).connect(audio.destination);
  tone.start(at);
  tone.stop(at + length);
}

export async function playSound(sound = chosenSound()): Promise<void> {
  if (sound === "off") return;
  const audio = new AudioContext();
  if (sound === "custom") {
    const saved = localStorage.getItem(FILE);
    if (!saved) return;
    const bytes = Uint8Array.from(atob(saved), (c) => c.charCodeAt(0));
    const source = audio.createBufferSource();
    source.buffer = await audio.decodeAudioData(bytes.buffer);
    source.connect(audio.destination);
    // The pop-up closes after five seconds.
    source.start(0, 0, 4.5);
  } else if (sound === "airhorn") {
    for (const [start, length] of [[0, 0.16], [0.22, 0.16], [0.44, 0.8]] as const)
      for (const pitch of [466, 470, 587]) note(audio, "sawtooth", pitch, pitch * 0.98, start, length);
  } else if (sound === "tada") {
    note(audio, "triangle", 523, 523, 0, 0.15);
    for (const pitch of [659, 784, 1047]) note(audio, "triangle", pitch, pitch, 0.18, 0.7);
  } else if (sound === "boing") {
    note(audio, "sine", 120, 600, 0, 0.18);
    note(audio, "sine", 600, 180, 0.18, 0.45);
  } else {
    note(audio, "square", 988, 988, 0, 0.08);
    note(audio, "square", 1319, 1319, 0.08, 0.4);
  }
}

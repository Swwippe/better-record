import { useCallback, useState } from "react";

import type { ExportFrameRate, ExportResolution } from "../../ipc";
import { seasonKey, seasonNow, type Season } from "./seasons";

/** The New Year theme is gone from 2 January 2027. */
export function newYearOpen(now = new Date()) {
  return now < new Date(2027, 0, 2);
}

export type Values = {
  animations: boolean;
  /** Seconds counted down before a recording starts. */
  countdown: "0" | "3" | "5" | "10";
  /** Minutes of each recording also saved as a replay clip; "0" for none. */
  replay: "0" | "2" | "4" | "5" | "10";
  /** Images recorded per second. */
  recordingRate: ExportFrameRate;
  /** The colours, and what trails the mouse. */
  theme: "red" | "blue" | "green" | "yellow" | "black" | "pink" | "newyear" | Season;
  /** The app shows on the Discord profile. */
  discord: boolean;
  /** The app leaves the screen while it records. */
  minimize: boolean;
  /** With several displays, the recording goes to the one where the pointer is. */
  followPointer: boolean;
  /** The mouse draws on the recording while Ctrl and Alt are held. */
  drawing: boolean;
  /** Look for a new version of the app when it starts. */
  updates: boolean;
  automaticZooms: boolean;
  /** Open the editor when a recording ends. */
  openEditor: boolean;
  exportResolution: ExportResolution;
  exportRate: ExportFrameRate;
  /** The tutorial was seen, or skipped. */
  toured: boolean;
};

const defaults: Values = {
  animations: true,
  countdown: "3",
  replay: "0",
  recordingRate: "fps60",
  theme: "red",
  discord: true,
  minimize: true,
  followPointer: false,
  drawing: false,
  updates: true,
  automaticZooms: true,
  openEditor: true,
  exportResolution: "hd",
  exportRate: "fps60",
  toured: false,
};

/** What each setting may be; anything else saved is ignored. */
const allowed: { readonly [K in keyof Values]: readonly Values[K][] } = {
  animations: [true, false],
  countdown: ["0", "3", "5", "10"],
  replay: ["0", "2", "4", "5", "10"],
  recordingRate: ["fps30", "fps60"],
  theme: [
    "red",
    "blue",
    "green",
    "yellow",
    "black",
    "pink",
    // Limited time: once over, a saved choice of it falls back to red.
    ...(newYearOpen() ? (["newyear"] as const) : []),
  ],
  discord: [true, false],
  minimize: [true, false],
  followPointer: [true, false],
  drawing: [true, false],
  updates: [true, false],
  automaticZooms: [true, false],
  openEditor: [true, false],
  exportResolution: ["hd", "uhd"],
  exportRate: ["fps30", "fps60"],
  toured: [true, false],
};

const text = (value: string | boolean) => (value === true ? "on" : value === false ? "off" : value);

function read<K extends keyof Values>(key: K, saved: string | null): Values[K] {
  // The countdown used to be on or off.
  const value = key === "countdown" && saved === "off" ? "0" : saved;
  return allowed[key].find((v) => text(v) === value) ?? defaults[key];
}

export function readSettings(get: (key: string) => string | null): Values {
  return {
    animations: read("animations", get("animations")),
    countdown: read("countdown", get("countdown")),
    replay: read("replay", get("replay")),
    recordingRate: read("recordingRate", get("recordingRate")),
    theme: read("theme", get("theme")),
    discord: read("discord", get("discord")),
    minimize: read("minimize", get("minimize")),
    followPointer: read("followPointer", get("followPointer")),
    drawing: read("drawing", get("drawing")),
    updates: read("updates", get("updates")),
    automaticZooms: read("automaticZooms", get("automaticZooms")),
    openEditor: read("openEditor", get("openEditor")),
    exportResolution: read("exportResolution", get("exportResolution")),
    exportRate: read("exportRate", get("exportRate")),
    toured: read("toured", get("toured")),
  };
}

export type Settings = Values & { set: <K extends keyof Values>(key: K, value: Values[K]) => void };

/** Preferences of this computer, kept by the web view. */
export function useSettings(): Settings {
  const [values, setValues] = useState(() => readSettings((key) => localStorage.getItem(key)));
  // The season's theme that was turned down for another, if any.
  const [skipped, setSkipped] = useState(() => localStorage.getItem("seasonSkipped"));
  const season = seasonNow();
  const set = useCallback(<K extends keyof Values>(key: K, value: Values[K]) => {
    if (key === "theme") {
      const now = seasonNow();
      // A season's theme is never saved: it only comes and goes.
      const next = now && value !== now ? seasonKey(now) : null;
      if (next) localStorage.setItem("seasonSkipped", next);
      else localStorage.removeItem("seasonSkipped");
      setSkipped(next);
      if (value === now) return;
    }
    localStorage.setItem(key, text(value));
    setValues((v) => ({ ...v, [key]: value }));
  }, []);
  const theme = season && skipped !== seasonKey(season) ? season : values.theme;
  return { ...values, theme, set };
}

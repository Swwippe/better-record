import { useCallback, useEffect, useRef, useState } from "react";

import {
  call,
  commands,
  describe,
  events,
  useEvent,
  type Appearance,
  type BlurBlock,
  type CaptionSettings,
  type ClipBlock,
  type ProjectInfo,
  type SoundSettings,
  type WebcamSettings,
  type ZoomBlock,
} from "../../ipc";
import { emptyHistory, record, redo, undo, type History } from "../../lib/history";
import { takeStyle, withStyle } from "../../lib/style";
import { t, translated } from "../../i18n";

/** What the editor changes, and undo brings back. */
type Edit = Pick<ProjectInfo, "appearance" | "zooms" | "clips" | "sound" | "blurs" | "webcam" | "captions">;
type Open = { project: ProjectInfo; history: History<Edit> };

const editOf = ({ appearance, zooms, clips, sound, blurs, webcam, captions }: Edit): Edit => ({
  appearance,
  zooms,
  clips,
  sound,
  blurs,
  webcam,
  captions,
});

/** Two changes of the same kind in a row are one step to undo. */
function kindOf(change: Partial<Edit>, before: Edit): string {
  const settings = (a: object, b: object) => {
    const old = new Map(Object.entries(b));
    return Object.entries(a).filter(([k, v]) => old.get(k) !== v).map(([k]) => k);
  };
  return [
    ...(change.appearance ? settings(change.appearance, before.appearance) : []),
    ...(change.sound ? settings(change.sound, before.sound) : []),
    ...(change.webcam ? settings(change.webcam, before.webcam) : []),
    ...(change.captions ? settings(change.captions, before.captions).map((k) => `captions ${k}`) : []),
    ...(change.zooms ? [`zooms ${change.zooms.length.toString()}`] : []),
    ...(change.blurs ? [`blurs ${change.blurs.length.toString()}`] : []),
    ...(change.clips ? [`clips ${change.clips.length.toString()}`] : []),
  ].join();
}

export type ProjectState = {
  project: ProjectInfo | null;
  /** The bundle being opened (or open). */
  path: string | null;
  opening: boolean;
  error: string | null;
  clearError: () => void;
  open: (path: string) => void;
  close: () => void;
  /** Changes the scene: drawn at once, saved by the app shortly after. */
  setAppearance: (appearance: Appearance) => void;
  /** Replaces the zooms (in time order): shown and saved like the scene. */
  setZooms: (zooms: ZoomBlock[]) => void;
  /** Makes zooms from the clicks again, keeping the user's own. */
  suggestZooms: () => void;
  setClips: (clips: ClipBlock[]) => void;
  setSound: (sound: SoundSettings) => void;
  setBlurs: (blurs: BlurBlock[]) => void;
  setWebcam: (webcam: WebcamSettings) => void;
  setCaptions: (captions: CaptionSettings) => void;
  /** `null` when there is nothing to undo or redo. */
  undo: (() => void) | null;
  redo: (() => void) | null;
};

/** The recording open in the editor. */
export function useProject(): ProjectState {
  const [state, setState] = useState<Open | null>(null);
  const [path, setPath] = useState<string | null>(null);
  const [opening, setOpening] = useState(false);
  const [error, setError] = useState<string | null>(null);

  const open = useCallback((target: string) => {
    setPath(target);
    setState(null);
    setOpening(true);
    setError(null);
    call(commands.openProject(target))
      .then((project) => {
        const style = takeStyle(target);
        if (!style) {
          setState({ project, history: emptyHistory });
          return;
        }
        // Undo gives the usual look back.
        const appearance = withStyle(project.appearance, style);
        setState({
          project: { ...project, appearance },
          history: record(emptyHistory, editOf(project), "style", performance.now()),
        });
        return call(commands.setAppearance(appearance));
      })
      .catch((e: unknown) => {
        setError(describe(e));
      })
      .finally(() => {
        setOpening(false);
      });
  }, []);

  // While a slider is dragged, at most one update per animation frame.
  const pending = useRef<Partial<Edit>>({});
  const frame = useRef(0);
  const send = useCallback(() => {
    cancelAnimationFrame(frame.current);
    frame.current = 0;
    const { appearance, zooms, clips, sound, blurs, webcam, captions } = pending.current;
    pending.current = {};
    const failed = (e: unknown) => {
      setError(describe(e));
    };
    if (appearance) call(commands.setAppearance(appearance)).catch(failed);
    if (zooms) call(commands.setZooms(zooms)).catch(failed);
    if (clips) call(commands.setClips(clips)).catch(failed);
    if (sound) call(commands.setSound(sound)).catch(failed);
    if (blurs) call(commands.setBlurs(blurs)).catch(failed);
    if (webcam) call(commands.setWebcam(webcam)).catch(failed);
    if (captions) call(commands.setCaptions(captions)).catch(failed);
  }, []);
  const schedule = useCallback(
    (change: Partial<Edit>) => {
      pending.current = { ...pending.current, ...change };
      if (frame.current === 0) frame.current = requestAnimationFrame(send);
    },
    [send],
  );
  /** Shows a change and remembers what was before. */
  const show = useCallback((change: Partial<Edit>) => {
    const now = performance.now();
    setState(
      (s) =>
        s && {
          project: { ...s.project, ...change },
          history: record(s.history, editOf(s.project), kindOf(change, s.project), now),
        },
    );
  }, []);
  const change = useCallback(
    (c: Partial<Edit>) => {
      show(c);
      schedule(c);
    },
    [show, schedule],
  );
  const step = (move: typeof undo<Edit>) => {
    const next = state && move(state.history, editOf(state.project));
    if (!next) return null;
    return () => {
      setState({ project: { ...state.project, ...next.state }, history: next.history });
      schedule(next.state);
    };
  };
  const setAppearance = useCallback(
    (appearance: Appearance) => {
      change({ appearance });
    },
    [change],
  );
  const setZooms = useCallback(
    (zooms: ZoomBlock[]) => {
      change({ zooms });
    },
    [change],
  );
  const setClips = useCallback(
    (clips: ClipBlock[]) => {
      change({ clips });
    },
    [change],
  );
  const setSound = useCallback(
    (sound: SoundSettings) => {
      change({ sound });
    },
    [change],
  );
  const setBlurs = useCallback(
    (blurs: BlurBlock[]) => {
      change({ blurs });
    },
    [change],
  );
  const setWebcam = useCallback(
    (webcam: WebcamSettings) => {
      change({ webcam });
    },
    [change],
  );
  const setCaptions = useCallback(
    (captions: CaptionSettings) => {
      change({ captions });
    },
    [change],
  );
  const suggestZooms = useCallback(() => {
    send();
    call(commands.suggestZooms())
      .then((zooms) => {
        show({ zooms });
      })
      .catch((e: unknown) => {
        setError(describe(e));
      });
  }, [send, show]);
  useEffect(() => send, [send]);
  useEvent(events.saveFailed, (f) => {
    setError(t("The changes could not be saved: {reason}", { reason: translated(f.error.message) }));
  });

  const close = useCallback(() => {
    send();
    void commands.closeProject();
    setState(null);
    setPath(null);
    setError(null);
  }, [send]);

  const clearError = useCallback(() => {
    setError(null);
  }, []);

  return {
    project: state?.project ?? null,
    path,
    opening,
    error,
    clearError,
    open,
    close,
    setAppearance,
    setZooms,
    suggestZooms,
    setClips,
    setSound,
    setBlurs,
    setWebcam,
    setCaptions,
    undo: step(undo),
    redo: step(redo),
  };
}

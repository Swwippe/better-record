import { useCallback, useEffect, useRef, useState } from "react";

import { commands, events, useEvent, type PlayerState } from "../../ipc";

export type Player = {
  state: PlayerState;
  /** A preview problem to show outside the video (it keeps running). */
  fault: string | null;
  toggle: () => void;
  seek: (ms: number) => void;
  /** Pauses while the playhead is dragged, and resumes after if it was playing. */
  setScrubbing: (scrubbing: boolean) => void;
};

const initial: PlayerState = { timeMs: 0, durationMs: 0, playing: false };

/** Playback controls. The position comes from the render thread's events. */
export function usePlayer(): Player {
  const [state, setState] = useState<PlayerState>(initial);
  const [fault, setFault] = useState<string | null>(null);
  const resumeAfterScrub = useRef(false);
  // Seeks while dragging are sent at most once per animation frame.
  const pendingSeek = useRef<number | null>(null);
  const frame = useRef(0);

  useEffect(() => {
    void commands.playerState().then(setState);
    return () => {
      cancelAnimationFrame(frame.current);
    };
  }, []);

  useEvent(events.playerState, (s) => {
    setState(s);
    setFault(null);
  });
  useEvent(events.previewFault, (f) => {
    setFault(f.error.message);
  });

  const toggle = useCallback(() => {
    void (state.playing ? commands.playerPause() : commands.playerPlay());
  }, [state.playing]);

  const seek = useCallback((ms: number) => {
    // Shown at once; the render thread confirms with its own event.
    setState((s) => ({ ...s, timeMs: Math.round(ms) }));
    pendingSeek.current = ms;
    if (frame.current !== 0) return;
    frame.current = requestAnimationFrame(() => {
      frame.current = 0;
      const target = pendingSeek.current;
      pendingSeek.current = null;
      if (target !== null) void commands.playerSeek(target);
    });
  }, []);

  const setScrubbing = useCallback(
    (scrubbing: boolean) => {
      if (scrubbing) {
        resumeAfterScrub.current = state.playing;
        if (state.playing) void commands.playerPause();
      } else if (resumeAfterScrub.current) {
        resumeAfterScrub.current = false;
        void commands.playerPlay();
      }
    },
    [state.playing],
  );

  return { state, fault, toggle, seek, setScrubbing };
}

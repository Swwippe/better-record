import { useCallback, useEffect, useState } from "react";

import { call, commands, describe, events, useEvent, type RecordingFinished, type RecordingOptions, type SoundSources, type SourceRef } from "../../ipc";
import { t, translated } from "../../i18n";

export type RecorderStatus = "idle" | "counting" | "starting" | "recording" | "stopping";

export type RecorderState = {
  status: RecorderStatus;
  elapsedMs: number;
  paused: boolean;
  /** The source went away: the recording is ending on its own. */
  sourceLost: boolean;
  /** Unplugged: silence is recorded until it is back. */
  microphoneLost: boolean;
  /** It stopped: the rest is recorded without it. */
  webcamLost: boolean;
  error: string | null;
  clearError: () => void;
  start: (source: SourceRef, sound: SoundSources, webcam: string | null) => void;
  stop: () => void;
  setPaused: (paused: boolean) => void;
  /** Gives up during the countdown. */
  cancel: () => void;
};

/**
 * Recording state. The end of a recording is always reported by the
 * `recordingFinished` event, whether it was stopped here or ended on its own.
 */
export function useRecorder(onFinished: (finished: RecordingFinished) => void, options: RecordingOptions): RecorderState {
  const [status, setStatus] = useState<RecorderStatus>("idle");
  const [elapsedMs, setElapsedMs] = useState(0);
  const [paused, setPausedState] = useState(false);
  const [sourceLost, setSourceLost] = useState(false);
  const [microphoneLost, setMicrophoneLost] = useState(false);
  const [webcamLost, setWebcamLost] = useState(false);
  const [error, setError] = useState<string | null>(null);

  // A reload of the page during a recording picks it up again.
  useEffect(() => {
    void commands.isRecording().then((recording) => {
      if (recording) setStatus("recording");
    });
  }, []);

  useEvent(events.recordingProgress, (p) => {
    setElapsedMs(p.elapsedMs);
    setPausedState(p.paused);
    setSourceLost(p.sourceLost);
    setMicrophoneLost(p.microphoneLost);
    setWebcamLost(p.webcamLost);
  });

  useEvent(events.recordingFinished, (f) => {
    setStatus("idle");
    setElapsedMs(0);
    setPausedState(false);
    setSourceLost(false);
    setMicrophoneLost(false);
    setWebcamLost(false);
    if (f.error) setError(t("The recording ended early: {reason}", { reason: translated(f.error.message) }));
    onFinished(f);
  });

  const { countdown, frameRate, replayMinutes, minimize, followPointer, drawing, automaticZooms } = options;
  const start = useCallback((source: SourceRef, sound: SoundSources, webcam: string | null) => {
    setStatus(countdown > 0 ? "counting" : "starting");
    setError(null);
    call(commands.startRecording(source, sound, webcam, { countdown, frameRate, replayMinutes, minimize, followPointer, drawing, automaticZooms }, { pause: t("Pause"), resume: t("Resume"), stop: t("Stop recording") }))
      .then((started) => {
        setElapsedMs(0);
        // Nothing started: the countdown was cancelled.
        setStatus(started ? "recording" : "idle");
      })
      .catch((e: unknown) => {
        setError(describe(e));
        setStatus("idle");
      });
  }, [countdown, frameRate, replayMinutes, minimize, followPointer, drawing, automaticZooms]);

  const cancel = useCallback(() => {
    void commands.cancelCountdown();
  }, []);

  const stop = useCallback(() => {
    setStatus("stopping");
    call(commands.stopRecording()).catch((e: unknown) => {
      setError(describe(e));
      setStatus("idle");
    });
  }, []);

  const setPaused = useCallback((next: boolean) => {
    call(commands.setRecordingPaused(next))
      .then(() => {
        setPausedState(next);
      })
      .catch((e: unknown) => {
        setError(describe(e));
      });
  }, []);

  const clearError = useCallback(() => {
    setError(null);
  }, []);

  return { status, elapsedMs, paused, sourceLost, microphoneLost, webcamLost, error, clearError, start, stop, setPaused, cancel };
}

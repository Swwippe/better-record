/**
 * The typed bridge to the Rust side. `bindings.ts` is generated from the Rust
 * commands and events (`cargo test -p br-desktop bindings`); this module adds
 * error handling and a React hook for events.
 */
import { useEffect, useRef } from "react";

import type { AppError } from "./bindings";

export { commands, events } from "./bindings";
export type {
  AppError,
  Appearance,
  BlurBlock,
  PrivateItem,
  CaptionBlock,
  CaptionSettings,
  VoiceModel,
  ShareFinished,
  ShareService,
  SharingAccount,
  ClipBlock,
  DisplaySource,
  ExportFinished,
  ExportFrameRate,
  ExportOptions,
  ExportResolution,
  Filmstrip,
  Library,
  MicrophoneSource,
  PlayerState,
  ProjectInfo,
  ProjectStatus,
  ProjectSummary,
  RecordingFinished,
  RecordingOptions,
  RecordingProgress,
  SceneAssets,
  SceneBackground,
  SoundSettings,
  SoundSources,
  SourceKind,
  SourceRef,
  Sources,
  TimelineEvent,
  WebcamBlock,
  WebcamSettings,
  WebcamSource,
  WindowSource,
  ZoomBlock,
  ZoomLook,
} from "./bindings";
import { translated } from "../i18n";

type CommandResult<T> = { status: "ok"; data: T } | { status: "error"; error: AppError };

/** A command that failed with a typed `AppError`. */
export class CommandError extends Error {
  readonly code: string;

  constructor(error: AppError) {
    super(error.message);
    this.name = "CommandError";
    this.code = error.code;
  }
}

/** The command's value, or a thrown `CommandError`. */
export async function call<T>(result: Promise<CommandResult<T>>): Promise<T> {
  const r = await result;
  if (r.status === "error") throw new CommandError(r.error);
  return r.data;
}

/** A message for people, from anything thrown. */
export function describe(err: unknown): string {
  if (err instanceof Error) return err.message;
  if (typeof err === "object" && err !== null && "message" in err && typeof err.message === "string") {
    return translated(err.message);
  }
  return String(err);
}

type Listenable<T> = {
  listen: (cb: (event: { payload: T }) => void) => Promise<() => void>;
};

/** Calls `handler` for every event of `event` while mounted. */
export function useEvent<T>(event: Listenable<T>, handler: (payload: T) => void): void {
  const latest = useRef(handler);
  useEffect(() => {
    latest.current = handler;
  });
  useEffect(() => {
    let unlisten: (() => void) | null = null;
    let cancelled = false;
    void event
      .listen((e) => {
        latest.current(e.payload);
      })
      .then((stop) => {
        if (cancelled) stop();
        else unlisten = stop;
      });
    return () => {
      cancelled = true;
      unlisten?.();
    };
  }, [event]);
}

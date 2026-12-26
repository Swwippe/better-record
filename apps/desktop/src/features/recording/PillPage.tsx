import { useState } from "react";

import { t } from "../../i18n";
import { call, commands, events, useEvent } from "../../ipc";
import { formatClock } from "../../lib/time";
import { cn, Icon } from "../../ui";

/**
 * The page of the small window over a recording: its time, pause and stop.
 * It is drawn again only when the second changes, to leave the computer to
 * what is being recorded.
 */
export function PillPage() {
  const [seconds, setSeconds] = useState(0);
  const [paused, setPaused] = useState(false);
  const [stopping, setStopping] = useState(false);

  useEvent(events.recordingProgress, (p) => {
    setSeconds(Math.floor(p.elapsedMs / 1000));
    setPaused(p.paused);
  });

  const pause = () => {
    const next = !paused;
    call(commands.setRecordingPaused(next))
      .then(() => {
        setPaused(next);
      })
      .catch(() => {
        // It ended meanwhile: the window is about to close.
      });
  };
  const stop = () => {
    setStopping(true);
    // The window closes when it ends; what went wrong is said in the main one.
    call(commands.stopRecording()).catch(() => {
      setStopping(false);
    });
  };

  return (
    <div
      data-tauri-drag-region
      className="m-1.5 flex h-14 cursor-grab items-center gap-2 rounded-full bg-bg/90 pr-2 pl-5 ring-1 ring-fg/15 ring-inset select-none"
    >
      <span
        aria-hidden="true"
        className={cn("pointer-events-none size-3 shrink-0 rounded-full", paused || stopping ? "bg-fg-faint" : "bg-record")}
      />
      <span
        role="timer"
        aria-label={paused ? t("Paused") : t("Recording")}
        className={cn("pointer-events-none flex-1 pl-1 text-lg font-bold tabular", paused ? "text-fg-subtle" : "text-fg")}
      >
        {formatClock(seconds * 1000)}
      </span>
      <PillButton label={paused ? t("Resume") : t("Pause")} icon={paused ? "play" : "pause"} disabled={stopping} onClick={pause} />
      <PillButton label={t("Stop recording")} icon="stop" disabled={stopping} onClick={stop} record />
    </div>
  );
}

function PillButton(props: {
  label: string;
  icon: "play" | "pause" | "stop";
  disabled: boolean;
  onClick: () => void;
  record?: boolean;
}) {
  const { label, icon, disabled, onClick, record = false } = props;
  return (
    <button
      type="button"
      aria-label={label}
      title={label}
      disabled={disabled}
      onClick={onClick}
      className={cn(
        "flex size-10 shrink-0 cursor-pointer items-center justify-center rounded-full text-fg disabled:opacity-50",
        record ? "bg-record hover:bg-record-hover" : "bg-active hover:bg-line-strong",
      )}
    >
      <Icon name={icon} size={20} />
    </button>
  );
}

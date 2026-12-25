import type { TimelineEvent } from "../../ipc";
import { withKeys } from "../../lib/keys";
import { formatTime } from "../../lib/time";
import { cn, Icon, IconButton, Panel, Toggle } from "../../ui";
import { t } from "../../i18n";

/** An event at its place in the edited video, and in the recording. */
type ShownEvent = TimelineEvent & { recordedMs: number };

type Props = {
  events: readonly ShownEvent[];
  timeMs: number;
  onSeek: (ms: number) => void;
  showShortcuts: boolean;
  onShowShortcuts: (show: boolean) => void;
  /** The shortcuts left out of the video, by their time in the recording. */
  hidden: readonly number[];
  onHidden: (hidden: number[]) => void;
};

/** The recorded clicks and shortcuts; selecting one moves the playhead there. */
export function EventsPanel({ events, timeMs, onSeek, showShortcuts, onShowShortcuts, hidden, onHidden }: Props) {
  // The last event at or before the playhead.
  const current = events.reduce((found, e, i) => (e.timeMs <= timeMs ? i : found), -1);
  return (
    <Panel
      title={t("Events")}
      className="h-full"
      action={<span className="text-xs text-fg-subtle tabular">{events.length}</span>}
    >
      <div className="mb-5 flex items-center justify-between gap-4">
        <span className="flex flex-col gap-1">
          <span className="text-xs font-medium text-fg">{t("Show shortcuts in the video")}</span>
          <span className="text-xs text-fg-subtle">{withKeys(t("Ctrl+C and others appear when you press them."))}</span>
        </span>
        <Toggle label={t("Show shortcuts in the video")} checked={showShortcuts} onChange={onShowShortcuts} />
      </div>
      {events.length === 0 ? (
        <p className="text-xs text-fg-subtle">{t("No clicks or shortcuts were recorded.")}</p>
      ) : (
        <ol className="-mx-2 flex flex-col gap-0.5">
          {events.map((e, i) => {
            const isHidden = e.kind === "shortcut" && hidden.includes(e.recordedMs);
            return (
            <li key={`${e.timeMs}-${i}`} className="flex items-center gap-1">
              <button
                type="button"
                onClick={() => {
                  onSeek(e.timeMs);
                }}
                aria-current={i === current ? "true" : undefined}
                className={cn(
                  "flex min-w-0 flex-1 items-center gap-3 rounded-lg px-2.5 py-2 text-left text-xs font-medium transition-colors",
                  i === current ? "bg-accent-soft text-fg" : "text-fg-muted hover:bg-hover hover:text-fg",
                )}
              >
                <span className="flex size-7 shrink-0 items-center justify-center rounded-md bg-raised text-fg">
                  <Icon name={e.kind === "click" ? "click" : "keyboard"} size={18} />
                </span>
                <span className={cn("min-w-0 flex-1 truncate", isHidden && "text-fg-faint line-through")}>{e.label}</span>
                <span className="text-2xs text-fg-subtle tabular">{formatTime(e.timeMs)}</span>
              </button>
              {showShortcuts && e.kind === "shortcut" && (
                <IconButton
                  size="sm"
                  icon={isHidden ? "undo" : "hidden"}
                  label={isHidden ? t("Show in the video again") : t("Remove from the video")}
                  onClick={() => {
                    onHidden(isHidden ? hidden.filter((ms) => ms !== e.recordedMs) : [...hidden, e.recordedMs]);
                  }}
                />
              )}
            </li>
            );
          })}
        </ol>
      )}
    </Panel>
  );
}

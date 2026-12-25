import type { ClipBlock } from "../../ipc";
import { editedDuration, formatSpeed, placeClips, SPEEDS } from "../../lib/clips";
import { formatDuration, formatTime } from "../../lib/time";
import { Button, cn, Icon, Panel, SegmentedControl } from "../../ui";
import { t } from "../../i18n";

type Props = {
  clips: readonly ClipBlock[];
  recordingMs: number;
  selected: string | null;
  onSelect: (id: string | null) => void;
  onChange: (clips: ClipBlock[]) => void;
  /** Cuts at the playhead; `null` when it is at the end of a clip. */
  onSplit: (() => void) | null;
  /** `null` for the only clip. */
  onRemove: ((id: string) => void) | null;
};

const speeds = SPEEDS.map((s) => ({ value: s.toString(), label: formatSpeed(s) }));

/** The parts of the recording that are kept, and the speed of each. */
export function ClipPanel({ clips, recordingMs, selected, onSelect, onChange, onSplit, onRemove }: Props) {
  // With a single clip there is nothing to choose.
  const clip = clips.find((c) => c.id === selected) ?? (clips.length === 1 ? clips[0] : undefined);
  const whole = clips.length === 1 && clips[0]?.startMs === 0 && clips[0].endMs === recordingMs && clips[0].speed === 100;
  return (
    <Panel title={t("Cut")} className="h-full" action={<span className="text-xs text-fg-subtle tabular">{formatDuration(editedDuration(clips))}</span>}>
      <div className="flex flex-col gap-2.5">
        <Button variant="primary" icon="cut" disabled={onSplit === null} onClick={() => onSplit?.()}>
          {t("Split at playhead")}
        </Button>
        <p className="text-xs text-fg-subtle">{t("Split where a part begins and ends, then delete it. Drag the ends of a clip to shorten it.")}</p>
      </div>
      {clip ? (
        <section aria-label={t("Speed")} className="mt-6 flex flex-col gap-3">
          <h3 className="text-xs font-medium text-fg">{t("Speed")}</h3>
          <SegmentedControl
            label={t("Speed")}
            columns={3}
            options={speeds}
            value={clip.speed.toString()}
            onChange={(speed) => {
              onChange(clips.map((c) => (c.id === clip.id ? { ...c, speed: Number(speed) } : c)));
            }}
          />
          {clips.length > 1 && (
            <Button icon="trash" disabled={onRemove === null} onClick={() => onRemove?.(clip.id)}>
              {t("Delete clip")}
            </Button>
          )}
        </section>
      ) : (
        <p className="mt-6 text-xs text-fg-subtle">{t("Select a clip to change its speed.")}</p>
      )}
      {clips.length > 1 && (
        <ol className="-mx-2 mt-5 flex flex-col gap-0.5">
          {placeClips(clips).map(({ clip: c, start, length }) => (
            <li key={c.id}>
              <button
                type="button"
                aria-pressed={c.id === selected}
                onClick={() => { onSelect(c.id); }}
                className={cn(
                  "flex w-full items-center gap-3 rounded-lg px-2.5 py-2 text-left text-xs font-medium transition-colors",
                  c.id === selected ? "bg-accent-soft text-fg" : "text-fg-muted hover:bg-hover hover:text-fg",
                )}
              >
                <span className="flex size-7 shrink-0 items-center justify-center rounded-md bg-raised text-fg">
                  <Icon name="cut" size={18} />
                </span>
                <span className="flex-1 tabular">{formatTime(start)}</span>
                {c.speed !== 100 && <span className="text-accent-text">{formatSpeed(c.speed)}</span>}
                <span className="text-2xs text-fg-subtle tabular">{formatDuration(length)}</span>
              </button>
            </li>
          ))}
        </ol>
      )}
      {!whole && (
        <Button
          variant="ghost"
          size="sm"
          className="mt-5 self-start"
          onClick={() => {
            onSelect(null);
            onChange([{ id: crypto.randomUUID(), startMs: 0, endMs: recordingMs, speed: 100 }]);
          }}
        >
          {t("Restore the whole recording")}
        </Button>
      )}
    </Panel>
  );
}

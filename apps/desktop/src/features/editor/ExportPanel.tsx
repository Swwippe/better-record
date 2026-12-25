import { useEffect, useState } from "react";

import { call, commands, type ExportOptions, type SharingAccount } from "../../ipc";
import { formatDuration } from "../../lib/time";
import { Button, Callout, Panel, ProgressBar, SegmentedControl } from "../../ui";
import { ShareSection } from "./ShareSection";
import type { Exporting } from "./useExport";
import type { Sharing } from "./useShare";
import { t } from "../../i18n";

type Props = {
  exporting: Exporting;
  sharing: Sharing;
  /** The choices it opens with. */
  initial: ExportOptions;
  enabled: boolean;
  /** Nothing was recorded but the picture. */
  silent: boolean;
  onReveal: (path: string) => void;
};

const resolutions = [
  { value: "hd", label: "1080p" },
  { value: "uhd", label: "4K" },
] as const;
const rates = [
  { value: "fps30", label: t("30 fps") },
  { value: "fps60", label: t("60 fps") },
] as const;

/** Turns the recording into an MP4 file. */
export function ExportPanel({ exporting, sharing, initial, enabled, silent, onReveal }: Props) {
  const [options, setOptions] = useState<ExportOptions>(initial);
  const [accounts, setAccounts] = useState<readonly SharingAccount[]>([]);
  useEffect(() => {
    call(commands.sharingAccounts()).then(setAccounts).catch(() => undefined);
  }, []);
  const { state, start, cancel } = exporting;
  const running = state.kind === "running";
  const busy = running || state.kind === "choosing";
  return (
    <Panel title={t("Export")} className="h-full">
      <div className="flex flex-col gap-6">
        <section aria-label={t("Resolution")} className="flex flex-col gap-3">
          <h3 className="text-xs font-medium text-fg">{t("Resolution")}</h3>
          <SegmentedControl
            label={t("Resolution")}
            options={resolutions}
            value={options.resolution}
            disabled={busy}
            onChange={(resolution) => {
              setOptions({ ...options, resolution });
            }}
          />
        </section>
        <section aria-label={t("Frame rate")} className="flex flex-col gap-3">
          <h3 className="text-xs font-medium text-fg">{t("Frame rate")}</h3>
          <SegmentedControl
            label={t("Frame rate")}
            options={rates}
            value={options.frameRate}
            disabled={busy}
            onChange={(frameRate) => {
              setOptions({ ...options, frameRate });
            }}
          />
        </section>
        {running ? (
          <div className="flex flex-col gap-3">
            <div className="flex justify-between text-xs font-medium text-fg tabular">
              <span>{state.cancelling ? t("Cancelling") : `${state.percent.toString()}%`}</span>
              {!state.cancelling && (state.paused || state.remainingMs !== null) && (
                <span className="text-fg-subtle">
                  {state.paused ? t("Paused while recording") : t("{time} left", { time: formatDuration(state.remainingMs ?? 0) })}
                </span>
              )}
            </div>
            <ProgressBar label={t("Export")} value={state.percent} />
            <Button disabled={state.cancelling} onClick={cancel}>
              {t("Cancel")}
            </Button>
          </div>
        ) : (
          <div className="flex flex-col gap-3">
            <Button
              variant="primary"
              icon="export"
              busy={state.kind === "choosing"}
              disabled={!enabled}
              onClick={() => {
                start(options);
              }}
            >
              {t("Export MP4")}
            </Button>
            {silent && <p className="text-xs text-fg-subtle">{t("This recording has no sound.")}</p>}
          </div>
        )}
        {state.kind === "done" && (
          <div className="flex flex-col gap-3">
            <p className="text-xs font-medium break-words text-fg">{t("Saved as")} {state.path.split(/[\\/]/).pop()}</p>
            <Button
              icon="folder"
              onClick={() => {
                onReveal(state.path);
              }}
            >
              {t("Show in folder")}
            </Button>
          </div>
        )}
        {(state.kind === "done" || sharing.state.kind === "running") && (
          <ShareSection sharing={sharing} accounts={accounts} video={state.kind === "done" ? state.path : null} />
        )}
        {state.kind === "failed" && <Callout tone="danger">{state.message}</Callout>}
      </div>
    </Panel>
  );
}

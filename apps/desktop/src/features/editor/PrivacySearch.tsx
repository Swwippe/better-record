import { useState } from "react";

import { t } from "../../i18n";
import type { BlurBlock, PrivateItem } from "../../ipc";
import { formatTime } from "../../lib/time";
import { Button, Callout, ProgressBar, Toggle } from "../../ui";
import type { SearchingPrivacy } from "./usePrivacy";

const kinds: Record<PrivateItem["kind"], string> = {
  email: t("E-mail address"),
  phone: t("Phone number"),
  card: t("Bank card"),
  account: t("Bank account"),
  password: t("Password"),
  key: t("Secret key"),
};

type Props = {
  searching: SearchingPrivacy;
  /** From the recording's time to the edited video's. */
  shownAt: (recordedMs: number) => number;
  /** Goes to a moment of the recording. */
  onSeek: (recordedMs: number) => void;
  onBlur: (blurs: BlurBlock[]) => void;
};

/** Finds what should not be seen, and proposes to blur it. */
export function PrivacySearch({ searching, shownAt, onSeek, onBlur }: Props) {
  const { state, download, search, cancel, close } = searching;
  if (state.kind === "running") {
    return (
      <div className="flex flex-col gap-3" aria-live="polite">
        <div className="flex items-center justify-between text-xs">
          <span className="font-medium text-fg">
            {state.cancelling ? t("Cancelling") : state.paused ? t("Waiting for the end of the recording") : t("Reading the recording")}
          </span>
          {!state.cancelling && <span className="text-fg-subtle tabular">{`${state.percent.toString()}%`}</span>}
        </div>
        <ProgressBar label={t("Reading the recording")} value={state.percent} />
        <Button disabled={state.cancelling} onClick={cancel}>
          {t("Cancel")}
        </Button>
      </div>
    );
  }
  if (state.kind === "found" && state.items.length > 0) {
    return <Found items={state.items} shownAt={shownAt} onSeek={onSeek} onClose={close} onBlur={onBlur} />;
  }
  return (
    <div className="flex flex-col gap-2.5">
      {state.kind === "failed" && <Callout tone="danger">{state.message}</Callout>}
      <Button icon="search" onClick={search}>
        {t("Find private information")}
      </Button>
      <p className="text-xs text-fg-subtle">
        {state.kind === "found"
          ? t("Nothing was found. Have a look yourself before you share the video.")
          : t("Looks for e-mail addresses, phone and card numbers, and passwords. Nothing leaves this computer.")}
      </p>
      {download > 0 && (
        <p className="text-xs text-fg-subtle">
          {t("The first time, {n} MB are downloaded to read the text.", { n: download.toString() })}
        </p>
      )}
    </div>
  );
}

type FoundProps = Omit<Props, "searching"> & { items: readonly PrivateItem[]; onClose: () => void };

function Found({ items, shownAt, onSeek, onClose, onBlur }: FoundProps) {
  const [left, setLeft] = useState<ReadonlySet<number>>(new Set());
  const chosen = items.filter((_, i) => !left.has(i));
  return (
    <section aria-label={t("Private information")} className="flex flex-col gap-3">
      <h3 className="text-xs font-medium text-fg">{t("Private information")}</h3>
      <ul className="-mx-2 flex flex-col gap-0.5">
        {items.map((item, i) => {
          const first = item.blurs[0]?.startMs ?? 0;
          return (
            <li key={`${item.kind} ${item.text}`} className="flex items-center gap-2 rounded-lg pr-2.5 hover:bg-hover">
              <button
                type="button"
                title={item.text}
                onClick={() => {
                  // Where it is surely on the screen.
                  onSeek(((item.blurs[0]?.endMs ?? first) + first) / 2);
                }}
                className="flex min-w-0 flex-1 flex-col gap-0.5 px-2.5 py-2 text-left"
              >
                <span className="truncate text-xs font-medium text-fg">{item.text}</span>
                <span className="text-2xs text-fg-subtle tabular">{`${kinds[item.kind]}, ${formatTime(shownAt(first))}`}</span>
              </button>
              <Toggle
                label={t("Blur {what}", { what: item.text })}
                checked={!left.has(i)}
                onChange={(blur) => {
                  const next = new Set(left);
                  if (blur) next.delete(i);
                  else next.add(i);
                  setLeft(next);
                }}
              />
            </li>
          );
        })}
      </ul>
      <Button
        variant="primary"
        icon="blur"
        disabled={chosen.length === 0}
        onClick={() => {
          onBlur(chosen.flatMap((i) => i.blurs));
          onClose();
        }}
      >
        {t("Blur the selection ({n})", { n: chosen.length.toString() })}
      </Button>
      <Button onClick={onClose}>{t("Cancel")}</Button>
      <p className="text-xs text-fg-subtle">{t("Some may be missed: watch the video before you share it.")}</p>
    </section>
  );
}

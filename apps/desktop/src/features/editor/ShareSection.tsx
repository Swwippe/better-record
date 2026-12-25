import { useState } from "react";

import { call, commands, describe, type SharingAccount } from "../../ipc";
import { Button, Callout, ProgressBar } from "../../ui";
import { serviceNames, type Sharing } from "./useShare";
import { t } from "../../i18n";

/** Sends the exported video to the user's own account, and gives its link. */
export function ShareSection({
  sharing,
  accounts,
  video,
}: {
  sharing: Sharing;
  accounts: readonly SharingAccount[];
  /** The exported file, once there is one. */
  video: string | null;
}) {
  const { state, start, cancel } = sharing;
  const [copied, setCopied] = useState<string | null>(null);
  const [byHand, setByHand] = useState<"ready" | "open" | { error: string }>("ready");
  if (state.kind === "running") {
    return (
      <section aria-label={t("Share")} className="flex flex-col gap-3">
        <div className="flex justify-between text-xs font-medium text-fg tabular">
          <span>
            {state.cancelling
              ? t("Cancelling")
              : state.signingIn
                ? t("Connect your account in the browser")
                : t("Sending to {service}", { service: serviceNames[state.service] })}
          </span>
          {!state.cancelling && !state.signingIn && <span className="text-fg-subtle">{`${state.percent.toString()}%`}</span>}
        </div>
        <ProgressBar label={t("Share")} value={state.percent} />
        <Button disabled={state.cancelling} onClick={cancel}>
          {t("Cancel")}
        </Button>
      </section>
    );
  }
  if (state.kind === "done") {
    const { link } = state;
    return (
      <section aria-label={t("Share")} className="flex flex-col gap-3">
        <p className="rounded-md bg-raised px-3 py-2.5 text-xs font-medium break-all text-fg select-text">{link}</p>
        <Button
          variant="primary"
          icon={copied === link ? "check" : "link"}
          onClick={() => {
            void navigator.clipboard.writeText(link).then(() => {
              setCopied(link);
            });
          }}
        >
          {copied === link ? t("Link copied") : t("Copy the link")}
        </Button>
        <p className="text-xs text-fg-subtle">
          {t("Anyone with the link can watch. Delete the video in {service} to stop sharing it.", { service: serviceNames[state.service] })}
        </p>
      </section>
    );
  }
  return (
    <section aria-label={t("Share")} className="flex flex-col gap-2">
      <h3 className="mb-1 text-xs font-medium text-fg">{t("Share with a link")}</h3>
      {accounts.map(({ service }) => (
        <Button key={service} icon="link" onClick={() => { start(service); }}>
          {serviceNames[service]}
        </Button>
      ))}
      {video !== null && !accounts.some((a) => a.service === "googleDrive") && (
        <Button
          icon="link"
          onClick={() => {
            call(commands.openGoogleDrive(video))
              .then(() => {
                setByHand("open");
              })
              .catch((e: unknown) => {
                setByHand({ error: describe(e) });
              });
          }}
        >
          {serviceNames.googleDrive}
        </Button>
      )}
      {byHand === "open" ? (
        <Callout>{t("Drop the video into the Google Drive page, then right-click it there to get its link.")}</Callout>
      ) : (
        <p className="text-xs text-fg-subtle">{t("The video goes to your own account. Anyone with the link can watch.")}</p>
      )}
      {typeof byHand === "object" && <Callout tone="danger">{byHand.error}</Callout>}
      {state.kind === "failed" && <Callout tone="danger">{state.message}</Callout>}
    </section>
  );
}

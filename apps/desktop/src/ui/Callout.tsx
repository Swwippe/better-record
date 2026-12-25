import type { ReactNode } from "react";

import { cn } from "./cn";
import { Icon } from "./Icon";
import { IconButton } from "./IconButton";
import { t } from "../i18n";

type Props = {
  tone?: "danger" | "warning" | "neutral";
  children: ReactNode;
  onDismiss?: () => void;
};

const tones = {
  danger: "text-danger",
  warning: "text-warning",
  neutral: "text-fg-muted",
} as const;

/** An inline message in the flow of a panel (never over the preview). */
export function Callout({ tone = "neutral", children, onDismiss }: Props) {
  return (
    <div
      role={tone === "neutral" ? "status" : "alert"}
      className="flex items-start gap-2 rounded-lg bg-raised px-3 py-2.5 text-xs"
    >
      <Icon name="alert" size={17} className={cn("mt-px shrink-0", tones[tone])} />
      <div className="min-w-0 flex-1 break-words text-fg-muted">{children}</div>
      {onDismiss && <IconButton icon="close" label={t("Dismiss")} size="sm" className="-my-1 -mr-1" onClick={onDismiss} />}
    </div>
  );
}

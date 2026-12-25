import type { ReactNode } from "react";

import { cn } from "./cn";

type Props = {
  tone?: "neutral" | "warning";
  /** On top of an image: a dark translucent fill. */
  overlay?: boolean;
  children: ReactNode;
};

/** A small label: a duration, a status. */
export function Badge({ tone = "neutral", overlay = false, children }: Props) {
  return (
    <span
      className={cn(
        "inline-flex h-5 items-center rounded-sm px-1.5 text-2xs font-semibold tabular",
        overlay
          ? "bg-bg/80 text-fg"
          : tone === "warning"
            ? "bg-raised text-warning"
            : "bg-raised text-fg-muted",
      )}
    >
      {children}
    </span>
  );
}

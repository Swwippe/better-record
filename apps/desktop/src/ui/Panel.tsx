import type { ReactNode } from "react";

import { cn } from "./cn";

type Props = {
  title: string;
  action?: ReactNode;
  className?: string;
  children: ReactNode;
};

/** A raised, rounded side panel with a title. */
export function Panel({ title, action, className, children }: Props) {
  return (
    <section
      aria-label={title}
      className={cn("flex min-h-0 flex-col rounded-card bg-panel", className)}
    >
      <header className="flex h-14 shrink-0 items-center justify-between px-5">
        <h2 className="text-base font-semibold text-fg">{title}</h2>
        {action}
      </header>
      <div className="flex min-h-0 flex-1 flex-col overflow-y-auto px-5 pb-5">{children}</div>
    </section>
  );
}

/** A label and its value, in a panel. */
export function Field({ label, children }: { label: string; children: ReactNode }) {
  return (
    <div className="flex items-baseline justify-between gap-4 py-2 text-xs">
      <dt className="shrink-0 text-fg-subtle">{label}</dt>
      <dd className="min-w-0 truncate text-right text-fg tabular">{children}</dd>
    </div>
  );
}

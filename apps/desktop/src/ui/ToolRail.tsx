import { cn } from "./cn";
import { Icon, type IconName } from "./Icon";

type Tool<T extends string> = { value: T; label: string; icon: IconName };

type Props<T extends string> = {
  label: string;
  tools: readonly Tool<T>[];
  value: T;
  onChange: (value: T) => void;
};

/** A vertical column of icon tabs selecting the side panel. */
export function ToolRail<T extends string>({ label, tools, value, onChange }: Props<T>) {
  return (
    <div role="tablist" aria-label={label} aria-orientation="vertical" className="flex min-h-0 flex-col items-center gap-1.5 py-1">
      {tools.map((t) => {
        const selected = t.value === value;
        return (
          <button
            key={t.value}
            type="button"
            role="tab"
            aria-selected={selected}
            aria-label={t.label}
            title={t.label}
            onClick={() => {
              onChange(t.value);
            }}
            className={cn(
              // Closer together in a low window, rather than over the timeline.
              "flex size-10 min-h-7 items-center justify-center rounded-lg transition-colors",
              selected ? "bg-accent-soft text-accent-text" : "text-fg-muted hover:bg-panel hover:text-fg",
            )}
          >
            <Icon name={t.icon} size={25} />
          </button>
        );
      })}
    </div>
  );
}

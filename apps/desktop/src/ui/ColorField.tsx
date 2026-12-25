import { useState } from "react";

type Props = {
  label: string;
  /** `#RRGGBB`. */
  value: string;
  onChange: (value: string) => void;
};

/** A colour typed as hex. An incomplete value is kept while typing and dropped on blur. */
export function ColorField({ label, value, onChange }: Props) {
  const [draft, setDraft] = useState<string | null>(null);
  return (
    <label className="flex h-9 min-w-0 flex-1 items-center gap-1 rounded-md bg-raised px-1.5 focus-within:ring-1 focus-within:ring-accent-hover">
      <span className="size-4 shrink-0 rounded-sm ring-1 ring-fg/15" style={{ background: value }} />
      <input
        type="text"
        aria-label={label}
        title={label}
        spellCheck={false}
        maxLength={7}
        value={draft ?? value}
        onChange={(e) => {
          const text = e.target.value.trim();
          setDraft(text);
          const hex = text.startsWith("#") ? text : `#${text}`;
          if (/^#[0-9a-f]{6}$/i.test(hex)) onChange(hex.toUpperCase());
        }}
        onBlur={() => {
          setDraft(null);
        }}
        className="w-full min-w-0 bg-transparent text-2xs tabular text-fg outline-none"
      />
    </label>
  );
}

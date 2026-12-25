import { Icon } from "./Icon";

type Props<T extends string> = {
  label: string;
  options: readonly { value: T; label: string }[];
  value: T;
  onChange: (value: T) => void;
};

/** One choice in a long list, with its label above. */
export function Select<T extends string>({ label, options, value, onChange }: Props<T>) {
  return (
    <label className="flex flex-col gap-3 text-xs font-medium text-fg">
      {label}
      <span className="relative block">
      <select
        value={value}
        onChange={(e) => {
          const chosen = options.find((o) => o.value === e.target.value);
          if (chosen) onChange(chosen.value);
        }}
        className="h-9 w-full appearance-none rounded-md bg-raised pr-9 pl-3 text-xs font-semibold text-fg transition-colors hover:bg-hover"
      >
        {options.map((o) => (
          <option key={o.value} value={o.value} className="bg-raised">
            {o.label}
          </option>
        ))}
      </select>
      <span className="pointer-events-none absolute inset-y-0 right-3 flex items-center text-fg-muted">
        <Icon name="chevronDown" size={14} />
      </span>
      </span>
    </label>
  );
}

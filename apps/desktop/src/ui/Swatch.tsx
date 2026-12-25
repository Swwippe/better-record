import { cn } from "./cn";

type Props = {
  /** Any CSS background. */
  background: string;
  label: string;
  selected: boolean;
  onSelect: () => void;
  /** A picture rather than a colour: wide, like the canvas. */
  wide?: boolean;
};

/** A square colour or gradient choice. */
export function Swatch({ background, label, selected, onSelect, wide = false }: Props) {
  return (
    <button
      type="button"
      role="radio"
      aria-checked={selected}
      aria-label={label}
      title={label}
      onClick={onSelect}
      className={cn(
        "w-full rounded-md transition-shadow",
        wide ? "aspect-video" : "h-10",
        selected ? "ring-2 ring-accent-hover ring-offset-2 ring-offset-panel" : "ring-1 ring-fg/10 ring-inset hover:ring-fg/40",
      )}
      style={{ background }}
    />
  );
}

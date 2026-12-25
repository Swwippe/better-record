import { useId } from "react";

import { cn } from "./cn";

type Props = {
  label: string;
  value: number;
  min?: number;
  max: number;
  step?: number;
  /** The value as shown at the end of the label row. */
  display: string;
  onChange: (value: number) => void;
};

/** A labelled setting on a wide track; keyboard and drag come from the native range input. */
export function Slider({ label, value, min = 0, max, step = 1, display, onChange }: Props) {
  const id = useId();
  return (
    <div className="flex flex-col gap-2">
      <div className="flex items-baseline justify-between text-xs">
        <label htmlFor={id} className="font-medium text-fg">
          {label}
        </label>
        <output htmlFor={id} className="text-fg-subtle tabular">
          {display}
        </output>
      </div>
      <SliderTrack id={id} value={value} min={min} max={max} step={step} valueText={display} onChange={onChange} />
    </div>
  );
}

type TrackProps = {
  id?: string;
  label?: string;
  value: number;
  min: number;
  max: number;
  step: number;
  valueText?: string;
  thin?: boolean;
  onChange: (value: number) => void;
};

/** The track alone, for places that label it another way. */
export function SliderTrack({ id, label, value, min, max, step, valueText, thin = false, onChange }: TrackProps) {
  const fraction = max > min ? (Math.min(Math.max(value, min), max) - min) / (max - min) : 0;
  return (
    <input
      id={id}
      type="range"
      aria-label={label}
      aria-valuetext={valueText}
      min={min}
      max={max}
      step={step}
      value={value}
      onChange={(e) => {
        onChange(Number(e.target.value));
      }}
      className={cn("slider", thin && "slider-thin")}
      style={{ "--fraction": fraction }}
    />
  );
}

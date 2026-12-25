type Props = {
  label: string;
  /** 0 to 100. */
  value: number;
};

export function ProgressBar({ label, value }: Props) {
  return (
    <div
      role="progressbar"
      aria-label={label}
      aria-valuemin={0}
      aria-valuemax={100}
      aria-valuenow={value}
      className="h-2.5 overflow-hidden rounded-full bg-raised"
    >
      <div className="h-full rounded-full bg-accent transition-[width] duration-150 ease-linear" style={{ width: `${value.toString()}%` }} />
    </div>
  );
}

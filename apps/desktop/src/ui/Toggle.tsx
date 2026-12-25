import { motion } from "motion/react";

import { cn } from "./cn";
import { spring } from "./motion";

type Props = { label: string; checked: boolean; onChange: (checked: boolean) => void; disabled?: boolean };

export function Toggle({ label, checked, onChange, disabled }: Props) {
  return (
    <button
      type="button"
      role="switch"
      aria-checked={checked}
      aria-label={label}
      disabled={disabled}
      onClick={() => {
        onChange(!checked);
      }}
      className={cn("flex h-7 w-12 items-center rounded-full p-1 transition-colors duration-300", checked ? "justify-end bg-accent" : "bg-active")}
    >
      <motion.span layout transition={spring} className="size-5 rounded-full bg-fg shadow-pill" />
    </button>
  );
}

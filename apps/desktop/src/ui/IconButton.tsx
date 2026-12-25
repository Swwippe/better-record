import type { ButtonHTMLAttributes } from "react";

import { cn } from "./cn";
import { Icon, type IconName } from "./Icon";

type Props = {
  icon: IconName;
  /** Required: icon-only buttons have no visible text. */
  label: string;
  size?: "sm" | "md" | "lg";
} & Omit<ButtonHTMLAttributes<HTMLButtonElement>, "children" | "aria-label">;

const sizes = { sm: "size-7", md: "size-8", lg: "size-10" } as const;

export function IconButton({ icon, label, size = "md", className, type = "button", ...rest }: Props) {
  return (
    <button
      type={type}
      aria-label={label}
      title={label}
      className={cn(
        "inline-flex shrink-0 items-center justify-center rounded-md text-fg-muted transition-colors hover:bg-hover hover:text-fg disabled:cursor-not-allowed disabled:text-fg-faint disabled:hover:bg-transparent",
        sizes[size],
        className,
      )}
      {...rest}
    >
      <Icon name={icon} size={size === "sm" ? 16 : size === "md" ? 21 : 25} />
    </button>
  );
}

import { AnimatePresence, motion } from "motion/react";
import { useEffect, useRef, useState, type KeyboardEvent, type ReactNode } from "react";
import { createPortal } from "react-dom";

import { cn } from "./cn";
import { Icon, type IconName } from "./Icon";
import { spring } from "./motion";

export type MenuItem = { label: string; icon: IconName; danger?: boolean; onSelect: () => void };

type Props = { label: string; items: readonly MenuItem[]; className?: string; children: ReactNode };
type Place = { left: number; top: number; above: boolean };

const WIDTH = 240;
const ROW = 38;
const MAX_HEIGHT = 400;

/** A button that opens a small floating menu (arrows, Enter, Escape). */
export function Menu({ label, items, className, children }: Props) {
  const button = useRef<HTMLButtonElement>(null);
  const list = useRef<HTMLDivElement>(null);
  const [place, setPlace] = useState<Place | null>(null);

  const open = () => {
    const r = button.current?.getBoundingClientRect();
    if (!r) return;
    const height = Math.min(MAX_HEIGHT, items.length * ROW + 12);
    const above = r.bottom + height + 12 > window.innerHeight;
    setPlace({
      left: Math.max(8, Math.min(r.left, window.innerWidth - WIDTH - 8)),
      top: above ? r.top - height - 6 : r.bottom + 6,
      above,
    });
  };
  const close = () => {
    setPlace(null);
    button.current?.focus({ preventScroll: true });
  };

  const isOpen = place !== null;
  useEffect(() => {
    if (!isOpen) return;
    list.current?.querySelector("button")?.focus({ preventScroll: true });
    const dismiss = (e: Event) => {
      if (e.target instanceof Node && (list.current?.contains(e.target) || button.current?.contains(e.target))) return;
      setPlace(null);
    };
    window.addEventListener("pointerdown", dismiss, true);
    window.addEventListener("scroll", dismiss, true);
    window.addEventListener("resize", dismiss);
    return () => {
      window.removeEventListener("pointerdown", dismiss, true);
      window.removeEventListener("scroll", dismiss, true);
      window.removeEventListener("resize", dismiss);
    };
  }, [isOpen]);

  const onKeyDown = (e: KeyboardEvent<HTMLDivElement>) => {
    if (e.key === "Escape" || e.key === "Tab") {
      e.preventDefault();
      close();
      return;
    }
    const step = e.key === "ArrowDown" ? 1 : e.key === "ArrowUp" ? -1 : 0;
    if (step === 0) return;
    e.preventDefault();
    const rows = [...(list.current?.querySelectorAll("button") ?? [])];
    const at = rows.findIndex((r) => r === document.activeElement);
    rows[(at + step + rows.length) % rows.length]?.focus();
  };

  return (
    <>
      <button
        ref={button}
        type="button"
        aria-label={label}
        aria-haspopup="menu"
        aria-expanded={isOpen}
        onClick={isOpen ? close : open}
        className={className}
      >
        {children}
      </button>
      {createPortal(
        <AnimatePresence>
          {place && (
            <motion.div
              ref={list}
              role="menu"
              aria-label={label}
              onKeyDown={onKeyDown}
              initial={{ opacity: 0, scale: 0.92, y: place.above ? 6 : -6 }}
              animate={{ opacity: 1, scale: 1, y: 0 }}
              exit={{ opacity: 0, scale: 0.96, transition: { duration: 0.12 } }}
              transition={spring}
              style={{ left: place.left, top: place.top, width: WIDTH, maxHeight: MAX_HEIGHT, originX: 0, originY: place.above ? 1 : 0 }}
              className="fixed z-50 flex flex-col overflow-y-auto rounded-lg bg-raised/90 p-1.5 shadow-card ring-1 ring-fg/10 backdrop-blur-2xl"
            >
              {items.map(({ label: text, icon, danger, onSelect }, i) => (
                <button
                  key={`${String(i)} ${text}`}
                  type="button"
                  role="menuitem"
                  onClick={() => {
                    setPlace(null);
                    onSelect();
                  }}
                  className={cn(
                    "flex h-9.5 shrink-0 items-center gap-3 rounded-md px-3 text-left text-sm font-medium outline-none",
                    danger ? "text-danger hover:bg-danger/15 focus:bg-danger/15" : "text-fg hover:bg-fg/10 focus:bg-fg/10",
                  )}
                >
                  <Icon name={icon} size={19} className="shrink-0" />
                  <span className="truncate">{text}</span>
                </button>
              ))}
            </motion.div>
          )}
        </AnimatePresence>,
        document.body,
      )}
    </>
  );
}

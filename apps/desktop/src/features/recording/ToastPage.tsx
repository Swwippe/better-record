import { useEffect } from "react";

import { Logo } from "../../ui/Logo";
import { playSound } from "../../ui/saveSound";

/** The pop-up saying a clip was saved: see `clips.rs`. */
export function ToastPage({ name }: { name: string }) {
  useEffect(() => {
    // A moment's wait, so that a double mount plays it once.
    const timer = setTimeout(() => void playSound(), 50);
    return () => {
      clearTimeout(timer);
    };
  }, []);
  return (
    <div className="flex h-screen items-center gap-3 overflow-hidden rounded-2xl border border-accent bg-bg px-4">
      <Logo size={44} />
      <div className="min-w-0">
        <p className="text-sm font-bold">{(window as { clipTitle?: string }).clipTitle}</p>
        <p className="truncate text-xs opacity-70">{name}</p>
      </div>
    </div>
  );
}

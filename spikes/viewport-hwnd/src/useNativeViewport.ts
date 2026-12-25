import { useLayoutEffect, type RefObject } from "react";
import { describeError, setViewportInsets, type Insets } from "./ipc";

const EPSILON = 0.01;

const sameInsets = (a: Insets, b: Insets): boolean =>
  Math.abs(a.left - b.left) < EPSILON &&
  Math.abs(a.top - b.top) < EPSILON &&
  Math.abs(a.right - b.right) < EPSILON &&
  Math.abs(a.bottom - b.bottom) < EPSILON;

/**
 * Keeps the native viewport aligned with `slot`.
 *
 * Only insets are sent: a window resize leaves them unchanged, so the native
 * side handles it without IPC. Layout changes (panel toggles) send at most one
 * update per animation frame.
 */
export function useNativeViewport(slot: RefObject<HTMLElement | null>, onError: (message: string) => void): void {
  useLayoutEffect(() => {
    const el = slot.current;
    if (!el) return;

    let last: Insets | null = null;
    let frame = 0;

    const push = () => {
      frame = 0;
      const rect = el.getBoundingClientRect();
      const root = document.documentElement;
      const next: Insets = {
        left: rect.left,
        top: rect.top,
        right: root.clientWidth - rect.right,
        bottom: root.clientHeight - rect.bottom,
      };
      if (last && sameInsets(last, next)) return;
      last = next;
      setViewportInsets(next).catch((err: unknown) => onError(describeError(err)));
    };
    const schedule = () => {
      if (frame === 0) frame = requestAnimationFrame(push);
    };

    const observer = new ResizeObserver(schedule);
    observer.observe(el);
    window.addEventListener("resize", schedule);
    push();

    return () => {
      observer.disconnect();
      window.removeEventListener("resize", schedule);
      if (frame !== 0) cancelAnimationFrame(frame);
    };
  }, [slot, onError]);
}

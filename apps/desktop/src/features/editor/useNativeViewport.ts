import { useLayoutEffect, type RefObject } from "react";

import { call, commands, describe } from "../../ipc";

type Layout = { left: number; top: number; right: number; bottom: number; visible: boolean };

const EPSILON = 0.01;

const same = (a: Layout, b: Layout): boolean =>
  a.visible === b.visible &&
  Math.abs(a.left - b.left) < EPSILON &&
  Math.abs(a.top - b.top) < EPSILON &&
  Math.abs(a.right - b.right) < EPSILON &&
  Math.abs(a.bottom - b.bottom) < EPSILON;

/**
 * Places the native preview window over `slot` (ADR 0002). Only distances
 * from the window's edges are sent: a window resize leaves them unchanged and
 * the native side follows it without IPC. Layout changes send at most one
 * update per animation frame. Nothing in the page may be drawn over the slot
 * while `visible`: the native window is above the page.
 */
export function useNativeViewport(
  slot: RefObject<HTMLElement | null>,
  visible: boolean,
  onError: (message: string) => void,
): void {
  useLayoutEffect(() => {
    const el = slot.current;
    if (!el) return;
    let last: Layout | null = null;
    let frame = 0;

    const push = () => {
      frame = 0;
      const rect = el.getBoundingClientRect();
      const root = document.documentElement;
      const next: Layout = {
        left: rect.left,
        top: rect.top,
        right: root.clientWidth - rect.right,
        bottom: root.clientHeight - rect.bottom,
        visible,
      };
      if (last && same(last, next)) return;
      last = next;
      call(commands.setViewportLayout(next)).catch((e: unknown) => {
        onError(describe(e));
      });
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
  }, [slot, visible, onError]);

  // Hidden when the component goes away.
  useLayoutEffect(
    () => () => {
      void commands.setViewportLayout({ left: 0, top: 0, right: 0, bottom: 0, visible: false });
    },
    [],
  );
}

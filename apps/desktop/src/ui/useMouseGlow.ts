import { useEffect } from "react";

/**
 * Tells the styles where the mouse is: `--px` and `--py` on the panel or button
 * under it, for its light, and `--tx` and `--ty` (-1 to 1) on the body, for the
 * logo's tilt.
 */
export function useMouseGlow(enabled: boolean) {
  useEffect(() => {
    if (!enabled || window.matchMedia("(prefers-reduced-motion: reduce)").matches) return;
    const { body } = document;
    body.classList.add("mouse-light");
    const move = (e: PointerEvent) => {
      body.style.setProperty("--tx", ((e.clientX / window.innerWidth) * 2 - 1).toFixed(3));
      body.style.setProperty("--ty", ((e.clientY / window.innerHeight) * 2 - 1).toFixed(3));
      if (!(e.target instanceof Element)) return;
      // Both, when a button sits on a panel.
      let lit = e.target.closest<HTMLElement>(".bg-panel, .bg-raised, button");
      while (lit) {
        const box = lit.getBoundingClientRect();
        lit.style.setProperty("--px", `${(e.clientX - box.left).toFixed(0)}px`);
        lit.style.setProperty("--py", `${(e.clientY - box.top).toFixed(0)}px`);
        lit = lit.parentElement?.closest<HTMLElement>(".bg-panel, .bg-raised") ?? null;
      }
    };
    window.addEventListener("pointermove", move);
    return () => {
      window.removeEventListener("pointermove", move);
      body.classList.remove("mouse-light");
      body.style.removeProperty("--tx");
      body.style.removeProperty("--ty");
    };
  }, [enabled]);
}

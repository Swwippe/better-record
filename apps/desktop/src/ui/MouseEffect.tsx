import { useEffect, useRef } from "react";

import { emit, type Particle, type Point, type Theme } from "./effects";

/** The theme's effect trailing the mouse, drawn over the window. */
export function MouseEffect({ theme, enabled }: { theme: Theme; enabled: boolean }) {
  const canvas = useRef<HTMLCanvasElement>(null);

  useEffect(() => {
    const element = canvas.current;
    const pen = element?.getContext("2d");
    if (!element || !pen || !enabled || window.matchMedia("(prefers-reduced-motion: reduce)").matches) return;
    let particles: Particle[] = [];
    let last: Point | null = null;
    let frame = 0;
    const fit = () => {
      element.width = window.innerWidth;
      element.height = window.innerHeight;
    };
    const draw = (now: number) => {
      pen.clearRect(0, 0, element.width, element.height);
      particles = particles.filter((p) => now - p.born < p.life);
      pen.lineCap = "round";
      pen.shadowBlur = 14;
      for (const p of particles) {
        const age = Math.max(0, now - p.born);
        p.draw(pen, age, 1 - age / p.life);
      }
      frame = particles.length ? requestAnimationFrame(draw) : 0;
    };
    const move = (e: PointerEvent) => {
      const to = { x: e.clientX, y: e.clientY };
      const from = last ?? to;
      const length = Math.hypot(to.x - from.x, to.y - from.y);
      if (last && length < 18) return;
      last = to;
      if (length === 0) return;
      particles.push(...emit(theme, from, to, performance.now()));
      if (!frame) frame = requestAnimationFrame(draw);
    };
    const gone = () => {
      last = null;
    };
    fit();
    window.addEventListener("resize", fit);
    window.addEventListener("pointermove", move);
    document.documentElement.addEventListener("pointerleave", gone);
    return () => {
      window.removeEventListener("resize", fit);
      window.removeEventListener("pointermove", move);
      document.documentElement.removeEventListener("pointerleave", gone);
      cancelAnimationFrame(frame);
      pen.clearRect(0, 0, element.width, element.height);
    };
  }, [theme, enabled]);

  return <canvas ref={canvas} aria-hidden className="pointer-events-none fixed inset-0 z-40" />;
}

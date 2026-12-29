import { useEffect, useRef } from "react";

import { emit, firework, flake, type Particle, type Point, type Theme } from "./effects";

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
    let lastFlake = 0;
    let lastBurst = 0;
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
      // Snow keeps falling on its own; the rest rests with the mouse.
      const snowing = theme === "newyear";
      if (snowing && now - lastFlake > 90) {
        particles.push(flake(element.width, element.height, now));
        lastFlake = now;
      }
      // And a firework high up now and then.
      if (snowing && now - lastBurst > 2600) {
        const at = { x: element.width * (0.1 + Math.random() * 0.8), y: element.height * (0.08 + Math.random() * 0.3) };
        particles.push(...firework(at, now, 90 + Math.random() * 50));
        lastBurst = now;
      }
      frame = snowing || particles.length ? requestAnimationFrame(draw) : 0;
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
    if (theme === "newyear") frame = requestAnimationFrame(draw);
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

import { useEffect, useRef } from "react";

type Point = { x: number; y: number };
type Bolt = { points: Point[]; born: number; width: number };

const LIFE = 260;

/** A jagged line between two points, by moving midpoints aside again and again. */
function jagged(from: Point, to: Point, spread: number): Point[] {
  if (spread < 3) return [from, to];
  const middle = {
    x: (from.x + to.x) / 2 + (Math.random() - 0.5) * spread,
    y: (from.y + to.y) / 2 + (Math.random() - 0.5) * spread,
  };
  return [...jagged(from, middle, spread / 2), ...jagged(middle, to, spread / 2).slice(1)];
}

/** Lightning that trails the mouse, drawn over the window. */
export function Lightning({ enabled }: { enabled: boolean }) {
  const canvas = useRef<HTMLCanvasElement>(null);

  useEffect(() => {
    const element = canvas.current;
    const pen = element?.getContext("2d");
    if (!element || !pen || !enabled || window.matchMedia("(prefers-reduced-motion: reduce)").matches) return;
    let bolts: Bolt[] = [];
    let last: Point | null = null;
    let frame = 0;
    const fit = () => {
      element.width = window.innerWidth;
      element.height = window.innerHeight;
    };
    const draw = (now: number) => {
      pen.clearRect(0, 0, element.width, element.height);
      bolts = bolts.filter((b) => now - b.born < LIFE);
      pen.lineCap = "round";
      pen.shadowColor = "#ff0a32";
      pen.shadowBlur = 16;
      for (const bolt of bolts) {
        const left = 1 - Math.max(0, now - bolt.born) / LIFE;
        // A red edge, then a white core.
        for (const [color, width] of [
          [`rgb(255 30 60 / ${left})`, bolt.width * 2.5],
          [`rgb(255 235 238 / ${left})`, bolt.width],
        ] as const) {
          pen.strokeStyle = color;
          pen.lineWidth = width;
          pen.beginPath();
          for (const p of bolt.points) pen.lineTo(p.x, p.y);
          pen.stroke();
        }
      }
      frame = bolts.length ? requestAnimationFrame(draw) : 0;
    };
    const move = (e: PointerEvent) => {
      const to = { x: e.clientX, y: e.clientY };
      const from = last ?? to;
      const length = Math.hypot(to.x - from.x, to.y - from.y);
      if (last && length < 18) return;
      last = to;
      if (length === 0) return;
      const born = performance.now();
      bolts.push({ points: jagged(from, to, Math.min(46, length * 0.6)), born, width: 1.6 });
      // Now and then a fork off to one side.
      if (Math.random() < 0.45) {
        const end = { x: to.x + (Math.random() - 0.5) * 110, y: to.y + (Math.random() - 0.5) * 110 };
        bolts.push({ points: jagged(to, end, 34), born, width: 0.8 });
      }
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
  }, [enabled]);

  return <canvas ref={canvas} aria-hidden className="pointer-events-none fixed inset-0 z-40" />;
}

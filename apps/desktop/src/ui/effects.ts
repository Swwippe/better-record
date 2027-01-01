/** What each theme draws around the mouse. */

export type Theme = "red" | "blue" | "green" | "yellow" | "black" | "pink" | "newyear" | "halloween" | "christmas" | "summer";

export type Point = { x: number; y: number };

/** Draws itself `age` milliseconds after it appeared; `left` goes 1 to 0. */
export type Particle = { born: number; life: number; draw: (pen: CanvasRenderingContext2D, age: number, left: number) => void };

const spread = (by: number) => (Math.random() - 0.5) * by;

function circle(pen: CanvasRenderingContext2D, x: number, y: number, r: number) {
  pen.beginPath();
  pen.arc(x, y, Math.max(0, r), 0, Math.PI * 2);
}

/** A jagged line between two points, by moving midpoints aside again and again. */
function jagged(from: Point, to: Point, by: number): Point[] {
  if (by < 3) return [from, to];
  const middle = { x: (from.x + to.x) / 2 + spread(by), y: (from.y + to.y) / 2 + spread(by) };
  return [...jagged(from, middle, by / 2), ...jagged(middle, to, by / 2).slice(1)];
}

function bolt(points: Point[], born: number, width: number): Particle {
  return {
    born,
    life: 260,
    draw: (pen, _, left) => {
      pen.shadowColor = "#ff0a32";
      // A red edge, then a white core.
      for (const [color, thick] of [
        [`rgb(255 30 60 / ${left})`, width * 2.5],
        [`rgb(255 235 238 / ${left})`, width],
      ] as const) {
        pen.strokeStyle = color;
        pen.lineWidth = thick;
        pen.beginPath();
        for (const p of points) pen.lineTo(p.x, p.y);
        pen.stroke();
      }
    },
  };
}

function snow(at: Point, born: number): Particle {
  const size = 3 + Math.random() * 5;
  const drift = spread(40);
  const x = at.x + spread(36);
  return {
    born,
    life: 1600,
    draw: (pen, age, left) => {
      const s = age / 1000;
      const cx = x + drift * s + Math.sin(s * 4 + drift) * 6;
      const cy = at.y + 45 * s;
      pen.shadowColor = "#4db8ff";
      pen.strokeStyle = `rgb(215 240 255 / ${left})`;
      pen.lineWidth = 1.2;
      // Six arms.
      pen.beginPath();
      for (let i = 0; i < 3; i++) {
        const a = (i * Math.PI) / 3 + s;
        pen.moveTo(cx - Math.cos(a) * size, cy - Math.sin(a) * size);
        pen.lineTo(cx + Math.cos(a) * size, cy + Math.sin(a) * size);
      }
      pen.stroke();
    },
  };
}

function radiation(at: Point, born: number): Particle[] {
  const glow = (): Particle => {
    const x = at.x + spread(20);
    const y = at.y + spread(20);
    const dx = spread(70);
    const dy = spread(70);
    const size = 2 + Math.random() * 4;
    return {
      born,
      life: 800,
      draw: (pen, age, left) => {
        pen.shadowColor = "#39ff14";
        pen.fillStyle = `rgb(150 255 110 / ${left})`;
        circle(pen, x + (dx * age) / 800, y + (dy * age) / 800, size * left);
        pen.fill();
      },
    };
  };
  if (Math.random() > 0.2) return [glow()];
  const ring: Particle = {
    born,
    life: 700,
    draw: (pen, age, left) => {
      pen.shadowColor = "#39ff14";
      pen.strokeStyle = `rgb(90 255 60 / ${left * 0.8})`;
      pen.lineWidth = 2;
      circle(pen, at.x, at.y, 6 + age / 14);
      pen.stroke();
    },
  };
  return [glow(), ring];
}

function flame(at: Point, born: number): Particle {
  const x = at.x + spread(18);
  const size = 6 + Math.random() * 7;
  const drift = spread(30);
  return {
    born,
    life: 550,
    draw: (pen, age, left) => {
      // Yellow when new, then orange, then red, rising and shrinking.
      pen.shadowColor = "#ff7a00";
      pen.fillStyle = `hsl(${55 * left} 100% ${45 + 30 * left}% / ${left})`;
      circle(pen, x + (drift * age) / 550, at.y - age / 9, size * left);
      pen.fill();
    },
  };
}

function spark(at: Point, born: number): Particle {
  const angle = Math.random() * Math.PI * 2;
  const speed = 60 + Math.random() * 190;
  const vx = Math.cos(angle) * speed;
  const vy = Math.sin(angle) * speed;
  return {
    born,
    life: 500,
    draw: (pen, age, left) => {
      const s = age / 1000;
      const x = at.x + vx * s;
      const y = at.y + vy * s + 250 * s * s;
      pen.shadowColor = "#ffffff";
      pen.strokeStyle = `rgb(255 255 255 / ${left})`;
      pen.lineWidth = 1.5;
      pen.beginPath();
      pen.moveTo(x, y);
      pen.lineTo(x - vx * 0.04, y - (vy + 500 * s) * 0.04);
      pen.stroke();
    },
  };
}

/** A flake drifting all the way down a window `height` tall. */
export function flake(width: number, height: number, born: number): Particle {
  const x = Math.random() * width;
  // Mostly small and far off; now and then a near one with arms.
  const near = Math.random() > 0.85;
  const size = near ? 4 + Math.random() * 4 : 0.8 + Math.random() * 2;
  const speed = near ? 55 + size * 6 : 22 + size * 14;
  const sway = Math.random() * Math.PI * 2;
  return {
    born,
    life: ((height + 30) / speed) * 1000,
    draw: (pen, age) => {
      const s = age / 1000;
      const cx = x + Math.sin(s * 0.9 + sway) * 26;
      const cy = speed * s - 12;
      pen.shadowColor = "#bcd4ff";
      if (!near) {
        pen.fillStyle = `rgb(225 236 255 / ${0.25 + size / 4})`;
        circle(pen, cx, cy, size);
        pen.fill();
        return;
      }
      pen.strokeStyle = "rgb(240 247 255 / 0.85)";
      pen.lineWidth = 1.2;
      pen.beginPath();
      for (let i = 0; i < 3; i++) {
        const a = (i * Math.PI) / 3 + s * 0.6 + sway;
        pen.moveTo(cx - Math.cos(a) * size, cy - Math.sin(a) * size);
        pen.lineTo(cx + Math.cos(a) * size, cy + Math.sin(a) * size);
      }
      pen.stroke();
    },
  };
}

const COLOURS = ["255 208 90", "150 125 255", "255 105 190", "90 210 255"];

/** A firework bursting at a point, `reach` pixels wide. */
export function firework(at: Point, born: number, reach = 40): Particle[] {
  const colour = COLOURS[Math.floor(Math.random() * COLOURS.length)] ?? "255 208 90";
  const sparks = reach > 60 ? 28 : 10;
  return Array.from({ length: sparks }, (_, i) => {
    const angle = (i / sparks) * Math.PI * 2;
    const far = reach * (0.6 + Math.random() * 0.4);
    const life = 700 + reach * 5;
    return {
      born,
      life,
      draw: (pen, age, left) => {
        // Fast out, then slowing and sinking, with a tail.
        const out = far * (1 - left * left * left);
        const drop = (age / 190) ** 2;
        const x = at.x + Math.cos(angle) * out;
        const y = at.y + Math.sin(angle) * out + drop;
        pen.shadowColor = `rgb(${colour})`;
        pen.strokeStyle = `rgb(${colour} / ${left})`;
        pen.lineWidth = 2;
        pen.beginPath();
        pen.moveTo(x, y);
        pen.lineTo(x - Math.cos(angle) * far * 0.18 * left, y - Math.sin(angle) * far * 0.18 * left);
        pen.stroke();
      },
    };
  });
}

function sparkle(at: Point, born: number): Particle {
  const x = at.x + spread(34);
  const y = at.y + spread(34);
  const size = 3 + Math.random() * 7;
  const drift = spread(30);
  return {
    born,
    life: 750,
    draw: (pen, age, left) => {
      // A four-pointed star that twinkles and slowly falls.
      const r = size * left * (0.75 + 0.25 * Math.sin(age / 60 + size));
      const cx = x + (drift * age) / 750;
      const cy = y + age / 25;
      pen.shadowColor = "#ff149d";
      pen.fillStyle = size > 8 ? `rgb(255 225 243 / ${left})` : `rgb(255 20 157 / ${left})`;
      pen.beginPath();
      pen.moveTo(cx, cy - r);
      pen.quadraticCurveTo(cx, cy, cx + r, cy);
      pen.quadraticCurveTo(cx, cy, cx, cy + r);
      pen.quadraticCurveTo(cx, cy, cx - r, cy);
      pen.quadraticCurveTo(cx, cy, cx, cy - r);
      pen.fill();
    },
  };
}

/** A little picture that drifts and fades. */
function picture(at: Point, born: number, choices: readonly string[], fall: number): Particle {
  const mark = choices[Math.floor(Math.random() * choices.length)] ?? "";
  const x = at.x + spread(30);
  const y = at.y + spread(30);
  const drift = spread(50);
  const size = 12 + Math.random() * 12;
  return {
    born,
    life: 800,
    draw: (pen, age, left) => {
      pen.globalAlpha = left;
      pen.shadowColor = "transparent";
      pen.font = `${String(size)}px sans-serif`;
      pen.fillText(mark, x + (drift * age) / 800, y + (fall * age) / 800);
      pen.globalAlpha = 1;
    },
  };
}

/** What appears as the mouse goes from one place to the next. */
export function emit(theme: Theme, from: Point, to: Point, born: number): Particle[] {
  switch (theme) {
    case "halloween":
      return [picture(to, born, ["🎃", "🦇", "👻"], -50)];
    case "christmas":
      return [snow(from, born), picture(to, born, ["🎄", "🎁", "❄️"], 60)];
    case "summer":
      return [picture(to, born, ["☀️", "🌴", "🍉", "🐚"], -30)];
    case "pink":
      return [sparkle(from, born), sparkle(to, born), sparkle(to, born)];
    case "newyear":
      return Math.random() > 0.3 ? [spark(to, born)] : firework(to, born);
    case "blue":
      return [snow(to, born), snow(from, born)];
    case "green":
      return radiation(to, born);
    case "yellow":
      return [flame(from, born), flame(to, born), flame(to, born)];
    case "black":
      return [spark(to, born), spark(to, born), spark(to, born)];
    case "red": {
      const length = Math.hypot(to.x - from.x, to.y - from.y);
      const main = bolt(jagged(from, to, Math.min(46, length * 0.6)), born, 1.6);
      // Now and then a fork off to one side.
      if (Math.random() > 0.45) return [main];
      const end = { x: to.x + spread(110), y: to.y + spread(110) };
      return [main, bolt(jagged(to, end, 34), born, 0.8)];
    }
  }
}

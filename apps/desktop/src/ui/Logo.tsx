import { useId } from "react";

type Props = { size?: number; className?: string };

type Geometry = { length: number; base: number; tip: number; corner: number };

// Fractions of the icon size, the same as `scripts/make_icons.py`. Small
// sizes get thicker, shorter arms so the asterisk stays readable.
const large: Geometry = { length: 0.325, base: 0.088, tip: 0.053, corner: 0.2 };
const small: Geometry = { length: 0.3, base: 0.115, tip: 0.078, corner: 0.22 };

function arms(g: Geometry) {
  return Array.from({ length: 8 }, (_, i) => {
    const a = ((i * 45 - 90) * Math.PI) / 180;
    const [dx, dy] = [Math.cos(a), Math.sin(a)];
    const [px, py] = [-dy, dx];
    const [tx, ty] = [0.5 + dx * g.length, 0.5 + dy * g.length];
    const points = [
      [0.5 + px * g.base, 0.5 + py * g.base],
      [tx + px * g.tip, ty + py * g.tip],
      [tx - px * g.tip, ty - py * g.tip],
      [0.5 - px * g.base, 0.5 - py * g.base],
    ]
      .map(([x, y]) => `${(x ?? 0).toFixed(4)},${(y ?? 0).toFixed(4)}`)
      .join(" ");
    return { points, tx, ty };
  });
}

/** The app's logo: a rounded white asterisk on the brand red. */
export function Logo({ size = 24, className }: Props) {
  const id = useId();
  const g = size <= 28 ? small : large;
  return (
    <svg width={size} height={size} viewBox="0 0 1 1" className={className} role="img" aria-label="Better Record">
      <defs>
        <linearGradient id={id} x1="0" y1="0" x2="1" y2="1">
          <stop offset="0" stopColor="var(--color-brand-from)" />
          <stop offset="1" stopColor="var(--color-brand-to)" />
        </linearGradient>
      </defs>
      <rect width="1" height="1" rx={g.corner} fill={`url(#${id})`} />
      <g fill="#fff">
        {arms(g).map(({ points, tx, ty }) => (
          <g key={points}>
            <polygon points={points} />
            <circle cx={tx} cy={ty} r={g.tip} />
          </g>
        ))}
        <circle cx="0.5" cy="0.5" r={g.base * 1.3} />
      </g>
    </svg>
  );
}

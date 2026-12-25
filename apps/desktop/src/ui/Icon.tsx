import type { ReactNode } from "react";

/** A closed rounded rectangle, to combine with others in one even-odd path. */
const box = (x: number, y: number, w: number, h: number, r: number) =>
  `M${x} ${y + r}a${r} ${r} 0 0 1 ${r} ${-r}h${w - 2 * r}a${r} ${r} 0 0 1 ${r} ${r}v${h - 2 * r}a${r} ${r} 0 0 1 ${-r} ${r}h${2 * r - w}a${r} ${r} 0 0 1 ${-r} ${-r}z`;
const disc = (x: number, y: number, r: number) => `M${x - r} ${y}a${r} ${r} 0 1 0 ${2 * r} 0a${r} ${r} 0 1 0 ${-2 * r} 0z`;

/** A solid shape; the parts after the first are cut out of it. */
const solid = (...parts: string[]) => <path d={parts.join("")} />;
/** A thick rounded line. */
const line = (d: string, width = 3.4) => <path d={d} fill="none" stroke="currentColor" strokeWidth={width} />;
/** A solid shape whose corners are rounded by its own outline. */
const soft = (d: string, width: number) => <path d={d} stroke="currentColor" strokeWidth={width} />;

const teeth = Array.from({ length: 8 }, (_, i) => {
  const a = (i * Math.PI) / 4;
  const at = (r: number) => `${(12 + r * Math.cos(a)).toFixed(2)} ${(12 + r * Math.sin(a)).toFixed(2)}`;
  return `M${at(7)}L${at(8.7)}`;
}).join("");

const skip = (
  <>
    {soft("M5.8 7.6v8.8L12.6 12z", 3.6)}
    {solid(box(16.6, 4.8, 3.8, 14.4, 1.9))}
  </>
);
const lens = (
  <>
    <circle cx="10.5" cy="10.5" r="6.6" fill="none" stroke="currentColor" strokeWidth="3.4" />
    {line("M15.9 15.9l4.1 4.1", 3.8)}
  </>
);

/** Drawn for this app on a 24 px grid: heavy, solid, rounded. */
const glyphs = {
  // One soft silhouette, with an arched door.
  home: solid(
    "M9.5 2.9a4 4 0 0 1 5 0l5.5 4.4a4.8 4.8 0 0 1 1.8 3.7v6a4.8 4.8 0 0 1-4.8 4.8H7A4.8 4.8 0 0 1 2.2 17v-6A4.8 4.8 0 0 1 4 7.3z",
    "M9.3 21.8v-4.2a2.7 2.7 0 0 1 5.4 0v4.2z",
  ),
  settings: (
    <>
      <circle cx="12" cy="12" r="5.7" fill="none" stroke="currentColor" strokeWidth="5" />
      {line(teeth, 4.4)}
    </>
  ),
  display: (
    <>
      {solid(box(1.8, 2.8, 20.4, 14.6, 4.2))}
      {solid(box(7, 18.8, 10, 2.8, 1.4))}
    </>
  ),
  // Two displays, and the pointer on its way to the second.
  follow: (
    <>
      {solid(box(1.6, 4, 9.4, 16, 3.2))}
      {solid(box(13, 4, 9.4, 16, 3.2), "M15.4 8.6l5 4.1-2.4.4-1.2 2.3z")}
    </>
  ),
  // A marker, and what it leaves.
  draw: (
    <>
      {soft("M14.7 4.9l4.4 4.4-8.6 8.6-5.2.8.8-5.2z", 2.8)}
      {line("M14.6 20.4h5.6", 3)}
    </>
  ),
  window: solid(box(2, 3, 20, 18, 5), box(5.8, 6.7, 6.4, 2.3, 1.15)),
  language: line("M12 3.4a8.6 8.6 0 1 0 0 17.2 8.6 8.6 0 0 0 0-17.2zM3.8 12h16.4M12 3.6c-4.6 4.8-4.6 12 0 16.8 4.6-4.8 4.6-12 0-16.8", 2.6),
  folder: solid(
    "M2 7.6A4.1 4.1 0 0 1 6.1 3.5h2.7c1 0 2 .4 2.7 1.1l.8.8c.4.4.9.6 1.4.6h4.2A4.1 4.1 0 0 1 22 10.1v6.3a4.1 4.1 0 0 1-4.1 4.1H6.1A4.1 4.1 0 0 1 2 16.4z",
    box(5.6, 9.6, 12.8, 1.9, 0.95),
  ),
  refresh: line("M18.6 14.4a7 7 0 1 1-1.4-7.2l1.9 1.9M19.4 4.2v5h-5", 3.2),
  play: soft("M8.2 6.2v11.6L17.8 12z", 5),
  pause: solid(box(4.6, 3.6, 5.8, 16.8, 2.3), box(13.6, 3.6, 5.8, 16.8, 2.3)),
  previous: <g transform="matrix(-1 0 0 1 24 0)">{skip}</g>,
  next: skip,
  record: (
    <>
      <circle cx="12" cy="12" r="8.7" fill="none" stroke="currentColor" strokeWidth="3" />
      <circle cx="12" cy="12" r="4.7" />
    </>
  ),
  export: (
    <>
      {line("M12 14.4V5M7.2 9.4L12 4.6l4.8 4.8", 3.6)}
      {line("M4.4 15.4v1.2a3.4 3.4 0 0 0 3.4 3.4h8.4a3.4 3.4 0 0 0 3.4-3.4v-1.2", 3.6)}
    </>
  ),
  stop: solid(box(4, 4, 16, 16, 4.8)),
  close: line("M6.4 6.4l11.2 11.2M17.6 6.4L6.4 17.6", 3.6),
  minimize: line("M5.5 12h13", 3.4),
  maximize: line(box(5.4, 5.4, 13.2, 13.2, 3.6), 3.2),
  scene: solid(
    box(2, 3, 20, 18, 5.2),
    disc(8, 8.8, 2),
    "M5.6 16.3l2.9-2.9a1.4 1.4 0 0 1 2 0l1.4 1.4 3-3.4a1.4 1.4 0 0 1 2.1 0l1.7 1.9v2.1a1.7 1.7 0 0 1-1.7 1.7H6.2a.75.75 0 0 1-.6-.8z",
  ),
  auto: line("M4 8.6V7.4A3.4 3.4 0 0 1 7.4 4h1.2M15.4 4h1.2A3.4 3.4 0 0 1 20 7.4v1.2M20 15.4v1.2a3.4 3.4 0 0 1-3.4 3.4h-1.2M8.6 20H7.4A3.4 3.4 0 0 1 4 16.6v-1.2", 3.4),
  wide: solid(box(1.6, 5.4, 20.8, 13.2, 4)),
  square: solid(box(3.6, 3.6, 16.8, 16.8, 4.6)),
  tall: solid(box(6, 1.8, 12, 20.4, 4)),
  search: lens,
  lens: (
    <>
      <circle cx="12" cy="12" r="8.6" fill="none" stroke="currentColor" strokeWidth="3.2" />
      {line("M8.3 12a3.8 3.8 0 0 1 3.7-3.8", 2.4)}
    </>
  ),
  webcam: (
    <>
      {solid(box(1.6, 4.6, 14.6, 14.8, 4.4))}
      {soft("M18.6 10.4l2.4-1.7v6.6l-2.4-1.7z", 2.6)}
    </>
  ),
  report: solid("M6.8 3h10.4a5.2 5.2 0 0 1 5.2 5.2v5a5.2 5.2 0 0 1-5.2 5.2h-3.4l-4.6 3.4a1 1 0 0 1-1.6-.8v-2.6h-.8a5.2 5.2 0 0 1-5.2-5.2v-5A5.2 5.2 0 0 1 6.8 3Z", box(10.7, 5.8, 2.6, 5.6, 1.3), box(10.6, 12.8, 2.8, 2.8, 1.4)),
  captions: solid(box(1.6, 3.8, 20.8, 16.4, 5), box(5.2, 9, 7.4, 2.6, 1.3), box(14.4, 9, 4.4, 2.6, 1.3), box(5.2, 13.6, 4.4, 2.6, 1.3), box(11.4, 13.6, 7.4, 2.6, 1.3)),
  person: (
    <>
      {solid(disc(12, 7.2, 4.8))}
      {solid("M3 19.6a7.4 7.4 0 0 1 7.4-6h3.2a7.4 7.4 0 0 1 7.4 6 2.2 2.2 0 0 1-2.2 2.6H5.2A2.2 2.2 0 0 1 3 19.6z")}
    </>
  ),
  split: solid(box(1.6, 4, 12.6, 16, 3.6), box(16, 4, 6.4, 16, 2.8)),
  hidden: (
    <>
      <circle cx="12" cy="12" r="8.4" fill="none" stroke="currentColor" strokeWidth="3.4" />
      {line("M6.4 6.4l11.2 11.2", 3.4)}
    </>
  ),
  // A picture that dissolves into dots.
  blur: solid(
    disc(5.6, 5.6, 3.2),
    disc(13.2, 5.6, 2.5),
    disc(19.8, 5.6, 1.5),
    disc(5.6, 13, 2.7),
    disc(13.2, 13, 2),
    disc(19.8, 13, 1.2),
    disc(5.6, 19.8, 1.8),
    disc(13.2, 19.8, 1.3),
    disc(19.8, 19.8, 0.8),
  ),
  zoomIn: (
    <>
      {lens}
      {line("M8.3 10.5h4.4M10.5 8.3v4.4", 2.2)}
    </>
  ),
  zoomOut: (
    <>
      {lens}
      {line("M8.7 10.5h3.6", 2.4)}
    </>
  ),
  link: (
    <>
      {line("M10 14l4-4", 3.4)}
      {line("M11.4 6.9l1.2-1.2a4.1 4.1 0 0 1 5.8 5.8l-1.2 1.2M12.6 17.1l-1.2 1.2a4.1 4.1 0 0 1-5.8-5.8l1.2-1.2", 3.4)}
    </>
  ),
  info: solid(disc(12, 12, 10), disc(12, 7.5, 1.7), box(10.5, 10.6, 3, 7.4, 1.5)),
  click: soft("M6 5.6l12.8 4.9-5.4 2.5-2.5 5.4z", 4),
  events: solid(
    disc(4.6, 5.6, 2.2),
    box(9, 3.9, 13, 3.4, 1.7),
    disc(4.6, 12, 2.2),
    box(9, 10.3, 13, 3.4, 1.7),
    disc(4.6, 18.4, 2.2),
    box(9, 16.7, 8.6, 3.4, 1.7),
  ),
  keyboard: solid(
    box(1.2, 4.4, 21.6, 15.2, 4.6),
    box(5, 8, 2.6, 2.6, 0.9),
    box(8.8, 8, 2.6, 2.6, 0.9),
    box(12.6, 8, 2.6, 2.6, 0.9),
    box(16.4, 8, 2.6, 2.6, 0.9),
    box(7, 13.2, 10, 2.6, 1.3),
  ),
  alert: solid(
    "M8.9 3.9a3.6 3.6 0 0 1 6.2 0l6.8 11.8a3.6 3.6 0 0 1-3.1 5.4H5.2a3.6 3.6 0 0 1-3.1-5.4z",
    box(10.6, 7.6, 2.8, 6.4, 1.4),
    disc(12, 16.9, 1.6),
  ),
  rename: (
    <g transform="rotate(45 12 12)">
      {solid(box(8, 0.6, 8, 4.6, 2.1))}
      {soft("M9.3 8.1h5.4v8.5L12 20.7l-2.7-4.1z", 2.6)}
    </g>
  ),
  trash: (
    <>
      {solid(box(7.8, 1.6, 8.4, 5, 2.2))}
      {solid(box(2.6, 4.2, 18.8, 3.6, 1.8))}
      {solid("M4.6 9.3h14.8l-.8 9.3a3.9 3.9 0 0 1-3.9 3.6H9.3a3.9 3.9 0 0 1-3.9-3.6z", box(8.6, 12, 2.2, 6.6, 1.1), box(13.2, 12, 2.2, 6.6, 1.1))}
    </>
  ),
  check: line("M5.4 12.6l4.4 4.4 8.8-9.8", 4),
  select: solid(
    box(2.6, 2.6, 18.8, 18.8, 5.4),
    "M6.77 13.16L10.73 17l6.66-7.29a1.2 1.2 0 0 0-1.78-1.62L10.67 13.6 8.43 11.44a1.2 1.2 0 0 0-1.66 1.72z",
  ),
  calendar: (
    <>
      {solid(box(2.6, 3.8, 18.8, 17.6, 5), box(6, 9, 12, 2.3, 1.15))}
      {solid(box(6.4, 1.4, 3.2, 5, 1.6), box(14.4, 1.4, 3.2, 5, 1.6))}
    </>
  ),
  name: line("M5 19.2L12 4.8l7 14.4M8 14.6h8", 3.6),
  timer: (
    <>
      {solid(disc(12, 13.4, 9), box(10.6, 8.4, 2.8, 6.4, 1.4))}
      {solid(box(8.6, 0.9, 6.8, 3, 1.5))}
    </>
  ),
  cut: (
    <>
      <circle cx="5.8" cy="6.2" r="2.9" fill="none" stroke="currentColor" strokeWidth="2.9" />
      <circle cx="5.8" cy="17.8" r="2.9" fill="none" stroke="currentColor" strokeWidth="2.9" />
      {line("M8.4 8.2L20 17.6M8.4 15.8L20 6.4", 3.2)}
    </>
  ),
  undo: line("M8.8 4.4L4.2 9l4.6 4.6M4.8 9h9.4a5.2 5.2 0 0 1 0 10.4H9.6", 3.6),
  redo: <g transform="matrix(-1 0 0 1 24 0)">{line("M8.8 4.4L4.2 9l4.6 4.6M4.8 9h9.4a5.2 5.2 0 0 1 0 10.4H9.6", 3.6)}</g>,
  sound: (
    <>
      {soft("M3.6 9.9h2.8L10.8 6v12l-4.4-3.9H3.6z", 3.2)}
      {line("M15.4 9a4.4 4.4 0 0 1 0 6M18.6 5.8a9 9 0 0 1 0 12.4", 3)}
    </>
  ),
  microphone: (
    <>
      {solid(box(7.8, 1.6, 8.4, 13, 4.2))}
      {line("M4.6 11.4a7.4 7.4 0 0 0 14.8 0M12 19v2.4", 3)}
    </>
  ),
  chevronDown: line("M5.8 9l6.2 6.2L18.2 9", 4),
  chevronLeft: line("M14.8 5.6L8.4 12l6.4 6.4", 4),
  chevronRight: line("M9.2 5.6l6.4 6.4-6.4 6.4", 4),
  arrowDown: line("M12 4.6v14.6M5.6 13l6.4 6.4 6.4-6.4", 3.6),
  sparkle: (
    <>
      {soft("M10 3.8c.9 4.4 2.8 6.3 7.2 7.2-4.4.9-6.3 2.8-7.2 7.2-.9-4.4-2.8-6.3-7.2-7.2 4.4-.9 6.3-2.8 7.2-7.2z", 2.4)}
      {soft("M18.8 16c.35 1.7 1.1 2.45 2.8 2.8-1.7.35-2.45 1.1-2.8 2.8-.35-1.7-1.1-2.45-2.8-2.8 1.7-.35 2.45-1.1 2.8-2.8z", 1.4)}
    </>
  ),
} as const satisfies Record<string, ReactNode>;

export type IconName = keyof typeof glyphs;

type Props = { name: IconName; size?: number; className?: string };

/** Decorative (`aria-hidden`): label the control that holds it instead. */
export function Icon({ name, size = 20, className }: Props) {
  return (
    <svg
      width={size}
      height={size}
      viewBox="0 0 24 24"
      fill="currentColor"
      fillRule="evenodd"
      strokeLinecap="round"
      strokeLinejoin="round"
      className={className}
      aria-hidden="true"
      focusable="false"
    >
      {glyphs[name]}
    </svg>
  );
}

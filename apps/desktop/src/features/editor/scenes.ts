import type { SceneBackground } from "../../ipc";

/** Small copies of the wallpapers (made with them by `tools/wallpapers`), by name. */
const previews = new Map(
  Object.entries(
    import.meta.glob<string>("../../assets/wallpapers/*.jpg", { eager: true, query: "?url", import: "default" }),
  ).map(([path, url]) => [path.replace(/^.*\/|\.jpg$/g, ""), url]),
);

export type Preset = { name: string; background: SceneBackground };

const gradient = (name: string, angle: number, ...colors: string[]): Preset => ({
  name,
  background: {
    kind: "gradient",
    angle,
    stops: colors.map((color, i) => ({ color, position: Math.round((i * 1000) / (colors.length - 1)) })),
  },
});
const solid = (name: string, color: string): Preset => ({ name, background: { kind: "solid", color } });

export const gradients: readonly Preset[] = [
  gradient("Iris", 135, "#3A1FB0", "#8B5CF6", "#F3A6C8"),
  gradient("Lagoon", 135, "#0B4DBA", "#25B7D3", "#B8F2D8"),
  gradient("Ember", 145, "#4A0D2B", "#D9432F", "#FFB45C"),
  gradient("Meadow", 135, "#0E6B4F", "#4CC38A", "#E3F59B"),
  gradient("Peony", 135, "#A3175E", "#F0568C", "#FFC2A8"),
  gradient("Fjord", 120, "#1B2A6B", "#4F8FE6", "#BFE3F5"),
  gradient("Apricot", 135, "#F26B4E", "#FFC46B"),
  gradient("Heather", 135, "#5B3FA6", "#C9A7F0"),
  gradient("Glacier", 160, "#7FC8F8", "#EAF6FF"),
  gradient("Citrus", 135, "#F2B705", "#F7F08A"),
  gradient("Mint", 135, "#9BE8D0", "#E5FBF3"),
  gradient("Blush", 135, "#FFD0DC", "#FFF1E6"),
  gradient("Lilac", 135, "#CFC4FF", "#F3EEFF"),
  gradient("Chalk", 180, "#FAFAF8", "#D3D7DD"),
  gradient("Graphite", 160, "#4A4E58", "#15161A"),
  gradient("Midnight", 135, "#0B0B0F", "#1E2A44"),
  gradient("Abyss", 135, "#03222E", "#137A7F"),
  gradient("Amethyst", 135, "#4C1FD1", "#B066FF"),
  gradient("Garnet", 135, "#3D0716", "#C2214A"),
  gradient("Moss", 135, "#16352B", "#7FA66A"),
];

export const solids: readonly Preset[] = [
  solid("Black", "#000000"),
  solid("Charcoal", "#18181B"),
  solid("Slate", "#334155"),
  solid("Silver", "#C9CDD3"),
  solid("White", "#FFFFFF"),
  solid("Violet", "#6F4EF2"),
  solid("Blue", "#2F7CF6"),
  solid("Teal", "#149A94"),
  solid("Green", "#2E9E5B"),
  solid("Yellow", "#F5C542"),
  solid("Orange", "#F0803C"),
  solid("Red", "#D93F4C"),
  solid("Pink", "#EE7FB0"),
  solid("Lavender", "#CFC4FF"),
  solid("Sky", "#BFE3F5"),
];

/** The same background in CSS (angles have the same meaning in both; wallpapers are small copies). */
export function toCss(b: SceneBackground): string {
  if (b.kind === "solid") return b.color;
  // Read from the project: `useBackgroundCss`.
  if (b.kind === "image") return "#000000";
  if (b.kind === "wallpaper") {
    const url = previews.get(b.name);
    return url === undefined ? "#000000" : `url("${url}") center / cover`;
  }
  const stops = b.stops.map((s) => `${s.color} ${(s.position / 10).toString()}%`).join(", ");
  return `linear-gradient(${b.angle.toString()}deg, ${stops})`;
}

export function sameBackground(a: SceneBackground, b: SceneBackground): boolean {
  if (a.kind === "image" || b.kind === "image") {
    return a.kind === "image" && b.kind === "image" && a.path === b.path;
  }
  if (a.kind === "wallpaper" || b.kind === "wallpaper") {
    return a.kind === "wallpaper" && b.kind === "wallpaper" && a.name === b.name;
  }
  return toCss(a).toLowerCase() === toCss(b).toLowerCase();
}

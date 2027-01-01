import { useEffect, useState } from "react";

import { t } from "../../i18n";
import { call, commands } from "../../ipc";
import { badges, POINTS, type Badge, type Tier } from "./badges";

const COLOURS: Record<Tier, string> = { bronze: "#d08b4c", silver: "#cfd6e4", gold: "#ffcc33", legend: "#c77dff" };
const NAMES: Record<Tier, string> = { bronze: t("Bronze"), silver: t("Silver"), gold: t("Gold"), legend: t("Legendary") };
const LEVEL = 60;
const filters = [
  { id: "all", label: t("All") },
  { id: "unlocked", label: t("Unlocked") },
  { id: "locked", label: t("Locked") },
] as const;

const STORE = "achievements";
/** When each badge was first seen earned, in milliseconds since 1970. */
type Earned = Record<string, number>;

/** What was earned stays earned, even once the files are deleted. */
function remembered(): Earned {
  try {
    const saved: unknown = JSON.parse(localStorage.getItem(STORE) ?? "{}");
    // The first version kept only a list of names.
    if (Array.isArray(saved)) return Object.fromEntries(saved.map((id) => [String(id), 0]));
    return typeof saved === "object" && saved !== null ? (saved as Earned) : {};
  } catch {
    return {};
  }
}

export function AchievementsView({ onError }: { onError: (e: unknown) => void }) {
  const [list, setList] = useState<Badge[]>(() => badges([]));
  const [earned, setEarned] = useState(remembered);
  const [fresh, setFresh] = useState<Badge[]>([]);
  const [filter, setFilter] = useState<(typeof filters)[number]["id"]>("all");

  useEffect(() => {
    call(commands.listMedia())
      .then((items) => {
        const now = badges(items);
        const all = remembered();
        const unlocked = now.filter((b) => b.have >= b.need && !(b.id in all));
        for (const b of unlocked) all[b.id] = Date.now();
        localStorage.setItem(STORE, JSON.stringify(all));
        setList(now);
        setEarned(all);
        setFresh(unlocked);
      })
      .catch(onError);
    // Once: `onError` is a new function on every draw.
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, []);

  const done = list.filter((b) => b.id in earned);
  const points = done.reduce((sum, b) => sum + POINTS[b.tier], 0);
  // The locked badge that is closest to done.
  const next = list.filter((b) => !(b.id in earned)).sort((a, b) => b.have / b.need - a.have / a.need)[0];
  const shown = list.filter((b) => filter === "all" || (b.id in earned) === (filter === "unlocked"));

  return (
    <div className="flex h-full flex-col gap-4 overflow-y-auto px-8 pt-4 pb-6">
      <div className="flex flex-wrap items-center gap-2">
        <h1 className="mr-auto text-3xl font-bold text-fg">{t("Achievements")}</h1>
        {filters.map(({ id, label }) => (
          <button
            key={id}
            type="button"
            aria-pressed={filter === id}
            onClick={() => {
              setFilter(id);
            }}
            className="rounded-full bg-panel px-4 py-2 text-sm font-semibold text-fg-muted aria-pressed:bg-accent aria-pressed:text-white"
          >
            {label}
          </button>
        ))}
      </div>

      {fresh.length > 0 && (
        <button
          type="button"
          onClick={() => {
            setFresh([]);
          }}
          className="settings-panel shrink-0 rounded-card bg-accent px-5 py-3 text-left font-bold text-white shadow-[0_0_30px_rgb(var(--glow)/0.6)]"
        >
          🎉 {t("New achievement")}: {fresh.map((b) => `${b.icon} ${b.title}`).join(", ")}
        </button>
      )}

      <div className="grid shrink-0 grid-cols-2 gap-4">
        <section className="flex items-center gap-4 rounded-card bg-panel p-4 ring-1 ring-fg/10">
          <div
            className="flex size-20 shrink-0 items-center justify-center rounded-full"
            style={{ background: `conic-gradient(var(--color-brand-from) ${(((points % LEVEL) / LEVEL) * 360).toString()}deg, var(--color-raised) 0)` }}
          >
            <span className="flex size-16 items-center justify-center rounded-full bg-bg text-2xl font-bold text-fg">
              {Math.floor(points / LEVEL) + 1}
            </span>
          </div>
          <div>
            <p className="text-lg font-bold text-fg">
              {t("Level")} {Math.floor(points / LEVEL) + 1}
            </p>
            <p className="text-sm text-fg-muted">
              {points} XP · {done.length} / {list.length}
            </p>
          </div>
        </section>
        {next && (
          <section className="flex items-center gap-4 rounded-card bg-panel p-4 ring-1 ring-fg/10">
            <span className="text-5xl">{next.icon}</span>
            <div className="min-w-0 flex-1">
              <p className="text-xs font-bold text-accent-text">{t("Next up")}</p>
              <p className="truncate font-bold text-fg">{next.title}</p>
              <Bar badge={next} />
            </div>
          </section>
        )}
      </div>

      <div className="grid grid-cols-[repeat(auto-fill,minmax(200px,1fr))] gap-4">
        {shown.map((b) => {
          const got = b.id in earned;
          const colour = COLOURS[b.tier];
          return (
            <article
              key={b.id}
              className="flex flex-col items-center gap-2 rounded-card bg-panel p-4 text-center ring-1 ring-fg/10 transition-transform hover:-translate-y-1"
              style={got ? { boxShadow: `0 0 0 1px ${colour}, 0 0 26px ${colour}55` } : undefined}
            >
              <span className="text-[11px] font-bold tracking-widest uppercase" style={{ color: colour }}>
                {NAMES[b.tier]} · {POINTS[b.tier]} XP
              </span>
              <span className={`text-5xl ${got ? "" : "opacity-35 grayscale"}`}>{b.icon}</span>
              <h2 className="text-sm font-bold text-fg">{b.title}</h2>
              <p className="text-xs text-fg-muted">{b.detail}</p>
              <div className="mt-auto w-full">
                {got ? (
                  <p className="text-xs font-semibold text-accent-text">
                    ✓ {t("Unlocked")}
                    {earned[b.id] ? ` · ${new Date(earned[b.id] ?? 0).toLocaleDateString()}` : ""}
                  </p>
                ) : (
                  <Bar badge={b} />
                )}
              </div>
            </article>
          );
        })}
      </div>
    </div>
  );
}

function Bar({ badge }: { badge: Badge }) {
  return (
    <div className="flex items-center gap-2">
      <div className="h-1.5 flex-1 overflow-hidden rounded-full bg-raised">
        <div className="h-full rounded-full bg-accent" style={{ width: `${((badge.have / badge.need) * 100).toString()}%` }} />
      </div>
      <span className="text-xs text-fg-muted">
        {badge.have} / {badge.need}
      </span>
    </div>
  );
}

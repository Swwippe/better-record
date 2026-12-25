import { useCallback, useEffect, useRef, useState } from "react";
import { describeError, onViewportError, onViewportStats, setSyncResize, type ViewportStats } from "./ipc";
import { useNativeViewport } from "./useNativeViewport";

const CHECKS = [
  "Live-resize from every edge and corner: orange border stays exactly on the slot edges.",
  "Centre checkerboard stays crisp while resizing (grey or moire means a stretched frame).",
  "Drag the window between a 100 % and a 150 % monitor, then resize on each.",
  "Maximize, restore, minimize, restore: no frozen frame, no black flash.",
  "Toggle the sidebar, with and without animation: the viewport follows the panel.",
  "Compare stale frames with lock-step resize on and off.",
];

export function App() {
  const slot = useRef<HTMLDivElement>(null);
  const [sidebarOpen, setSidebarOpen] = useState(true);
  const [animate, setAnimate] = useState(false);
  const [lockstep, setLockstep] = useState(true);
  const [stats, setStats] = useState<ViewportStats | null>(null);
  const [error, setError] = useState<string | null>(null);
  const [peaks, setPeaks] = useState({ stale: 0, timeouts: 0, hitches: 0 });

  const reportError = useCallback((message: string) => setError(message), []);
  useNativeViewport(slot, reportError);

  useEffect(() => {
    const subscriptions = [
      onViewportStats((s) => {
        setStats(s);
        setPeaks((p) => ({
          stale: p.stale + s.staleFrames,
          timeouts: p.timeouts + s.syncTimeouts,
          hitches: p.hitches + s.hitches,
        }));
      }),
      onViewportError(reportError),
    ];
    return () => {
      for (const s of subscriptions) void s.then((unlisten) => unlisten());
    };
  }, [reportError]);

  const toggleLockstep = () => {
    const next = !lockstep;
    setLockstep(next);
    setSyncResize(next).catch((err: unknown) => reportError(describeError(err)));
  };

  return (
    <div className={`shell${sidebarOpen ? "" : " shell--collapsed"}${animate ? " shell--animated" : ""}`}>
      <header className="topbar">
        <span className="topbar__title">Viewport spike</span>
        <div className="topbar__actions">
          <Toggle label="Sidebar" on={sidebarOpen} onChange={() => setSidebarOpen((v) => !v)} />
          <Toggle label="Animate panels" on={animate} onChange={() => setAnimate((v) => !v)} />
          <Toggle label="Lock-step resize" on={lockstep} onChange={toggleLockstep} />
          <button
            type="button"
            className="button"
            onClick={() => setPeaks({ stale: 0, timeouts: 0, hitches: 0 })}
          >
            Reset counters
          </button>
        </div>
      </header>

      <aside className="sidebar">
        <h2 className="section-label">Frame pacing</h2>
        <dl className="metrics">
          <Metric label="FPS" value={stats ? stats.fps.toFixed(1) : "–"} />
          <Metric label="p50" value={ms(stats?.p50Ms)} />
          <Metric label="p95" value={ms(stats?.p95Ms)} />
          <Metric label="p99" value={ms(stats?.p99Ms)} />
          <Metric label="max" value={ms(stats?.maxMs)} />
        </dl>
        <h2 className="section-label">Since reset</h2>
        <dl className="metrics">
          <Metric label="Hitches" value={String(peaks.hitches)} warn={peaks.hitches > 0} />
          <Metric label="Stale frames" value={String(peaks.stale)} warn={peaks.stale > 0} />
          <Metric label="Sync timeouts" value={String(peaks.timeouts)} warn={peaks.timeouts > 0} />
          <Metric label="Device rebuilds" value={String(stats?.deviceRecoveries ?? 0)} />
        </dl>
        <h2 className="section-label">Surface</h2>
        <dl className="metrics">
          <Metric label="Size" value={stats ? `${stats.width} × ${stats.height}` : "–"} />
          <Metric label="Scale" value={stats ? `${(stats.scale * 100).toFixed(0)} %` : "–"} />
          <Metric label="CSS dpr" value={`${(window.devicePixelRatio * 100).toFixed(0)} %`} />
        </dl>
        <p className="sidebar__note">{stats?.adapter ?? "Waiting for the render thread"}</p>
        <p className="sidebar__note">{stats?.presentMode ?? ""}</p>
        {error && <p className="sidebar__error">{error}</p>}
      </aside>

      <main className="stage">
        <div ref={slot} className="stage__slot" />
      </main>

      <footer className="timeline">
        <h2 className="section-label">Manual checks</h2>
        <ol className="checks">
          {CHECKS.map((c) => (
            <li key={c}>{c}</li>
          ))}
        </ol>
      </footer>
    </div>
  );
}

function ms(v: number | undefined): string {
  return v === undefined ? "–" : `${v.toFixed(2)} ms`;
}

function Metric({ label, value, warn = false }: { label: string; value: string; warn?: boolean }) {
  return (
    <div className="metric">
      <dt>{label}</dt>
      <dd className={warn ? "metric__value metric__value--warn" : "metric__value"}>{value}</dd>
    </div>
  );
}

function Toggle({ label, on, onChange }: { label: string; on: boolean; onChange: () => void }) {
  return (
    <button type="button" role="switch" aria-checked={on} className="toggle" onClick={onChange}>
      <span className="toggle__track" aria-hidden="true">
        <span className="toggle__thumb" />
      </span>
      {label}
    </button>
  );
}

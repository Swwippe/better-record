import { Logo } from "../../ui/Logo";

/** The pop-up saying a clip was saved: see `clips.rs`. */
export function ToastPage({ name }: { name: string }) {
  return (
    <div className="flex h-screen items-center gap-3 overflow-hidden rounded-2xl border border-accent bg-bg px-4">
      <Logo size={44} />
      <div className="min-w-0">
        <p className="text-sm font-bold">{(window as { clipTitle?: string }).clipTitle}</p>
        <p className="truncate text-xs opacity-70">{name}</p>
      </div>
    </div>
  );
}

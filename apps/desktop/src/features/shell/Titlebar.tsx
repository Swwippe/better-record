import { getCurrentWindow } from "@tauri-apps/api/window";
import type { ReactNode } from "react";

import { Icon, type IconName } from "../../ui";
import { t } from "../../i18n";
import { isMac } from "../../lib/system";

type Props = { children: ReactNode; center?: ReactNode; actions?: ReactNode };

/**
 * The window's title bar, drawn by the page: drag to move, double-click to
 * maximize. macOS puts its own three buttons over its left end.
 */
export function Titlebar({ children, center, actions }: Props) {
  const appWindow = getCurrentWindow();
  return (
    <header
      data-tauri-drag-region
      className={`relative z-10 grid h-titlebar shrink-0 grid-cols-[1fr_auto_1fr] items-center gap-4 pr-4 ${isMac ? "pl-24" : "pl-4"}`}
    >
      <div data-tauri-drag-region className="flex min-w-0 items-center gap-3">
        {children}
      </div>
      {center ?? <span data-tauri-drag-region />}
      <div data-tauri-drag-region className="flex items-center justify-end gap-3">
        {actions}
        {!isMac && (
          <div className="flex gap-1">
            <WindowButton icon="minimize" label={t("Minimize")} onClick={() => void appWindow.minimize()} />
            <WindowButton icon="maximize" label={t("Maximize or restore")} onClick={() => void appWindow.toggleMaximize()} />
            <WindowButton icon="close" label={t("Close")} onClick={() => void appWindow.close()} />
          </div>
        )}
      </div>
    </header>
  );
}

function WindowButton({ icon, label, onClick }: { icon: IconName; label: string; onClick: () => void }) {
  return (
    <button
      type="button"
      aria-label={label}
      title={label}
      onClick={onClick}
      className="flex size-8 items-center justify-center rounded-full text-fg-subtle transition-colors duration-200 hover:bg-fg/10 hover:text-fg"
    >
      <Icon name={icon} size={16} />
    </button>
  );
}

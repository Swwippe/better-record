import { AnimatePresence, motion } from "motion/react";

import { formatClock } from "../../lib/time";
import { cn, Icon, spring, type IconName } from "../../ui";
import type { RecorderState } from "../recording/useRecorder";
import { t } from "../../i18n";

export type Page = "library" | "clips" | "achievements" | "record" | "settings";

type Tab = Exclude<Page, "record">;

const tabs: readonly { page: Tab; label: string; icon: IconName }[] = [
  { page: "library", label: t("Library"), icon: "home" },
  { page: "clips", label: t("Clips"), icon: "play" },
  { page: "achievements", label: t("Achievements"), icon: "sparkle" },
  { page: "settings", label: t("Settings"), icon: "settings" },
];

type Props = { page: Page; onNavigate: (page: Page) => void; recorder: RecorderState };

/** The floating navigation: icons only, with a selection that slides between them. */
export function TopNav({ page, onNavigate, recorder }: Props) {
  const live = recorder.status === "recording" || recorder.status === "stopping";
  return (
    <div className="flex items-center gap-2">
      <nav aria-label={t("Main")} className="flex items-center gap-1 rounded-full bg-panel p-1">
        {tabs.map(({ page: target, label, icon }) => {
          const active = target === page;
          return (
            <motion.button
              key={target}
              type="button"
              aria-label={label}
              title={label}
              aria-current={active ? "page" : undefined}
              whileTap={{ scale: 0.88 }}
              transition={spring}
              onClick={() => {
                onNavigate(target);
              }}
              className={cn(
                "relative flex h-10 w-14 items-center justify-center rounded-full transition-colors duration-300",
                active ? "text-fg" : "text-fg-subtle hover:text-fg",
              )}
            >
              {active && (
                <motion.span layoutId="nav-selection" transition={spring} className="absolute inset-0 rounded-full bg-active" />
              )}
              <Icon name={icon} size={25} className="relative" />
            </motion.button>
          );
        })}
      </nav>
      <AnimatePresence>
        {live && (
          <motion.button
            type="button"
            aria-label={t("Show the recording in progress")}
            initial={{ opacity: 0, scale: 0.8 }}
            animate={{ opacity: 1, scale: 1 }}
            exit={{ opacity: 0, scale: 0.8 }}
            transition={spring}
            onClick={() => {
              onNavigate("record");
            }}
            className="flex h-12 items-center gap-2.5 rounded-full bg-record/15 px-4 text-sm font-semibold text-fg tabular"
          >
            <span className="size-2.5 animate-pulse rounded-full bg-record" />
            {formatClock(recorder.elapsedMs)}
          </motion.button>
        )}
      </AnimatePresence>
    </div>
  );
}

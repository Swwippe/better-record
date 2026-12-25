import { AnimatePresence, motion } from "motion/react";
import { useEffect, useState, type ReactNode } from "react";

import { t } from "../../i18n";
import { commands } from "../../ipc";
import { formatShortcut } from "../../lib/keys";
import { isMac } from "../../lib/system";
import { appear, Button, cn, spring } from "../../ui";
import { ChooseScene, EditScene, RecordScene, ShareScene, WelcomeScene } from "./scenes";

type Step = { title: string; text: string; scene: ReactNode };

type Props = {
  /** The tour is over, or was skipped. */
  onDone: () => void;
  onRecord: () => void;
};

/** How the app is used, in five pages: shown at the first start, and from the settings. */
export function TourView({ onDone, onRecord }: Props) {
  const [at, setAt] = useState(0);
  const [keys, setKeys] = useState<string | null>(null);
  useEffect(() => {
    void commands.recordShortcut().then(setKeys);
  }, []);

  const choose = t("Pick a screen or a single window. Your microphone, the computer's sound and your webcam are up to you.");
  const record = t("After a countdown, a small bar shows the time, with pause and stop.");
  const steps: readonly Step[] = [
    {
      title: t("Welcome to Better Record"),
      text: t("Record your screen, and the video comes out already edited. Here is how it works."),
      scene: <WelcomeScene />,
    },
    {
      title: t("Choose what to record"),
      text: isMac ? `${choose} ${t("The first time, macOS asks for your permission.")}` : choose,
      scene: <ChooseScene />,
    },
    {
      title: t("Record"),
      text: keys ? `${record} ${t("{keys} also starts and stops, from any app.", { keys: formatShortcut(keys) })}` : record,
      scene: <RecordScene />,
    },
    {
      title: t("The zooms are already there"),
      text: t("The video follows your clicks and what you type. In the editor, change the zooms, the background, the cursor, the cuts and the sound."),
      scene: <EditScene />,
    },
    {
      title: t("Export and share"),
      text: t("Save an MP4, wide or vertical, or get a link with your own Google Drive or Dropbox."),
      scene: <ShareScene />,
    },
  ];
  const last = steps.length - 1;
  const step = steps[at];

  useEffect(() => {
    const onKeyDown = (e: KeyboardEvent) => {
      if (e.key === "ArrowRight") setAt((n) => Math.min(n + 1, last));
      else if (e.key === "ArrowLeft") setAt((n) => Math.max(n - 1, 0));
      else if (e.key === "Escape") onDone();
    };
    window.addEventListener("keydown", onKeyDown);
    return () => {
      window.removeEventListener("keydown", onKeyDown);
    };
  }, [last, onDone]);

  if (!step) return null;
  return (
    <section aria-label={t("Tutorial")} className="flex h-full flex-col items-center justify-center gap-7 overflow-y-auto px-8 pt-2 pb-10">
      <AnimatePresence mode="wait" initial={false}>
        <motion.div
          key={at}
          initial={{ opacity: 0, x: 24 }}
          animate={{ opacity: 1, x: 0 }}
          exit={{ opacity: 0, x: -24, transition: { duration: 0.14 } }}
          transition={appear}
          className="flex w-full max-w-160 flex-col items-center gap-7 text-center"
        >
          <div aria-hidden="true" className="relative aspect-video w-full max-w-[min(100%,72vh)] overflow-hidden rounded-card bg-panel">
            {step.scene}
          </div>
          <div aria-live="polite" className="flex min-h-28 flex-col gap-2">
            <h1 className="text-[32px] leading-10 font-bold tracking-[-0.03em] text-fg">{step.title}</h1>
            <p className="mx-auto max-w-130 text-base text-balance text-fg-muted">{step.text}</p>
          </div>
        </motion.div>
      </AnimatePresence>

      <div className="grid w-full max-w-160 shrink-0 grid-cols-[minmax(0,1fr)_auto_minmax(0,1fr)] items-center">
        <div className="justify-self-start">
          {at === 0 ? (
            <Button variant="ghost" onClick={onDone}>
              {t("Skip")}
            </Button>
          ) : (
            <Button
              variant="ghost"
              icon="chevronLeft"
              onClick={() => {
                setAt(at - 1);
              }}
            >
              {t("Back")}
            </Button>
          )}
        </div>
        <div className="flex gap-1">
          {steps.map(({ title }, i) => (
            <button
              key={title}
              type="button"
              aria-label={title}
              aria-current={i === at ? "step" : undefined}
              onClick={() => {
                setAt(i);
              }}
              className="flex h-6 items-center px-1"
            >
              <motion.span
                animate={{ width: i === at ? 24 : 8 }}
                transition={spring}
                className={cn("block h-2 rounded-full transition-colors", i === at ? "bg-fg" : "bg-active")}
              />
            </button>
          ))}
        </div>
        <div className="flex gap-2 justify-self-end">
          {at < last ? (
            <Button
              variant="primary"
              onClick={() => {
                setAt(at + 1);
              }}
            >
              {t("Next")}
            </Button>
          ) : (
            <>
              <Button variant="ghost" onClick={onDone}>
                {t("Later")}
              </Button>
              <Button variant="primary" icon="record" onClick={onRecord}>
                {t("First recording")}
              </Button>
            </>
          )}
        </div>
      </div>
    </section>
  );
}

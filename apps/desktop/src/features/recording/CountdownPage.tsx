import { AnimatePresence, motion } from "motion/react";
import { useEffect, useState } from "react";
import { t } from "../../i18n";

/**
 * The page of the small window over what is about to be recorded. `endsAt` is
 * when the recording starts, in milliseconds since 1970, after `seconds`.
 */
export function CountdownPage({ endsAt, seconds }: { endsAt: number; seconds: number }) {
  const left = () => Math.min(Math.max(Math.ceil((endsAt - Date.now()) / 1000), 1), seconds);
  const [count, setCount] = useState(left);
  useEffect(() => {
    const timer = setInterval(() => {
      setCount(left());
    }, 30);
    return () => {
      clearInterval(timer);
    };
  });
  return (
    <div className="flex h-full items-center justify-center" role="timer" aria-label={t("The recording is about to start")}>
      <div className="relative flex size-[80vmin] items-center justify-center rounded-full bg-bg/85">
        <AnimatePresence initial={false}>
          <motion.span
            key={count}
            initial={{ opacity: 0, scale: 1.6 }}
            animate={{ opacity: 1, scale: 1 }}
            exit={{ opacity: 0, scale: 0.5 }}
            transition={{ duration: 0.28, ease: [0.2, 0.8, 0.2, 1] }}
            className="absolute text-[42vmin] leading-none font-bold text-fg tabular"
          >
            {count}
          </motion.span>
        </AnimatePresence>
      </div>
    </div>
  );
}

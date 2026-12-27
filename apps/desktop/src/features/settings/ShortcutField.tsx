import { useEffect, useState } from "react";

import { call, commands } from "../../ipc";
import { formatShortcut, shortcutOf } from "../../lib/keys";
import { Button } from "../../ui";
import { t } from "../../i18n";

/** The recording shortcut: a click, then the keys. Escape gives up, Backspace removes it. */
export function ShortcutField({ onError, replay = false, screenshot = false }: { onError: (e: unknown) => void; replay?: boolean; screenshot?: boolean }) {
  const [keys, setKeys] = useState<string | null>(null);
  const [listening, setListening] = useState(false);

  useEffect(() => {
    const read = screenshot ? commands.screenshotShortcut : replay ? commands.replayShortcut : commands.recordShortcut;
    void read().then(setKeys);
  }, [replay, screenshot]);

  // The current shortcut must reach this page while another is chosen.
  useEffect(() => {
    if (!listening) return;
    let next = keys;
    void commands.ignoreRecordShortcut();
    const done = () => {
      setListening(false);
    };
    const onKeyDown = (e: KeyboardEvent) => {
      e.preventDefault();
      e.stopPropagation();
      const pressed = shortcutOf(e);
      if (pressed !== null) next = pressed;
      else if (e.key === "Backspace") next = null;
      else if (e.key !== "Escape") return;
      done();
    };
    window.addEventListener("keydown", onKeyDown, true);
    window.addEventListener("blur", done);
    return () => {
      window.removeEventListener("keydown", onKeyDown, true);
      window.removeEventListener("blur", done);
      call((screenshot ? commands.setScreenshotShortcut : replay ? commands.setReplayShortcut : commands.setRecordShortcut)(next))
        .then(() => {
          setKeys(next);
          // The badge shows the replay keys.
          window.dispatchEvent(new Event("shortcut-changed"));
        })
        .catch(onError);
    };
    // Only when it starts and stops listening.
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [listening]);

  return (
    <Button
      size="sm"
      aria-label={screenshot ? t("Screenshot shortcut") : replay ? t("Instant replay shortcut") : t("Recording shortcut")}
      onClick={() => {
        setListening(true);
      }}
    >
      {listening ? t("Press the keys") : keys ? formatShortcut(keys) : t("None")}
    </Button>
  );
}

import { useState } from "react";

import { t } from "../../i18n";
import { chooseSound, chosenSound, keepFile, playSound, sounds, type SaveSound } from "../../ui/saveSound";

/** The choice of the noise made on save, and of one's own file. */
export function SoundChoice() {
  const [sound, setSound] = useState(chosenSound);
  const [refused, setRefused] = useState(false);
  const names: Record<SaveSound, string> = {
    off: t("Off"),
    airhorn: "📣 Airhorn",
    tada: "🎉 Ta-da",
    boing: "🤸 Boing",
    coin: "🪙 Coin",
    custom: t("My own file"),
  };
  const pick = (next: SaveSound) => {
    chooseSound(next);
    setSound(next);
    void playSound(next);
  };
  return (
    <div className="flex flex-col items-end gap-1">
      <select
        aria-label={t("Save sound")}
        value={sound}
        onChange={(e) => {
          pick(e.target.value as SaveSound);
        }}
        className="rounded-lg bg-raised px-3 py-1.5 text-sm text-fg"
      >
        {sounds.map((s) => (
          <option key={s} value={s}>
            {names[s]}
          </option>
        ))}
      </select>
      {sound === "custom" && (
        <input
          type="file"
          accept="audio/*"
          aria-label={t("My own file")}
          className="w-52 text-xs text-fg-muted"
          onChange={(e) => {
            const file = e.target.files?.[0];
            if (!file) return;
            void keepFile(file).then((kept) => {
              setRefused(!kept);
              if (kept) void playSound("custom");
            });
          }}
        />
      )}
      {refused && <span className="text-xs text-accent-text">{t("Use a sound file under 1.5 MB.")}</span>}
    </div>
  );
}

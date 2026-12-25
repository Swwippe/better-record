import { useState } from "react";

import type { Appearance } from "../../ipc";
import { sameStyle, savedStyle, saveStyle, withStyle } from "../../lib/style";
import { Button } from "../../ui";
import { t } from "../../i18n";

type Props = { appearance: Appearance; onChange: (appearance: Appearance) => void };

/** Keeps this look for the next recordings. */
export function StyleSection({ appearance, onChange }: Props) {
  const [style, setStyle] = useState(() => savedStyle());
  const keep = (value: Appearance | null) => {
    saveStyle(value);
    setStyle(savedStyle());
  };
  const same = style !== null && sameStyle(appearance, style);
  return (
    <>
      <p className="text-xs text-fg-subtle">
        {style ? t("New recordings start with your style.") : t("Keep this look, its format and its cursor for your next recordings.")}
      </p>
      <div className="flex flex-col gap-2">
        {style && !same && (
          <Button icon="sparkle" onClick={() => { onChange(withStyle(appearance, style)); }}>
            {t("Apply my style")}
          </Button>
        )}
        {!same && (
          <Button icon="check" onClick={() => { keep(appearance); }}>
            {style ? t("Replace my style with this one") : t("Save as my style")}
          </Button>
        )}
        {style && (
          <Button variant="ghost" onClick={() => { keep(null); }}>
            {t("Forget my style")}
          </Button>
        )}
      </div>
    </>
  );
}

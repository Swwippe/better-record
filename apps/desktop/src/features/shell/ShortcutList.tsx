import { withKeys } from "../../lib/keys";
import { t } from "../../i18n";

const editor = [
  [t("Play or pause"), t("Space")],
  [t("One image back or forward"), "← →"],
  [t("One second back or forward"), "Shift + ← →"],
  [t("Start or end"), `${t("Home")} / ${t("End")}`],
  [t("Add a zoom"), "Z"],
  [t("Split at playhead"), "S"],
  [t("Delete the selection"), t("Del")],
  [t("Undo"), "Ctrl+Z"],
  [t("Redo"), "Ctrl+Y"],
  [t("Export"), "Ctrl+E"],
] as const;
const library = [
  [t("New recording"), "Ctrl+N"],
  [t("Search recordings"), "Ctrl+F"],
] as const;

/** The keys of the app: those of the editor, or all of them. */
export function ShortcutList({ all = false }: { all?: boolean }) {
  return (
    <dl className="flex flex-col divide-y divide-fg/[0.07]">
      {[...(all ? library : []), ...editor].map(([what, keys]) => (
        <div key={what} className="flex items-center justify-between gap-4 py-2.5 text-xs">
          <dt className="text-fg-muted">{what}</dt>
          <dd>
            <kbd className="rounded-sm bg-raised px-2 py-1 font-sans font-semibold whitespace-nowrap text-fg">
              {withKeys(keys).replace(/(\w)\+(?=\w)/g, "$1 + ")}
            </kbd>
          </dd>
        </div>
      ))}
    </dl>
  );
}

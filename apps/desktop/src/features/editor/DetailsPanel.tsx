import type { ProjectInfo } from "../../ipc";
import { editedDuration } from "../../lib/clips";
import { formatDate, formatDuration } from "../../lib/time";
import { ShortcutList } from "../shell/ShortcutList";
import { Badge, Button, Field, Panel } from "../../ui";
import { t } from "../../i18n";

type Props = { project: ProjectInfo; onReveal: () => void };

/** What was recorded, and where the recording is. */
export function DetailsPanel({ project, onReveal }: Props) {
  const clicks = project.events.filter((e) => e.kind === "click").length;
  const shortcuts = project.events.length - clicks;
  return (
    <Panel title={t("Details")} className="h-full" action={project.recovered ? <Badge tone="warning">{t("Recovered")}</Badge> : undefined}>
      <dl className="flex flex-col divide-y divide-line">
        <div className="pb-2">
          <Field label={t("Source")}>{project.source}</Field>
          <Field label={t("Recorded")}>{formatDate(project.createdAt)}</Field>
          <Field label={t("Length")}>{formatDuration(editedDuration(project.clips))}</Field>
        </div>
        <div className="py-2">
          <Field label={t("Resolution")}>
            {project.width} × {project.height}
          </Field>
          <Field label={t("Frame rate")}>{project.fps} {t("fps")}</Field>
          <Field label={t("Decoding")}>{project.hardwareDecoding ? t("Hardware") : t("Software")}</Field>
        </div>
        <div className="py-2">
          <Field label={t("Clicks")}>{clicks}</Field>
          <Field label={t("Shortcuts")}>{shortcuts}</Field>
        </div>
      </dl>
      {project.recovered && (
        <p className="pt-2 text-2xs leading-4 text-fg-subtle">
          {t("The app stopped during this recording. Everything that reached the disk was kept.")}
        </p>
      )}
      <h3 className="pt-5 pb-1 text-sm font-semibold text-fg">{t("Keyboard")}</h3>
      <ShortcutList />
      <div className="mt-auto flex flex-col gap-2 pt-4">
        <p className="truncate text-2xs text-fg-faint" title={project.path}>
          {project.path}
        </p>
        <Button icon="folder" size="sm" onClick={onReveal}>
          {t("Show in folder")}
        </Button>
      </div>
    </Panel>
  );
}

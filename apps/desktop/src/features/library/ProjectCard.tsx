import { motion } from "motion/react";
import { useState } from "react";

import { call, commands, describe, type ProjectSummary } from "../../ipc";
import { formatDate, formatDuration } from "../../lib/time";
import { appear, Badge, cn, ConfirmDialog, Icon, Menu, Spinner, spring } from "../../ui";
import { useBackgroundCss } from "../editor/useBackgroundCss";
import { useThumbnail } from "./useThumbnail";
import { t } from "../../i18n";

type Props = {
  project: ProjectSummary;
  /** Place in the grid: cards appear one after the other. */
  index?: number;
  onOpen: (path: string) => void;
  /** Whether the card is selected; null when the library is not selecting. */
  selected?: boolean | null;
  onToggle?: (path: string) => void;
  /** The recording was renamed or deleted. */
  onChanged: () => void;
  onError: (message: string) => void;
};

const statusLabel = {
  complete: null,
  recovered: t("Recovered"),
  interrupted: t("Interrupted"),
  recording: null,
} as const;

/** A recording in the library grid: its thumbnail, title, date and options. */
export function ProjectCard({ project, index = 0, onOpen, selected = null, onToggle, onChanged, onError }: Props) {
  const selecting = selected !== null;
  const live = project.status === "recording";
  const thumbnail = useThumbnail(project.path, project.durationMs, !live);
  const status = statusLabel[project.status];
  const [renaming, setRenaming] = useState(false);
  const [deleting, setDeleting] = useState(false);

  const run = (action: Promise<unknown>) => {
    action.then(onChanged).catch((e: unknown) => {
      onError(describe(e));
    });
  };
  const rename = (title: string) => {
    setRenaming(false);
    if (title !== "" && title !== project.title) run(call(commands.renameProject(project.path, title)));
  };

  return (
    <motion.article
      layout="position"
      initial={{ opacity: 0, y: 18 }}
      animate={{ opacity: 1, y: 0 }}
      transition={{ ...appear, delay: Math.min(index, 12) * 0.05, layout: spring }}
      className="flex min-w-0 flex-col gap-3"
    >
      <motion.button
        type="button"
        disabled={live}
        whileHover={{ scale: 1.02 }}
        whileTap={{ scale: 0.98 }}
        transition={spring}
        onClick={() => {
          if (selecting) onToggle?.(project.path);
          else onOpen(project.path);
        }}
        className={cn(
          "relative aspect-video w-full overflow-hidden rounded-xl bg-raised transition-opacity disabled:cursor-default",
          selected === false && "opacity-60 hover:opacity-100",
        )}
        aria-pressed={selected ?? undefined}
        aria-label={live ? t("{title}, recording", { title: project.title }) : t(selecting ? "Select {title}" : "Open {title}", { title: project.title })}
      >
        {live ? (
          <span className="flex size-full items-center justify-center gap-2 text-xs text-fg-muted">
            <span className="size-2 animate-pulse rounded-full bg-record" aria-hidden="true" />
            {t("Recording")}
          </span>
        ) : thumbnail.url ? (
          <Framed project={project} url={thumbnail.url} />
        ) : (
          <span className="flex size-full items-center justify-center text-fg-faint">
            {thumbnail.failed ? <span className="text-2xs">{t("No preview")}</span> : <Spinner size={14} />}
          </span>
        )}
        {!live && selecting && (
          <span
            aria-hidden="true"
            className={cn(
              "absolute top-2.5 left-2.5 flex size-6 items-center justify-center rounded-md",
              selected ? "bg-fg text-bg" : "bg-bg/60 ring-1 ring-fg/50 ring-inset",
            )}
          >
            {selected && <Icon name="check" size={16} />}
          </span>
        )}
        {!live && (
          <span className="absolute right-2.5 bottom-2.5">
            <Badge overlay>{formatDuration(project.durationMs)}</Badge>
          </span>
        )}
      </motion.button>

      <div className="flex min-w-0 flex-col gap-0.5 px-1">
        <div className="flex h-7 min-w-0 items-center gap-1">
          {renaming ? (
            <input
              autoFocus
              aria-label={t("Name")}
              defaultValue={project.title}
              maxLength={120}
              onFocus={(e) => {
                e.target.select();
              }}
              onBlur={(e) => {
                rename(e.target.value.trim());
              }}
              onKeyDown={(e) => {
                if (e.key === "Enter") e.currentTarget.blur();
                if (e.key === "Escape") setRenaming(false);
              }}
              className="-mx-2 h-7 w-full rounded-sm bg-fg/10 px-2 text-sm font-semibold text-fg outline-none"
            />
          ) : (
            <>
              <span className="min-w-0 flex-1 truncate text-sm font-semibold text-fg">{project.title}</span>
              {!live && !selecting && (
                <Menu
                  label={t("Options for {title}", { title: project.title })}
                  className="-mr-1.5 flex size-7 shrink-0 items-center justify-center rounded-full text-fg-subtle transition-all duration-300 hover:rotate-45 hover:bg-fg/10 hover:text-fg"
                  items={[
                    {
                      label: t("Rename"),
                      icon: "rename",
                      onSelect: () => {
                        setRenaming(true);
                      },
                    },
                    {
                      label: t("Show in folder"),
                      icon: "folder",
                      onSelect: () => {
                        call(commands.revealInFolder(project.path)).catch((e: unknown) => {
                          onError(describe(e));
                        });
                      },
                    },
                    {
                      label: t("Delete"),
                      icon: "trash",
                      danger: true,
                      onSelect: () => {
                        setDeleting(true);
                      },
                    },
                  ]}
                >
                  <Icon name="settings" size={19} />
                </Menu>
              )}
            </>
          )}
        </div>
        <span className="flex items-center gap-2 text-xs text-fg-subtle tabular">
          {formatDate(project.createdAt)}
          {status && <Badge tone="warning">{status}</Badge>}
        </span>
      </div>

      <ConfirmDialog
        open={deleting}
        title={t("Delete this recording?")}
        detail={t('"{title}" will be moved to the trash.', { title: project.title })}
        confirm={t("Delete")}
        onCancel={() => {
          setDeleting(false);
        }}
        onConfirm={() => {
          setDeleting(false);
          run(call(commands.deleteProject(project.path)));
        }}
      />
    </motion.article>
  );
}

/** The thumbnail in its scene: the same background, padding and corners as the preview. */
function Framed({ project, url }: { project: ProjectSummary; url: string }) {
  const { background, padding, cornerRadius, shadowOpacity } = project.appearance;
  const css = useBackgroundCss(project.path, background);
  const inset = `${(padding / 5).toString()}cqh`;
  return (
    <div className="[container-type:size] flex size-full items-center justify-center" style={{ background: css }}>
      <img
        src={url}
        alt=""
        draggable={false}
        style={{
          maxWidth: `calc(100cqw - ${inset})`,
          maxHeight: `calc(100cqh - ${inset})`,
          borderRadius: `${(cornerRadius / 10).toString()}cqh`,
          boxShadow: `0 2cqh 7cqh rgb(0 0 0 / ${(shadowOpacity / 1000).toString()})`,
        }}
      />
    </div>
  );
}

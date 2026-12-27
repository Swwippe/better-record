import { motion } from "motion/react";
import { useMemo, useState, type ReactNode } from "react";

import { call, commands, describe } from "../../ipc";
import { Callout, cn, ConfirmDialog, FilterTabs, Icon, Logo, Menu, SearchField, Spinner, spring, type IconName } from "../../ui";
import { filterProjects, sortProjects, type Range, type Sort, type SortKey } from "./filter";
import { ProjectCard } from "./ProjectCard";
import type { LibraryState } from "./useLibrary";
import { t } from "../../i18n";

const ranges = [
  { value: "all", label: t("All") },
  { value: "week", label: t("Last 7 days") },
  { value: "month", label: t("Last 30 days") },
] as const;

const sorts = [
  { key: "date", label: t("Date recorded"), icon: "calendar" },
  { key: "title", label: t("Name"), icon: "name" },
  { key: "duration", label: t("Duration"), icon: "timer" },
] as const satisfies readonly { key: SortKey; label: string; icon: IconName }[];

const textButton =
  "flex h-8 items-center gap-2 rounded-md px-3 text-xs font-medium text-fg-subtle transition-colors hover:text-fg disabled:pointer-events-none disabled:opacity-40";

type Props = {
  library: LibraryState;
  onOpen: (path: string) => void;
  onOpenOther: () => void;
  onImport: () => void;
  onNewRecording: () => void;
  onError: (message: string) => void;
};

/** The first page: the recordings, with search, a date filter, sorting and selection. */
export function LibraryView({ library, onOpen, onOpenOther, onImport, onNewRecording, onError }: Props) {
  const [query, setQuery] = useState("");
  const [range, setRange] = useState<Range>("all");
  const projects = useMemo(() => library.library?.projects ?? [], [library.library]);
  const [sort, setSort] = useState<Sort>({ key: "date", descending: true });
  /** The selected paths; null when not selecting. */
  const [selection, setSelection] = useState<ReadonlySet<string> | null>(null);
  const [deleting, setDeleting] = useState(false);
  const visible = useMemo(
    () => sortProjects(filterProjects(projects, query, range), sort),
    [projects, query, range, sort],
  );
  // Only what is on screen: a filter never hides something about to be deleted.
  const chosen = visible.filter((p) => p.status !== "recording" && selection?.has(p.path));

  const toggle = (path: string) => {
    setSelection((current) => {
      const next = new Set(current);
      if (!next.delete(path)) next.add(path);
      return next;
    });
  };
  const deleteChosen = async () => {
    setDeleting(false);
    setSelection(null);
    const failures: string[] = [];
    for (const p of chosen) {
      try {
        await call(commands.deleteProject(p.path));
      } catch (e: unknown) {
        failures.push(`${p.title}: ${describe(e)}`);
      }
    }
    library.refresh();
    if (failures.length > 0) onError(failures.join(" "));
  };

  const record = (
    <ActionButton primary onClick={onNewRecording}>
      <Icon name="record" />
      {t("New recording")}
    </ActionButton>
  );

  if (library.library && projects.length === 0) {
    return (
      <div className="flex h-full flex-col items-center justify-center gap-7 pb-20 text-center">
        <Logo size={92} />
        <div className="flex flex-col gap-2">
          <h1 className="text-hero font-bold tracking-[-0.035em] text-fg">{t("No recordings yet")}</h1>
          <p className="text-lead text-fg-muted">{t("Record a screen or a window to start.")}</p>
        </div>
        <div className="flex gap-2.5">
          {record}
          <ActionButton onClick={onImport}>
            <Icon name="folder" />
            {t("Import video")}
          </ActionButton>
          <ActionButton onClick={onOpenOther}>
            <Icon name="folder" />
            {t("Open")}
          </ActionButton>
        </div>
      </div>
    );
  }

  // One scrolling page: nothing cuts a card that grows under the pointer.
  return (
    <div className="h-full overflow-x-hidden overflow-y-auto">
      <div className="mx-auto flex w-full max-w-360 flex-col gap-6 px-8 pt-3 pb-12">
        <header className="flex flex-col gap-3">
          <h1 className="sr-only">{t("Library")}</h1>
          <div className="flex items-center gap-2.5">
            <SearchField value={query} onChange={setQuery} placeholder={t("Search recordings...")} label={t("Search recordings")} />
            <ActionButton onClick={onImport}>
              <Icon name="folder" />
              {t("Import video")}
            </ActionButton>
            <ActionButton onClick={onOpenOther}>
              <Icon name="folder" />
              {t("Open")}
            </ActionButton>
            {record}
          </div>
          <div className="flex items-center gap-1">
            <FilterTabs label={t("Recorded")} options={ranges} value={range} onChange={setRange} />
            <button
              type="button"
              aria-pressed={selection !== null}
              onClick={() => {
                setSelection(selection === null ? new Set() : null);
              }}
              className={cn(textButton, selection !== null && "text-fg")}
            >
              <Icon name={selection === null ? "select" : "close"} size={17} />
              {selection === null ? t("Select") : t("Cancel")}
            </button>
            {selection !== null && (
              <button
                type="button"
                disabled={chosen.length === 0}
                onClick={() => {
                  setDeleting(true);
                }}
                className={cn(textButton, "text-danger hover:text-danger")}
              >
                <Icon name="trash" size={17} />
                {chosen.length === 0 ? t("Delete") : t("Delete {n}", { n: chosen.length })}
              </button>
            )}
            <div className="ml-auto flex items-center">
              <Menu
                label={t("Sort by")}
                className={textButton}
                items={sorts.map(({ key, label, icon }) => ({
                  label,
                  icon,
                  onSelect: () => {
                    // Names read from A; dates and durations from the largest.
                    setSort({ key, descending: key !== "title" });
                  },
                }))}
              >
                {sorts.find((o) => o.key === sort.key)?.label}
                <Icon name="chevronDown" size={13} />
              </Menu>
              <button
                type="button"
                aria-label={sort.descending ? t("Descending order") : t("Ascending order")}
                title={sort.descending ? t("Descending") : t("Ascending")}
                onClick={() => {
                  setSort({ ...sort, descending: !sort.descending });
                }}
                className="flex size-8 items-center justify-center rounded-md text-fg-subtle transition-colors hover:text-fg"
              >
                <Icon
                  name="arrowDown"
                  size={17}
                  className={cn("transition-transform duration-200", !sort.descending && "rotate-180")}
                />
              </button>
            </div>
          </div>
        </header>

        {library.error && <Callout tone="danger">{library.error}</Callout>}
        {library.loading && !library.library ? (
          <div className="flex items-center gap-2 py-10 text-sm text-fg-subtle">
            <Spinner /> {t("Loading recordings")}
          </div>
        ) : visible.length === 0 ? (
          <p className="py-16 text-center text-base text-fg-subtle">{t("No recording matches.")}</p>
        ) : (
          <div className="grid grid-cols-[repeat(auto-fill,minmax(290px,1fr))] gap-x-7 gap-y-9">
            {visible.map((p, i) => (
              <ProjectCard
                key={p.id}
                project={p}
                index={i}
                onOpen={onOpen}
                selected={selection === null ? null : selection.has(p.path)}
                onToggle={toggle}
                onChanged={library.refresh}
                onError={onError}
              />
            ))}
          </div>
        )}
      </div>

      <ConfirmDialog
        open={deleting}
        title={chosen.length === 1 ? t("Delete this recording?") : t("Delete {n} recordings?", { n: chosen.length })}
        detail={t("They will be moved to the trash.")}
        confirm={t("Delete")}
        onCancel={() => {
          setDeleting(false);
        }}
        onConfirm={() => void deleteChosen()}
      />
    </div>
  );
}

function ActionButton({ primary = false, onClick, children }: { primary?: boolean; onClick: () => void; children: ReactNode }) {
  return (
    <motion.button
      type="button"
      onClick={onClick}
      whileHover={{ scale: 1.03 }}
      whileTap={{ scale: 0.95 }}
      transition={spring}
      className={cn(
        "flex h-11 items-center gap-2.5 shrink-0 rounded-lg px-4 text-sm font-semibold transition-colors duration-200",
        primary ? "bg-fg text-bg" : "bg-panel text-fg hover:bg-raised",
      )}
    >
      {children}
    </motion.button>
  );
}

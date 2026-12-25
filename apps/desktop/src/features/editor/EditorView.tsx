import { useEffect, useMemo, useRef, useState } from "react";

import { call, commands, describe, type Appearance, type BlurBlock, type CaptionSettings, type ClipBlock, type ExportOptions, type ProjectInfo, type SoundSettings, type WebcamSettings, type ZoomBlock } from "../../ipc";
import { Button, Callout, Icon, IconButton, Logo, ToolRail } from "../../ui";
import { newBlur } from "../../lib/blurs";
import { removeClip, shownAt, splitClip, toOutput, toSource } from "../../lib/clips";
import { commandHeld } from "../../lib/keys";
import { addLayout, type WebcamPlace } from "../../lib/webcam";
import { addZoom, ARRIVAL_MS } from "../../lib/zooms";
import { Titlebar } from "../shell/Titlebar";
import { BlurPanel } from "./BlurPanel";
import { CanvasBar } from "./CanvasBar";
import { CaptionPanel } from "./CaptionPanel";
import { ClipPanel } from "./ClipPanel";
import { CursorPanel } from "./CursorPanel";
import { DetailsPanel } from "./DetailsPanel";
import { ExportPanel } from "./ExportPanel";
import { EventsPanel } from "./EventsPanel";
import { Preview } from "./Preview";
import { ScenePanel } from "./ScenePanel";
import { SoundPanel } from "./SoundPanel";
import { Timeline } from "./Timeline";
import { Transport } from "./Transport";
import type { Player } from "./usePlayer";
import type { Exporting } from "./useExport";
import type { Sharing } from "./useShare";
import { useCaptions } from "./useCaptions";
import { useFilmstrip } from "./useFilmstrip";
import { usePrivacy } from "./usePrivacy";
import { useSceneAssets } from "./useSceneAssets";
import { WebcamPanel } from "./WebcamPanel";
import { ZoomPanel } from "./ZoomPanel";
import { t } from "../../i18n";

type Tool = "blur" | "captions" | "clips" | "sound" | "webcam" | "scene" | "zoom" | "cursor" | "events" | "details" | "export";

const tools = [
  { value: "scene", label: t("Scene"), icon: "scene" },
  { value: "zoom", label: t("Zoom"), icon: "zoomIn" },
  { value: "cursor", label: t("Cursor"), icon: "click" },
  { value: "webcam", label: t("Webcam"), icon: "webcam" },
  { value: "captions", label: t("Subtitles"), icon: "captions" },
  { value: "blur", label: t("Blur"), icon: "blur" },
  { value: "clips", label: t("Cut"), icon: "cut" },
  { value: "sound", label: t("Sound"), icon: "sound" },
  { value: "events", label: t("Events"), icon: "events" },
  { value: "details", label: t("Details"), icon: "info" },
  { value: "export", label: t("Export"), icon: "export" },
] as const;

type Props = {
  project: ProjectInfo | null;
  opening: boolean;
  title: string;
  player: Player;
  exporting: Exporting;
  sharing: Sharing;
  /** What the export panel starts with. */
  exportOptions: ExportOptions;
  notices: { error: string | null; onDismiss: () => void }[];
  onAppearance: (appearance: Appearance) => void;
  onZooms: (zooms: ZoomBlock[]) => void;
  onSuggestZooms: () => void;
  onClips: (clips: ClipBlock[]) => void;
  onSound: (sound: SoundSettings) => void;
  onBlurs: (blurs: BlurBlock[]) => void;
  onWebcam: (webcam: WebcamSettings) => void;
  onCaptions: (captions: CaptionSettings) => void;
  onUndo: (() => void) | null;
  onRedo: (() => void) | null;
  onBack: () => void;
  onNewRecording: () => void;
  onError: (message: string) => void;
};

/**
 * One recording: tools on the left, the preview in the middle with the
 * transport under it, the timeline along the bottom. Nothing of the page is
 * ever drawn over the preview.
 */
export function EditorView({
  project,
  opening,
  title,
  player,
  exporting,
  sharing,
  exportOptions,
  notices,
  onAppearance,
  onZooms,
  onSuggestZooms,
  onClips,
  onSound,
  onBlurs,
  onWebcam,
  onCaptions,
  onUndo,
  onRedo,
  onBack,
  onNewRecording,
  onError,
}: Props) {
  const [tool, setTool] = useState<Tool>("scene");
  const [zoom, setZoom] = useState(1);
  const [selected, setSelected] = useState<string | null>(null);
  const assets = useSceneAssets(onError);
  const strip = useFilmstrip(project?.path ?? null);
  const making = useCaptions(project?.path ?? null, (lines) => {
    if (project) onCaptions({ ...project.captions, show: true, lines });
  });
  const searching = usePrivacy(project?.path ?? null);
  const ready = project !== null && !opening;
  const revealPath = (path: string) => {
    call(commands.revealInFolder(path)).catch((e: unknown) => {
      onError(describe(e));
    });
  };
  const reveal = () => {
    if (project) revealPath(project.path);
  };

  const { toggle, seek } = player;
  const { timeMs, playing } = player.state;
  // The player is in the edited video's time; zooms, clips and events in the recording's.
  const clips = useMemo(() => project?.clips ?? [], [project?.clips]);
  const recorded = project?.events;
  const shownEvents = useMemo(
    () =>
      (recorded ?? []).flatMap((e) => {
        const at = shownAt(clips, e.timeMs);
        return at === null ? [] : [{ ...e, timeMs: Math.round(at), recordedMs: e.timeMs }];
      }),
    [recorded, clips],
  );
  // Selecting a block opens its settings, and shows it.
  const select = (id: string | null) => {
    setSelected(id);
    const zoom = project?.zooms.find((z) => z.id === id);
    const block = zoom ?? project?.blurs.find((b) => b.id === id) ?? project?.webcam.layouts.find((l) => l.id === id);
    if (!block) return;
    setTool(zoom ? "zoom" : project?.blurs.some((b) => b.id === id) ? "blur" : "webcam");
    const [start, end] = [toOutput(clips, block.startMs), toOutput(clips, block.endMs)];
    if (!playing && (timeMs < start || timeMs >= end)) {
      seek(toOutput(clips, Math.min(block.startMs + (zoom ? ARRIVAL_MS : 0), block.endMs - 1)));
    }
  };
  const removeZoom = (id: string) => {
    setSelected(null);
    if (project) onZooms(project.zooms.filter((z) => z.id !== id));
  };
  const removeBlur = (id: string) => {
    setSelected(null);
    if (project) onBlurs(project.blurs.filter((b) => b.id !== id));
  };
  const layouts = project?.webcam.layouts ?? [];
  const removeLayout = (id: string) => {
    setSelected(null);
    if (project) onWebcam({ ...project.webcam, layouts: layouts.filter((l) => l.id !== id) });
  };
  const layoutAt = (id: string, layout: WebcamPlace) =>
    project && ready ? addLayout(layouts, id, layout, toSource(clips, timeMs), project.durationMs) : null;
  /** Changing it is wanting to see it. */
  const showWebcam = () => {
    if (project?.appearance.screenOnly) onAppearance({ ...project.appearance, screenOnly: false });
  };
  const addWebcamLayout = (layout: WebcamPlace) => {
    showWebcam();
    const id = crypto.randomUUID();
    const added = layoutAt(id, layout);
    if (!project || !added) return;
    onWebcam({ ...project.webcam, layouts: added });
    setSelected(id);
  };
  const placeWebcam = () => {
    showWebcam();
    if (!project) return;
    call(commands.suggestWebcam())
      .then((places) => {
        setSelected(null);
        if (places.length > 0) onWebcam({ ...project.webcam, show: true, layouts: places });
        else onError(t("You never speak for long without using the screen: the webcam stays in its corner."));
      })
      .catch((e: unknown) => {
        onError(describe(e));
      });
  };
  const addBlur = () => {
    if (!project) return;
    const id = crypto.randomUUID();
    onBlurs([...project.blurs, newBlur(id, toSource(clips, timeMs), project.durationMs)]);
    setSelected(id);
  };
  const added = project && ready ? addZoom(project.zooms, "", toSource(clips, timeMs), project.durationMs) : null;
  const add =
    added &&
    ((style: ZoomBlock["style"]) => {
      const id = crypto.randomUUID();
      onZooms(added.map((z) => (z.id === "" ? { ...z, id, style } : z)));
      setSelected(id);
    });

  const parts = ready ? splitClip(clips, timeMs, "") : null;
  const split =
    parts &&
    (() => {
      const id = crypto.randomUUID();
      onClips(parts.map((c) => (c.id === "" ? { ...c, id } : c)));
      // What follows the cut: usually what is to be deleted or cut again.
      setSelected(id);
    });
  const removeClipById =
    clips.length > 1
      ? (id: string) => {
          const rest = removeClip(clips, id);
          setSelected(null);
          if (rest) onClips(rest);
        }
      : null;
  const removeSelected =
    selected === null
      ? null
      : project?.zooms.some((z) => z.id === selected)
        ? () => { removeZoom(selected); }
        : project?.blurs.some((b) => b.id === selected)
        ? () => { removeBlur(selected); }
        : layouts.some((l) => l.id === selected)
        ? () => { removeLayout(selected); }
        : removeClipById && clips.some((c) => c.id === selected)
          ? () => { removeClipById(selected); }
          : null;

  const frameMs = 1000 / Math.max(project?.fps ?? 60, 1);

  // Shortcuts, outside text fields.
  const move = (by: number) => {
    seek(Math.min(Math.max(timeMs + by, 0), player.state.durationMs));
  };
  const keys = {
    remove: removeSelected,
    split,
    undo: onUndo,
    redo: onRedo,
    zoom: add && (() => { add("camera"); }),
    openExport: () => { setTool("export"); },
    move,
  };
  const actions = useRef(keys);
  useEffect(() => {
    actions.current = keys;
  });
  useEffect(() => {
    if (!ready) return;
    const onKey = (e: KeyboardEvent) => {
      const target = e.target as HTMLElement | null;
      if (target?.closest("input:not([type=range]), textarea, [contenteditable=true]")) return;
      // A control of its own, such as a zoom of the timeline, took it.
      if (e.defaultPrevented) return;
      const { remove, split, undo, redo, zoom, openExport, move } = actions.current;
      const key = e.key.toLowerCase();
      const command = commandHeld(e);
      const plain = !e.ctrlKey && !e.altKey && !e.metaKey && !e.repeat;
      const steps = !e.ctrlKey && !e.altKey && !e.metaKey && !target?.closest("input, [role=slider], [role=radiogroup], [role=menu]");
      const by = e.shiftKey ? 1000 : frameMs;
      const step = steps ? { arrowleft: -by, arrowright: by, home: -Infinity, end: Infinity }[key] : undefined;
      const action =
        command && key === "z" ? (e.shiftKey ? redo : undo)
        : command && key === "y" ? redo
        : plain && (key === "delete" || key === "backspace") ? remove
        : plain && key === "s" ? split
        : plain && key === "z" ? zoom
        : command && !e.shiftKey && key === "e" ? openExport
        : step === undefined ? undefined
        : () => { move(step); };
      if (action === undefined) return;
      e.preventDefault();
      action?.();
    };
    window.addEventListener("keydown", onKey);
    return () => {
      window.removeEventListener("keydown", onKey);
    };
  }, [ready, frameMs]);

  // Space plays and pauses, outside text fields and controls.
  useEffect(() => {
    const onKey = (e: KeyboardEvent) => {
      if (e.code !== "Space" || e.repeat || !ready) return;
      const target = e.target as HTMLElement | null;
      if (target?.closest("button, input, textarea, select, [role=slider], [contenteditable=true]")) return;
      e.preventDefault();
      toggle();
    };
    window.addEventListener("keydown", onKey);
    return () => {
      window.removeEventListener("keydown", onKey);
    };
  }, [ready, toggle]);

  const shown = notices.filter((n) => n.error !== null);

  return (
    <div className="flex h-full min-h-0 flex-col">
      <Titlebar
        actions={
          <div className="flex items-center gap-2">
            <IconButton icon="folder" label={t("Show in folder")} onClick={reveal} disabled={!project} />
            <Button size="sm" icon="record" onClick={onNewRecording}>
              {t("New recording")}
            </Button>
            <Button variant="primary" size="sm" icon="export" disabled={!project} onClick={() => { setTool("export"); }}>
              {exporting.state.kind === "running" ? t("Exporting {percent}%", { percent: exporting.state.percent }) : t("Export")}
            </Button>
          </div>
        }
      >
        <Logo size={26} />
        <button
          type="button"
          onClick={onBack}
          className="flex h-8 shrink-0 items-center gap-2 rounded-md px-2 text-sm font-semibold text-fg transition-colors hover:bg-panel"
        >
          <Icon name="home" size={21} />
          {t("Library")}
        </button>
        <span className="pointer-events-none text-fg-faint" aria-hidden="true">
          /
        </span>
        <span className="pointer-events-none truncate text-sm font-semibold text-fg-muted" aria-current="page">
          {title}
        </span>
      </Titlebar>

      {shown.length > 0 && (
        <div className="flex shrink-0 flex-col gap-2 px-4 pb-2">
          {shown.map((n) => (
            <Callout key={n.error} tone="danger" onDismiss={n.onDismiss}>
              {n.error}
            </Callout>
          ))}
        </div>
      )}

      <div className="grid min-h-0 flex-1 grid-rows-1 grid-cols-[var(--spacing-rail)_var(--spacing-panel)_1fr]">
        <ToolRail label={t("Tools")} tools={tools} value={tool} onChange={setTool} />
        <div className="min-h-0 pb-3">
          {project &&
            (tool === "scene" ? (
              <ScenePanel
                project={project.path}
                appearance={project.appearance}
                wallpapers={assets?.wallpapers ?? []}
                onChange={onAppearance}
                onError={onError}
              />
            ) : tool === "zoom" ? (
              <ZoomPanel
                onAppearance={onAppearance}
                project={project}
                strip={strip}
                selected={selected}
                onSelect={select}
                onChange={onZooms}
                onAdd={add}
                onRemove={removeZoom}
                onSuggest={onSuggestZooms}
              />
            ) : tool === "webcam" ? (
              <WebcamPanel
                webcam={project.hasWebcam ? project.webcam : null}
                selected={selected}
                onSelect={select}
                onChange={(webcam) => {
                  showWebcam();
                  onWebcam(webcam);
                }}
                onAdd={layoutAt("", "full") ? addWebcamLayout : null}
                onRemove={removeLayout}
                onAuto={project.captions.lines.length > 0 ? placeWebcam : null}
              />
            ) : tool === "captions" ? (
              <CaptionPanel
                captions={project.captions}
                silent={!project.hasSystemSound && !project.hasMicrophone}
                making={making}
                timeMs={toSource(clips, timeMs)}
                onChange={onCaptions}
                onSeek={(ms) => { seek(toOutput(clips, ms)); }}
              />
            ) : tool === "blur" ? (
              <BlurPanel
                project={project}
                strip={strip}
                selected={selected}
                onSelect={select}
                onChange={onBlurs}
                onAdd={addBlur}
                searching={searching}
                onSeek={(ms) => { seek(toOutput(clips, ms)); }}
                onRemove={removeBlur}
              />
            ) : tool === "clips" ? (
              <ClipPanel
                clips={clips}
                recordingMs={project.durationMs}
                selected={selected}
                onSelect={select}
                onChange={onClips}
                onSplit={split}
                onRemove={removeClipById}
              />
            ) : tool === "sound" ? (
              <SoundPanel
                sound={project.sound}
                hasSystem={project.hasSystemSound}
                hasMicrophone={project.hasMicrophone}
                onChange={onSound}
              />
            ) : tool === "cursor" ? (
              <CursorPanel appearance={project.appearance} cursors={assets?.cursors ?? []} onChange={onAppearance} />
            ) : tool === "details" ? (
              <DetailsPanel project={project} onReveal={reveal} />
            ) : tool === "export" ? (
              <ExportPanel
                initial={exportOptions}
                exporting={exporting}
                sharing={sharing}
                enabled={ready}
                silent={!project.hasSystemSound && !project.hasMicrophone}
                onReveal={revealPath}
              />
            ) : (
              <EventsPanel
                events={shownEvents}
                timeMs={player.state.timeMs}
                onSeek={player.seek}
                showShortcuts={project.appearance.showShortcuts}
                onShowShortcuts={(showShortcuts) => { onAppearance({ ...project.appearance, showShortcuts }); }}
                hidden={project.appearance.hiddenShortcuts}
                onHidden={(hiddenShortcuts) => { onAppearance({ ...project.appearance, hiddenShortcuts }); }}
              />
            ))}
        </div>
        <div className="flex min-h-0 min-w-0 flex-col">
          <CanvasBar
            aspect={project?.appearance.aspect ?? "landscape"}
            cover={project?.appearance.cover ?? false}
            screenOnly={project?.appearance.screenOnly ?? false}
            enabled={ready}
            onChange={(shape) => {
              if (project) onAppearance({ ...project.appearance, ...shape });
            }}
          />
          <div className="min-h-0 flex-1 px-8 pt-1">
            <Preview showing={ready} opening={opening} onBack={onBack} onError={onError} />
          </div>
          <Transport
            player={player}
            events={shownEvents}
            enabled={ready}
            zoom={zoom}
            onZoom={setZoom}
            onUndo={onUndo}
            onRedo={onRedo}
            onSplit={split}
            onDelete={removeSelected}
          />
        </div>
      </div>

      {project && (
        <Timeline
          project={project}
          events={shownEvents}
          strip={strip}
          player={player}
          enabled={ready}
          zoom={zoom}
          selected={selected}
          onSelect={select}
          onZooms={onZooms}
          onClips={onClips}
          onBlurs={onBlurs}
          onWebcamLayouts={(l) => { onWebcam({ ...project.webcam, layouts: l }); }}
        />
      )}
    </div>
  );
}

import { AnimatePresence, motion, MotionConfig } from "motion/react";
import { useCallback, useEffect, useState, type ReactNode } from "react";

import { EditorView } from "./features/editor/EditorView";
import { useExport } from "./features/editor/useExport";
import { serviceNames, useShare } from "./features/editor/useShare";
import { usePlayer } from "./features/editor/usePlayer";
import { useProject } from "./features/editor/useProject";
import { LibraryView } from "./features/library/LibraryView";
import { useLibrary } from "./features/library/useLibrary";
import { currentChoice } from "./features/recording/lastChoice";
import { NewRecordingView } from "./features/recording/NewRecordingView";
import { Countdown2027 } from "./ui/Countdown2027";
import { MouseEffect } from "./ui/MouseEffect";
import { useMouseGlow } from "./ui/useMouseGlow";
import { useRecorder } from "./features/recording/useRecorder";
import { SettingsView } from "./features/settings/SettingsView";
import { useUpdate } from "./features/settings/useUpdate";
import { useSettings } from "./features/settings/useSettings";
import { Titlebar } from "./features/shell/Titlebar";
import { AchievementsView } from "./features/achievements/AchievementsView";
import { ClipsView } from "./features/clips/ClipsView";
import { TopNav, type Page } from "./features/shell/TopNav";
import { useSources } from "./features/sources/useSources";
import { formatShortcut } from "./lib/keys";
import { call, commands, describe, events, useEvent, type RecordingFinished } from "./ipc";
import { commandHeld } from "./lib/keys";
import { awaitStyle } from "./lib/style";
import { t, translated } from "./i18n";
import { TourView } from "./features/tour/TourView";
import { appear, Button, Callout, Logo } from "./ui";

type View = Page | "editor";

/** A folder name without its `.brec` extension. */
function titleOf(path: string | null): string {
  if (!path) return "";
  const name = path.split(/[\\/]/).filter(Boolean).pop() ?? path;
  return name.replace(/\.brec$/i, "");
}

export function App() {
  const [view, setView] = useState<View>("library");
  const settings = useSettings();
  const updating = useUpdate(settings.updates);
  const [later, setLater] = useState(false);
  const [notice, setNotice] = useState<string | null>(null);
  const library = useLibrary();
  const sources = useSources();
  const project = useProject();
  const player = usePlayer();

  const { open } = project;
  const openPath = useCallback(
    (path: string) => {
      setNotice(null);
      open(path);
      setView("editor");
    },
    [open],
  );

  const { refresh } = library;
  const { openEditor, set } = settings;
  const endTour = useCallback(() => {
    set("toured", true);
  }, [set]);
  const onFinished = useCallback(
    (f: RecordingFinished) => {
      refresh();
      awaitStyle(f.bundle);
      // What reached the disk is kept even when the recording failed.
      if (openEditor && (f.durationMs > 0 || f.error === null)) openPath(f.bundle);
      if (f.error) setNotice(t("The recording ended early: {reason}", { reason: translated(f.error.message) }));
      else if (f.droppedFrames > 0) setNotice(t("{n} frames were dropped during the recording.", { n: f.droppedFrames }));
    },
    [refresh, openPath, openEditor],
  );
  const recorder = useRecorder(onFinished, {
    countdown: Number(settings.countdown),
    frameRate: settings.recordingRate,
    replayMinutes: Number(settings.replay),
    minimize: settings.minimize,
    followPointer: settings.followPointer,
    drawing: settings.drawing,
    automaticZooms: settings.automaticZooms,
  });
  const { status, start, clearError } = recorder;
  // The version found at start installs by itself, once nothing would be lost
  // by the app restarting: not while recording or editing.
  const installNow =
    updating.state.kind === "available" && updating.state.atStart && status === "idle" && view === "library";
  const { install } = updating;
  useEffect(() => {
    if (installNow) install();
  }, [installNow, install]);
  useMouseGlow(settings.animations);
  useEffect(() => {
    document.documentElement.setAttribute("data-theme", settings.theme);
  }, [settings.theme]);
  const { close } = project;
  // Instant replay runs by itself whenever nothing is being recorded.
  const [replayOn, setReplayOn] = useState(false);
  const [replayKeys, setReplayKeys] = useState<string | null>(null);
  // Read at the start, and again when it is chosen in the settings.
  useEffect(() => {
    const read = () => {
      void commands.replayShortcut().then(setReplayKeys);
    };
    read();
    window.addEventListener("shortcut-changed", read);
    return () => {
      window.removeEventListener("shortcut-changed", read);
    };
  }, []);
  const replayMinutes = status === "idle" ? Number(settings.replay) : 0;
  const busy = status !== "idle";
  const presence = !settings.discord ? 0 : busy ? 3 : replayOn ? 2 : 1;
  useEffect(() => {
    void commands.setDiscordPresence(presence);
  }, [presence]);
  useEffect(() => {
    call(commands.setBackgroundReplay(replayMinutes))
      .then(setReplayOn)
      .catch((e: unknown) => {
        setReplayOn(false);
        setNotice(describe(e));
      });
  }, [replayMinutes]);
  useEvent(events.recordShortcutPressed, () => {
    if (status !== "idle") return;
    currentChoice()
      .then((choice) => {
        if (!choice) return;
        // As with the button: the editor leaves the graphics card.
        close();
        clearError();
        setView("record");
        start(choice.source, choice.sound, choice.webcam);
      })
      .catch((e: unknown) => {
        setNotice(describe(e));
      });
  });
  const sharing = useShare((f) => {
    if (view === "editor") return;
    if (f.error) setNotice(t("The video could not be shared: {reason}", { reason: translated(f.error.message) }));
    else if (f.link) setNotice(t("On {service}: {link}", { service: serviceNames[f.service], link: f.link }));
  });
  const exporting = useExport((f) => {
    if (!f.error && !f.cancelled) sharing.clear();
    // In the editor, the export panel says it.
    if (view === "editor") return;
    if (f.error) setNotice(t("The export failed: {reason}", { reason: translated(f.error.message) }));
    else if (!f.cancelled) setNotice(t("Exported to {path}", { path: f.path }));
  });

  useEffect(() => {
    if (view === "editor" || view === "record") return;
    const onKey = (e: KeyboardEvent) => {
      if (!commandHeld(e) || e.shiftKey || e.repeat || e.key.toLowerCase() !== "n") return;
      e.preventDefault();
      if (!settings.toured) set("toured", true);
      setView("record");
    };
    window.addEventListener("keydown", onKey);
    return () => {
      window.removeEventListener("keydown", onKey);
    };
  }, [view, settings.toured, set]);

  const pickOther = () => {
    call(commands.pickProject(t("Open a recording")))
      .then((path) => {
        if (path !== null) openPath(path);
      })
      .catch((e: unknown) => {
        setNotice(describe(e));
      });
  };
  const importVideo = () => {
    call(commands.importVideo(t("Import video")))
      .then((path) => {
        if (path !== null) openPath(path);
      })
      .catch((e: unknown) => {
        setNotice(describe(e));
      });
  };
  const back = () => {
    project.close();
    refresh();
    setView("library");
  };
  const folder = library.library?.folder ?? null;
  const revealFolder = folder
    ? () => {
        call(commands.revealInFolder(folder)).catch((e: unknown) => {
          setNotice(describe(e));
        });
      }
    : null;

  if (view === "editor") {
    return (
      <MotionConfig reducedMotion={settings.animations ? "user" : "always"}>
        <EditorView
          project={project.project}
          opening={project.opening}
          title={project.project?.title ?? titleOf(project.path)}
          player={player}
          exporting={exporting}
          sharing={sharing}
          exportOptions={{ resolution: settings.exportResolution, frameRate: settings.exportRate }}
          notices={[
            { error: project.error, onDismiss: project.clearError },
            { error: player.fault, onDismiss: () => undefined },
            {
              error: notice,
              onDismiss: () => {
                setNotice(null);
              },
            },
          ]}
          onAppearance={project.setAppearance}
          onZooms={project.setZooms}
          onSuggestZooms={project.suggestZooms}
          onClips={project.setClips}
          onSound={project.setSound}
          onBlurs={project.setBlurs}
          onWebcam={project.setWebcam}
          onCaptions={project.setCaptions}
          onUndo={project.undo}
          onRedo={project.redo}
          onBack={back}
          onNewRecording={() => {
            back();
            setView("record");
          }}
          onError={setNotice}
        />
      </MotionConfig>
    );
  }

  // At the first start, in place of the library.
  const touring = view === "library" && !settings.toured;

  const pages: Record<Page, ReactNode> = {
    library: touring ? (
      <TourView
        onDone={endTour}
        onRecord={() => {
          endTour();
          setView("record");
        }}
      />
    ) : (
      <LibraryView
        library={library}
        onOpen={openPath}
        onOpenOther={pickOther}
        onImport={importVideo}
        onNewRecording={() => {
          setView("record");
        }}
        onError={setNotice}
      />
    ),
    record: <NewRecordingView sources={sources} recorder={recorder} settings={settings} />,
    achievements: (
      <AchievementsView
        onError={(e) => {
          setNotice(describe(e));
        }}
      />
    ),
    clips: (
      <ClipsView
        onEdit={openPath}
        onError={(e) => {
          setNotice(describe(e));
        }}
      />
    ),
    settings: (
      <SettingsView
        settings={settings}
        folder={folder}
        onRevealFolder={revealFolder}
        onFolderChanged={refresh}
        updating={updating}
        onTour={() => {
          set("toured", false);
          setView("library");
        }}
      />
    ),
  };

  return (
    <MotionConfig reducedMotion={settings.animations ? "user" : "always"}>
      <div className="relative flex h-full flex-col">
        <MouseEffect theme={settings.theme} enabled={settings.animations} />
        {settings.theme === "newyear" && <Countdown2027 />}
        <Titlebar center={<TopNav page={view} onNavigate={setView} recorder={recorder} />}>
          {replayOn && (
            <span className="pointer-events-none fixed bottom-3 left-3 z-50 rounded-full bg-accent px-3 py-1 text-xs font-bold text-white">
              ● REPLAY ON{replayKeys && ` · ${formatShortcut(replayKeys)}`}
            </span>
          )}
          <Logo size={30} />
        </Titlebar>
        {notice && (
          <div className="relative z-10 shrink-0 px-10 pb-2">
            <Callout
              tone="neutral"
              onDismiss={() => {
                setNotice(null);
              }}
            >
              {notice}
            </Callout>
          </div>
        )}
        {view === "library" && !touring && !later && (updating.state.kind === "available" || updating.state.kind === "installing") && (
          <div className="relative z-10 shrink-0 px-10 pb-2">
            <Callout
              tone="neutral"
              onDismiss={() => {
                setLater(true);
              }}
            >
              <span className="flex items-center gap-4">
                {t("Version {version} is available.", { version: updating.state.version })}
                <Button size="sm" variant="primary" disabled={updating.state.kind === "installing"} onClick={updating.install}>
                  {updating.state.kind === "installing" ? t("Downloading {percent}%", { percent: updating.state.percent }) : t("Update")}
                </Button>
              </span>
            </Callout>
          </div>
        )}
        <AnimatePresence mode="wait" initial={false}>
          <motion.main
            key={touring ? "tour" : view}
            initial={{ opacity: 0, y: 10, scale: 0.995 }}
            animate={{ opacity: 1, y: 0, scale: 1 }}
            exit={{ opacity: 0, y: -6, transition: { duration: 0.14 } }}
            transition={appear}
            className="relative min-h-0 flex-1"
          >
            {pages[view]}
          </motion.main>
        </AnimatePresence>
      </div>
    </MotionConfig>
  );
}

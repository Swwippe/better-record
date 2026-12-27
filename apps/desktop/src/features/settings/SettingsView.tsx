import { getVersion } from "@tauri-apps/api/app";
import { useEffect, useState, type ReactNode } from "react";

import { chooseLanguage, chosenLanguage, languages, t, type Language } from "../../i18n";
import { call, commands, describe } from "../../ipc";
import { Button, Callout, Icon, Menu, SegmentedControl, Toggle, type IconName } from "../../ui";
import { ShortcutList } from "../shell/ShortcutList";
import { serviceNames } from "../editor/useShare";
import { ShortcutField } from "./ShortcutField";
import { useAccounts } from "./useAccounts";
import { useTypingAllowed } from "./useTypingAllowed";
import type { UpdateState, Updating } from "./useUpdate";
import type { Settings } from "./useSettings";

type Props = {
  settings: Settings;
  folder: string | null;
  onRevealFolder: (() => void) | null;
  /** The recordings are now elsewhere. */
  onFolderChanged: () => void;
  updating: Updating;
  onTour: () => void;
};

const countdowns = [
  { value: "0", label: t("Off") },
  { value: "3", label: "3 s" },
  { value: "5", label: "5 s" },
  { value: "10", label: "10 s" },
] as const;
const themes = [
  { value: "red", label: "⚡" },
  { value: "blue", label: "❄️" },
  { value: "green", label: "☢️" },
  { value: "yellow", label: "🔥" },
  { value: "black", label: "✨" },
] as const;
const replays = [
  { value: "0", label: t("Off") },
  { value: "2", label: "2 min" },
  { value: "4", label: "4 min" },
  { value: "5", label: "5 min" },
  { value: "10", label: "10 min" },
] as const;
const rates = [
  { value: "fps30", label: "30" },
  { value: "fps60", label: "60" },
] as const;
const resolutions = [
  { value: "hd", label: "1080p" },
  { value: "uhd", label: "4K" },
] as const;

export function SettingsView({ settings, folder, onRevealFolder, onFolderChanged, updating, onTour }: Props) {
  const [version, setVersion] = useState("");
  const [smooth, setSmooth] = useState(false);
  const [codec, setCodec] = useState<boolean | null>(null);
  const [codecChanging, setCodecChanging] = useState(false);
  const typingAllowed = useTypingAllowed();
  const [error, setError] = useState<string | null>(null);
  const failed = (e: unknown) => {
    setError(describe(e));
  };
  useEffect(() => {
    void getVersion().then(setVersion);
    void commands.smoothAnimations().then(setSmooth);
    void commands.videoCodec().then(setCodec);
  }, []);
  const { accounts, disconnect } = useAccounts(failed);
  const chosen = chosenLanguage();
  const pick = (choice: Language | null) => ({
    label: choice === null ? t("Same as the computer") : languages[choice],
    icon: choice === chosen ? ("check" as const) : ("language" as const),
    onSelect: () => {
      if (choice !== chosen) chooseLanguage(choice);
    },
  });

  return (
    <div className="h-full overflow-y-auto">
      <div className="mx-auto flex max-w-180 flex-col gap-7 px-8 pt-8 pb-10">
        <h1 className="text-hero font-bold tracking-[-0.035em] text-fg">{t("Settings")}</h1>
        {error && (
          <Callout
            tone="danger"
            onDismiss={() => {
              setError(null);
            }}
          >
            {error}
          </Callout>
        )}
        <Group title={t("General")}>
          <Row icon="language" title={t("Language")} detail={t("Language of the app")}>
            <Menu
              label={t("Language")}
              items={[null, ...(Object.keys(languages) as Language[])].map(pick)}
              className="flex h-9 items-center gap-2 rounded-md bg-raised px-3 text-xs font-semibold text-fg transition-colors hover:bg-hover"
            >
              {chosen === null ? t("Same as the computer") : languages[chosen]}
              <Icon name="chevronDown" size={14} />
            </Menu>
          </Row>
          <Row icon="folder" title={t("Recordings folder")} detail={folder ?? t("Not available")}>
            <div className="flex shrink-0 gap-2">
              {onRevealFolder && (
                <Button size="sm" onClick={onRevealFolder}>
                  {t("Show")}
                </Button>
              )}
              <Button
                size="sm"
                onClick={() => {
                  call(commands.chooseRecordingsFolder(t("Recordings folder")))
                    .then((changed) => {
                      if (changed) onFolderChanged();
                    })
                    .catch(failed);
                }}
              >
                {t("Change")}
              </Button>
            </div>
          </Row>
          <Row icon="sparkle" title={t("Theme")} detail={t("Colors and mouse effect")}>
            <Choice label={t("Theme")} name="theme" options={themes} settings={settings} />
          </Row>
          <Row icon="sparkle" title={t("Animations")} detail={t("Movement of pages and buttons")}>
            <Switch label={t("Animations")} name="animations" settings={settings} />
          </Row>
          <Row
            icon="display"
            title={t("Very smooth animations")}
            detail={t("Uses about 70 MB more memory. Applies when the app restarts.")}
          >
            <Toggle
              label={t("Very smooth animations")}
              checked={smooth}
              onChange={(on) => {
                call(commands.setSmoothAnimations(on))
                  .then(() => {
                    setSmooth(on);
                  })
                  .catch(failed);
              }}
            />
          </Row>
        </Group>
        <Group title={t("Recording")}>
          <Row icon="timer" title={t("Countdown")} detail={t("Before a recording starts")}>
            <Choice label={t("Countdown")} name="countdown" options={countdowns} settings={settings} />
          </Row>
          <Row icon="keyboard" title={t("Recording shortcut")} detail={t("Starts and stops a recording from any app")}>
            <ShortcutField onError={failed} />
          </Row>
          <Row icon="record" title={t("Instant replay")} detail={t("Also saves the end of each recording as its own clip")}>
            <Choice label={t("Instant replay")} name="replay" options={replays} settings={settings} />
          </Row>
          <Row icon="keyboard" title={t("Screenshot shortcut")} detail={t("Takes a picture of the screen")}>
            <ShortcutField screenshot onError={failed} />
          </Row>
          <Row icon="keyboard" title={t("Instant replay shortcut")} detail={t("Saves a clip from any app")}>
            <ShortcutField replay onError={failed} />
          </Row>
          <Row icon="record" title={t("Frame rate")} detail={t("Images recorded per second")}>
            <Choice label={t("Frame rate")} name="recordingRate" options={rates} settings={settings} />
          </Row>
          <Row icon="window" title={t("Show on Discord")} detail={t("Your profile says when the app is open")}>
            <Switch label={t("Show on Discord")} name="discord" settings={settings} />
          </Row>
          <Row
            icon="window"
            title={t("Minimize while recording")}
            detail={t("The app leaves the screen and comes back at the end")}
          >
            <Switch label={t("Minimize while recording")} name="minimize" settings={settings} />
          </Row>
          <Row icon="zoomIn" title={t("Automatic zooms")} detail={t("On clicks and typing, in new recordings")}>
            <Switch label={t("Automatic zooms")} name="automaticZooms" settings={settings} />
          </Row>
          {typingAllowed === false && (
            <Row icon="keyboard" title={t("Zoom on typing")} detail={t("macOS asks for your permission")}>
              <Button
                onClick={() => {
                  void commands.askForTyping();
                }}
              >
                {t("Allow")}
              </Button>
            </Row>
          )}
          {codec !== null && (
            // Cisco's licence asks for this text, as it is, beside the switch.
            <Row
              icon="play"
              title={t("Video codec")}
              detail="OpenH264 Video Codec provided by Cisco Systems, Inc."
            >
              <Toggle
                label={t("Video codec")}
                checked={codec}
                disabled={codecChanging}
                onChange={(on) => {
                  setCodecChanging(true);
                  setCodec(on);
                  call(commands.setVideoCodec(on))
                    .catch(failed)
                    .finally(() => {
                      setCodecChanging(false);
                    });
                }}
              />
            </Row>
          )}
          <Row
            icon="cut"
            title={t("Open the editor at the end")}
            detail={t("Otherwise the recording goes to the library")}
          >
            <Switch label={t("Open the editor at the end")} name="openEditor" settings={settings} />
          </Row>
        </Group>
        <Group title={t("Export")}>
          <Row icon="export" title={t("Resolution")} detail={t("Chosen when the export opens")}>
            <Choice label={t("Resolution")} name="exportResolution" options={resolutions} settings={settings} />
          </Row>
          <Row icon="export" title={t("Frame rate")} detail={t("Chosen when the export opens")}>
            <Choice label={t("Frame rate")} name="exportRate" options={rates} settings={settings} />
          </Row>
        </Group>
        {accounts.length > 0 && (
          <Group title={t("Sharing")}>
            {accounts.map(({ service, connected }) => (
              <Row
                key={service}
                icon="link"
                title={serviceNames[service]}
                detail={connected ? t("Connected. The app only sees the videos it sent.") : t("Connects the first time you share a video")}
              >
                {connected && (
                  <Button size="sm" onClick={() => { disconnect(service); }}>
                    {t("Disconnect")}
                  </Button>
                )}
              </Row>
            ))}
          </Group>
        )}
        <Group title={t("Keyboard")}>
          <div className="py-2">
            <ShortcutList all />
          </div>
        </Group>
        <Group title={t("About")}>
          <Row icon="refresh" title={t("Automatic updates")} detail={t("Looks for a new version when the app starts")}>
            <Switch label={t("Automatic updates")} name="updates" settings={settings} />
          </Row>
          <Row icon="info" title="Better Record" detail={aboutVersion(version, updating.state)}>
            <UpdateButton updating={updating} />
            <Button
              size="sm"
              onClick={() => {
                call(commands.revealLogs()).catch(failed);
              }}
            >
              {t("Show logs")}
            </Button>
          </Row>
          <Row icon="play" title={t("Tutorial")} detail={t("How the app works, in five pages")}>
            <Button size="sm" onClick={onTour}>
              {t("Watch again")}
            </Button>
          </Row>
          <Row icon="report" title={t("Something does not work?")} detail={t("Opens a form in your browser. Nothing is sent without you.")}>
            <Button
              size="sm"
              onClick={() => {
                call(commands.reportBug()).catch(failed);
              }}
            >
              {t("Report a bug")}
            </Button>
          </Row>
        </Group>
      </div>
    </div>
  );
}

function aboutVersion(version: string, state: UpdateState): string {
  if (state.kind === "failed") return state.message;
  if (state.kind === "none") return t("Version {version}, the latest", { version });
  return version && t("Version {version}", { version });
}

function UpdateButton({ updating: { state, check, install } }: { updating: Updating }) {
  if (state.kind === "installing") {
    return (
      <Button size="sm" disabled>
        {t("Downloading {percent}%", { percent: state.percent })}
      </Button>
    );
  }
  if (state.kind === "available") {
    return (
      <Button size="sm" variant="primary" onClick={install}>
        {t("Update to {version}", { version: state.version })}
      </Button>
    );
  }
  return (
    <Button size="sm" disabled={state.kind === "checking"} onClick={check}>
      {t("Look for updates")}
    </Button>
  );
}

type On = "discord" | "updates" | "animations" | "minimize" | "automaticZooms" | "openEditor";

function Switch({ label, name, settings }: { label: string; name: On; settings: Settings }) {
  return (
    <Toggle
      label={label}
      checked={settings[name]}
      onChange={(on) => {
        settings.set(name, on);
      }}
    />
  );
}

type Named = "theme" | "countdown" | "replay" | "recordingRate" | "exportResolution" | "exportRate";

function Choice<K extends Named>(props: {
  label: string;
  name: K;
  options: readonly { value: Settings[K]; label: string }[];
  settings: Settings;
}) {
  const { label, name, options, settings } = props;
  return (
    <div className="shrink-0">
      <SegmentedControl<Settings[K]>
        label={label}
        options={options}
        value={settings[name]}
        onChange={(value) => {
          settings.set(name, value);
        }}
      />
    </div>
  );
}

function Group({ title, children }: { title: string; children: ReactNode }) {
  return (
    <section aria-label={title} className="flex flex-col gap-3">
      <h2 className="px-1 text-sm font-semibold text-fg-muted">{title}</h2>
      <div className="flex flex-col divide-y divide-fg/[0.07] rounded-card bg-fg/[0.05] px-5 ring-1 ring-fg/[0.08] ring-inset">
        {children}
      </div>
    </section>
  );
}

function Row({ icon, title, detail, children }: { icon: IconName; title: string; detail: string; children?: ReactNode }) {
  return (
    <div className="flex items-center gap-4 py-4">
      <span className="flex size-10 shrink-0 items-center justify-center rounded-lg bg-fg/10 text-fg">
        <Icon name={icon} size={24} />
      </span>
      <span className="flex min-w-0 flex-1 flex-col">
        <span className="text-base font-semibold text-fg">{title}</span>
        <span className="truncate text-xs text-fg-subtle" title={detail}>
          {detail}
        </span>
      </span>
      {children}
    </div>
  );
}

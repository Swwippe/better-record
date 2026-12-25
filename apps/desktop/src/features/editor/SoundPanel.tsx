import type { SoundSettings } from "../../ipc";
import { Panel, Slider, Toggle } from "../../ui";
import { t } from "../../i18n";

type Props = {
  sound: SoundSettings;
  hasSystem: boolean;
  hasMicrophone: boolean;
  onChange: (sound: SoundSettings) => void;
};

const percent = (v: number) => (v === 0 ? t("Off") : `${v.toString()}%`);

/** How the recorded sounds are mixed. */
export function SoundPanel({ sound, hasSystem, hasMicrophone, onChange }: Props) {
  if (!hasSystem && !hasMicrophone) {
    return (
      <Panel title={t("Sound")} className="h-full">
        <p className="text-xs text-fg-subtle">
          {t("This recording has no sound. Turn on the computer sound or a microphone before you record.")}
        </p>
      </Panel>
    );
  }
  return (
    <Panel title={t("Sound")} className="h-full">
      <div className="flex flex-col gap-6">
        {hasSystem && (
          <Slider
            label={t("Computer")}
            value={sound.systemVolume}
            max={200}
            step={5}
            display={percent(sound.systemVolume)}
            onChange={(systemVolume) => { onChange({ ...sound, systemVolume }); }}
          />
        )}
        {hasMicrophone && (
          <>
            <Slider
              label={t("Microphone")}
              value={sound.microphoneVolume}
              max={200}
              step={5}
              display={percent(sound.microphoneVolume)}
              onChange={(microphoneVolume) => { onChange({ ...sound, microphoneVolume }); }}
            />
            <div className="flex items-center justify-between gap-4">
              <span className="flex flex-col gap-1">
                <span className="text-xs font-medium text-fg">{t("Reduce noise")}</span>
                <span className="text-xs text-fg-subtle">{t("Fans, hiss and keyboard behind your voice.")}</span>
              </span>
              <Toggle
                label={t("Reduce noise")}
                checked={sound.noiseReduction}
                onChange={(noiseReduction) => { onChange({ ...sound, noiseReduction }); }}
              />
            </div>
            <div className="flex items-center justify-between gap-4">
              <span className="flex flex-col gap-1">
                <span className="text-xs font-medium text-fg">{t("Enhance voice")}</span>
                <span className="text-xs text-fg-subtle">{t("Clearer, with an even volume.")}</span>
              </span>
              <Toggle
                label={t("Enhance voice")}
                checked={sound.enhanceVoice}
                onChange={(enhanceVoice) => { onChange({ ...sound, enhanceVoice }); }}
              />
            </div>
          </>
        )}
        {hasSystem && hasMicrophone && (
          <div className="flex flex-col gap-2">
            <Slider
              label={t("Lower the computer when I speak")}
              value={sound.ducking}
              max={100}
              step={5}
              display={percent(sound.ducking)}
              onChange={(ducking) => { onChange({ ...sound, ducking }); }}
            />
          </div>
        )}
      </div>
    </Panel>
  );
}

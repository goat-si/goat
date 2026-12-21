// Client-local Reading & accessibility section for Settings › General.
import {
  DEFAULT_GENERAL_CLIENT_SETTINGS,
  updateGeneralClientSettings,
  useGeneralClientSettings,
  V1SettingResetButton,
  V1SettingsRow,
  V1SettingsSection,
  V1SettingsSelect,
  V1SettingsSwitch,
} from "../../surfaces.ts";
import { useWebT, type WebTranslationKey } from "../../i18n/index.ts";
import {
  setPrivacyMaskEnabled,
  usePrivacyMaskEnabled,
} from "../../privacy/privacyMaskStore.ts";

const PANEL_ANIMATION_SPEED_PRESETS: ReadonlyArray<{
  readonly ms: number;
  readonly labelKey: WebTranslationKey;
}> = [
  { ms: 0, labelKey: "settings.general.reading.animationInstant" },
  { ms: 150, labelKey: "settings.general.reading.animationFast" },
  { ms: 250, labelKey: "settings.general.reading.animationStandard" },
  { ms: 350, labelKey: "settings.general.reading.animationRelaxed" },
];

export function GeneralDisplayReadingSection() {
  const webT = useWebT();
  const settings = useGeneralClientSettings();
  const privacyMaskEnabled = usePrivacyMaskEnabled();

  const screenReaderAnnouncementOptions: ReadonlyArray<{
    readonly value: "status" | "messages" | "everything";
    readonly label: string;
  }> = [
    { value: "status", label: webT("settings.general.reading.announcementsStatus") },
    { value: "messages", label: webT("settings.general.reading.announcementsMessages") },
    { value: "everything", label: webT("settings.general.reading.announcementsEverything") },
  ];
  const panelAnimationSpeedOptions: ReadonlyArray<{
    readonly value: string;
    readonly label: string;
  }> = PANEL_ANIMATION_SPEED_PRESETS.map((preset) => ({
    value: String(preset.ms),
    label: webT(preset.labelKey, { ms: preset.ms }),
  }));

  const animationDurationMs = settings.panelAnimationDurationMs;
  const animationDurationValue = String(animationDurationMs);
  const hasPresetAnimationOption = panelAnimationSpeedOptions.some(
    (option) => option.value === animationDurationValue,
  );
  const panelAnimationOptions =
    !hasPresetAnimationOption &&
    Number.isFinite(animationDurationMs) &&
    animationDurationMs >= 0 &&
    animationDurationMs <= 400
      ? [
          ...panelAnimationSpeedOptions,
          {
            value: animationDurationValue,
            label: webT("settings.general.reading.animationCustom", { ms: animationDurationMs }),
          },
        ]
      : panelAnimationSpeedOptions;

  return (
    <V1SettingsSection
      id="reading-and-accessibility"
      title={webT("settings.general.reading.sectionTitle")}
    >
      <V1SettingsRow
        id="math-rendering"
        title={webT("settings.general.reading.mathTitle")}
        description={webT("settings.general.reading.mathDescription")}
        resetAction={
          settings.mathRenderingEnabled !==
          DEFAULT_GENERAL_CLIENT_SETTINGS.mathRenderingEnabled ? (
            <V1SettingResetButton
              label={webT("settings.general.reading.mathResetLabel")}
              onClick={() =>
                void updateGeneralClientSettings({
                  mathRenderingEnabled: DEFAULT_GENERAL_CLIENT_SETTINGS.mathRenderingEnabled,
                })
              }
            />
          ) : null
        }
        control={
          <V1SettingsSwitch
            checked={settings.mathRenderingEnabled}
            ariaLabel={webT("settings.general.reading.mathTitle")}
            onCheckedChange={(checked) =>
              void updateGeneralClientSettings({ mathRenderingEnabled: checked })
            }
          />
        }
      />

      <V1SettingsRow
        id="screen-reader-announcements"
        title={webT("settings.general.reading.announcementsTitle")}
        description={webT("settings.general.reading.announcementsDescription")}
        resetAction={
          settings.screenReaderAnnouncements !==
          DEFAULT_GENERAL_CLIENT_SETTINGS.screenReaderAnnouncements ? (
            <V1SettingResetButton
              label={webT("settings.general.reading.announcementsResetLabel")}
              onClick={() =>
                void updateGeneralClientSettings({
                  screenReaderAnnouncements:
                    DEFAULT_GENERAL_CLIENT_SETTINGS.screenReaderAnnouncements,
                })
              }
            />
          ) : null
        }
        control={
          <V1SettingsSelect
            value={settings.screenReaderAnnouncements}
            options={screenReaderAnnouncementOptions}
            ariaLabel={webT("settings.general.reading.announcementsTitle")}
            onValueChange={(next) => {
              if (next === "status" || next === "messages" || next === "everything") {
                void updateGeneralClientSettings({ screenReaderAnnouncements: next });
              }
            }}
          />
        }
      />

      <V1SettingsRow
        id="privacy-mask"
        title={webT("settings.general.reading.privacyMaskTitle")}
        description={webT("settings.general.reading.privacyMaskDescription")}
        resetAction={
          privacyMaskEnabled ? (
            <V1SettingResetButton
              label={webT("settings.general.reading.privacyMaskResetLabel")}
              onClick={() => setPrivacyMaskEnabled(false)}
            />
          ) : null
        }
        control={
          <V1SettingsSwitch
            checked={privacyMaskEnabled}
            ariaLabel={webT("settings.general.reading.privacyMaskTitle")}
            onCheckedChange={(checked) => setPrivacyMaskEnabled(checked)}
          />
        }
      />

      <V1SettingsRow
        id="panel-animation-speed"
        title={webT("settings.general.reading.animationTitle")}
        description={webT("settings.general.reading.animationDescription")}
        resetAction={
          settings.panelAnimationDurationMs !==
          DEFAULT_GENERAL_CLIENT_SETTINGS.panelAnimationDurationMs ? (
            <V1SettingResetButton
              label={webT("settings.general.reading.animationResetLabel")}
              onClick={() =>
                void updateGeneralClientSettings({
                  panelAnimationDurationMs:
                    DEFAULT_GENERAL_CLIENT_SETTINGS.panelAnimationDurationMs,
                })
              }
            />
          ) : null
        }
        control={
          <V1SettingsSelect
            value={animationDurationValue}
            options={panelAnimationOptions}
            ariaLabel={webT("settings.general.reading.animationTitle")}
            onValueChange={(next) => {
              const parsed = Number(next);
              if (Number.isFinite(parsed) && parsed >= 0 && parsed <= 400) {
                void updateGeneralClientSettings({ panelAnimationDurationMs: parsed });
              }
            }}
          />
        }
      />
    </V1SettingsSection>
  );
}

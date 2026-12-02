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
} from "@v1/surfaces/settings";

const SCREEN_READER_ANNOUNCEMENT_OPTIONS: ReadonlyArray<{
  readonly value: "status" | "messages" | "everything";
  readonly label: string;
}> = [
  { value: "status", label: "Turn status" },
  { value: "messages", label: "Status & messages" },
  { value: "everything", label: "Every step" },
];

const PANEL_ANIMATION_SPEED_OPTIONS: ReadonlyArray<{
  readonly value: string;
  readonly label: string;
}> = [
  { value: "0", label: "Instant (0 ms)" },
  { value: "150", label: "Fast (150 ms)" },
  { value: "250", label: "Standard (250 ms)" },
  { value: "350", label: "Relaxed (350 ms)" },
];

export function GeneralDisplayReadingSection() {
  const settings = useGeneralClientSettings();

  const animationDurationMs = settings.panelAnimationDurationMs;
  const animationDurationValue = String(animationDurationMs);
  const hasPresetAnimationOption = PANEL_ANIMATION_SPEED_OPTIONS.some(
    (option) => option.value === animationDurationValue,
  );
  const panelAnimationOptions =
    !hasPresetAnimationOption &&
    Number.isFinite(animationDurationMs) &&
    animationDurationMs >= 0 &&
    animationDurationMs <= 400
      ? [
          ...PANEL_ANIMATION_SPEED_OPTIONS,
          { value: animationDurationValue, label: `Custom (${animationDurationMs} ms)` },
        ]
      : PANEL_ANIMATION_SPEED_OPTIONS;

  return (
    <V1SettingsSection id="reading-and-accessibility" title="Reading & accessibility">
      <V1SettingsRow
        id="math-rendering"
        title="Math rendering"
        description="Render LaTeX math ($...$ and $$...$$) in chat messages using KaTeX."
        resetAction={
          settings.mathRenderingEnabled !==
          DEFAULT_GENERAL_CLIENT_SETTINGS.mathRenderingEnabled ? (
            <V1SettingResetButton
              label="math rendering"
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
            ariaLabel="Math rendering"
            onCheckedChange={(checked) =>
              void updateGeneralClientSettings({ mathRenderingEnabled: checked })
            }
          />
        }
      />

      <V1SettingsRow
        id="screen-reader-announcements"
        title="Screen reader announcements"
        description="Choose how much live thread activity is announced to assistive technologies."
        resetAction={
          settings.screenReaderAnnouncements !==
          DEFAULT_GENERAL_CLIENT_SETTINGS.screenReaderAnnouncements ? (
            <V1SettingResetButton
              label="screen reader announcements"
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
            options={SCREEN_READER_ANNOUNCEMENT_OPTIONS}
            ariaLabel="Screen reader announcements"
            onValueChange={(next) => {
              if (next === "status" || next === "messages" || next === "everything") {
                void updateGeneralClientSettings({ screenReaderAnnouncements: next });
              }
            }}
          />
        }
      />

      <V1SettingsRow
        id="panel-animation-speed"
        title="Panel animation speed"
        description="Slide transition duration when opening or closing right panels and drawers. Respects reduced motion."
        resetAction={
          settings.panelAnimationDurationMs !==
          DEFAULT_GENERAL_CLIENT_SETTINGS.panelAnimationDurationMs ? (
            <V1SettingResetButton
              label="panel animation speed"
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
            ariaLabel="Panel animation speed"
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

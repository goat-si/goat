// Client-local Diff section for Settings › General.
import {
  DEFAULT_GENERAL_CLIENT_SETTINGS,
  updateGeneralClientSettings,
  useGeneralClientSettings,
  useV1DiffHideTestFiles,
  V1SettingResetButton,
  V1SettingsRow,
  V1SettingsSection,
  V1SettingsSelect,
  V1SettingsSwitch,
} from "../../surfaces.settings.ts";
import { useWebT } from "../../i18n/index.ts";

export function GeneralDiffSection() {
  const webT = useWebT();
  const settings = useGeneralClientSettings();
  const [hideTestFiles, setHideTestFiles] = useV1DiffHideTestFiles();
  const diffLayoutOptions: ReadonlyArray<{
    readonly value: "stacked" | "split";
    readonly label: string;
  }> = [
    { value: "stacked", label: webT("settings.general.diff.layoutUnified") },
    { value: "split", label: webT("settings.general.diff.layoutSplit") },
  ];

  return (
    <V1SettingsSection id="diff-settings" title={webT("settings.general.diff.sectionTitle")}>
      <V1SettingsRow
        id="diff-layout"
        title={webT("settings.general.diff.layoutTitle")}
        description={webT("settings.general.diff.layoutDescription")}
        resetAction={
          settings.diffLayout !== DEFAULT_GENERAL_CLIENT_SETTINGS.diffLayout ? (
            <V1SettingResetButton
              label={webT("settings.general.diff.layoutResetLabel")}
              onClick={() =>
                void updateGeneralClientSettings({
                  diffLayout: DEFAULT_GENERAL_CLIENT_SETTINGS.diffLayout,
                })
              }
            />
          ) : null
        }
        control={
          <V1SettingsSelect
            value={settings.diffLayout}
            options={diffLayoutOptions}
            ariaLabel={webT("settings.general.diff.layoutTitle")}
            onValueChange={(next) => {
              if (next === "stacked" || next === "split") {
                void updateGeneralClientSettings({ diffLayout: next });
              }
            }}
          />
        }
      />

      <V1SettingsRow
        id="diff-files-collapsed"
        title={webT("settings.general.diff.collapsedTitle")}
        description={webT("settings.general.diff.collapsedDescription")}
        resetAction={
          settings.diffFilesCollapsed !==
          DEFAULT_GENERAL_CLIENT_SETTINGS.diffFilesCollapsed ? (
            <V1SettingResetButton
              label={webT("settings.general.diff.collapsedResetLabel")}
              onClick={() =>
                void updateGeneralClientSettings({
                  diffFilesCollapsed: DEFAULT_GENERAL_CLIENT_SETTINGS.diffFilesCollapsed,
                })
              }
            />
          ) : null
        }
        control={
          <V1SettingsSwitch
            checked={settings.diffFilesCollapsed}
            ariaLabel={webT("settings.general.diff.collapsedTitle")}
            onCheckedChange={(checked) =>
              void updateGeneralClientSettings({ diffFilesCollapsed: checked })
            }
          />
        }
      />

      <V1SettingsRow
        id="diff-ignore-whitespace"
        title={webT("settings.general.diff.whitespaceTitle")}
        description={webT("settings.general.diff.whitespaceDescription")}
        resetAction={
          settings.diffIgnoreWhitespace !==
          DEFAULT_GENERAL_CLIENT_SETTINGS.diffIgnoreWhitespace ? (
            <V1SettingResetButton
              label={webT("settings.general.diff.whitespaceResetLabel")}
              onClick={() =>
                void updateGeneralClientSettings({
                  diffIgnoreWhitespace: DEFAULT_GENERAL_CLIENT_SETTINGS.diffIgnoreWhitespace,
                })
              }
            />
          ) : null
        }
        control={
          <V1SettingsSwitch
            checked={settings.diffIgnoreWhitespace}
            ariaLabel={webT("settings.general.diff.whitespaceTitle")}
            onCheckedChange={(checked) =>
              void updateGeneralClientSettings({ diffIgnoreWhitespace: checked })
            }
          />
        }
      />

      <V1SettingsRow
        id="diff-hide-test-files"
        title={webT("settings.general.diff.hideTestsTitle")}
        description={webT("settings.general.diff.hideTestsDescription")}
        resetAction={
          hideTestFiles !== false ? (
            <V1SettingResetButton
              label={webT("settings.general.diff.hideTestsResetLabel")}
              onClick={() => setHideTestFiles(false)}
            />
          ) : null
        }
        control={
          <V1SettingsSwitch
            checked={hideTestFiles}
            ariaLabel={webT("settings.general.diff.hideTestsTitle")}
            onCheckedChange={(checked) => setHideTestFiles(checked)}
          />
        }
      />
    </V1SettingsSection>
  );
}

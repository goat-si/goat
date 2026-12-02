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
} from "@v1/surfaces/settings";

const DIFF_LAYOUT_OPTIONS: ReadonlyArray<{
  readonly value: "stacked" | "split";
  readonly label: string;
}> = [
  { value: "stacked", label: "Unified" },
  { value: "split", label: "Side by side" },
];

export function GeneralDiffSection() {
  const settings = useGeneralClientSettings();
  const [hideTestFiles, setHideTestFiles] = useV1DiffHideTestFiles();

  return (
    <V1SettingsSection id="diff-settings" title="Diff">
      <V1SettingsRow
        id="diff-layout"
        title="Diff layout"
        description="Default presentation for code diffs in the Changes panel."
        resetAction={
          settings.diffLayout !== DEFAULT_GENERAL_CLIENT_SETTINGS.diffLayout ? (
            <V1SettingResetButton
              label="diff layout"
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
            options={DIFF_LAYOUT_OPTIONS}
            ariaLabel="Diff layout"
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
        title="Collapse diff files by default"
        description="Start file sections collapsed when opening the Changes diff panel."
        resetAction={
          settings.diffFilesCollapsed !==
          DEFAULT_GENERAL_CLIENT_SETTINGS.diffFilesCollapsed ? (
            <V1SettingResetButton
              label="collapse diff files by default"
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
            ariaLabel="Collapse diff files by default"
            onCheckedChange={(checked) =>
              void updateGeneralClientSettings({ diffFilesCollapsed: checked })
            }
          />
        }
      />

      <V1SettingsRow
        id="diff-ignore-whitespace"
        title="Ignore whitespace in diffs"
        description="Hide whitespace-only line changes by default in diff panels and inline file diffs."
        resetAction={
          settings.diffIgnoreWhitespace !==
          DEFAULT_GENERAL_CLIENT_SETTINGS.diffIgnoreWhitespace ? (
            <V1SettingResetButton
              label="ignore whitespace in diffs"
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
            ariaLabel="Ignore whitespace in diffs"
            onCheckedChange={(checked) =>
              void updateGeneralClientSettings({ diffIgnoreWhitespace: checked })
            }
          />
        }
      />

      <V1SettingsRow
        id="diff-hide-test-files"
        title="Hide test files in diffs"
        description="Exclude test and spec files by default when viewing diffs."
        resetAction={
          hideTestFiles !== false ? (
            <V1SettingResetButton
              label="hide test files in diffs"
              onClick={() => setHideTestFiles(false)}
            />
          ) : null
        }
        control={
          <V1SettingsSwitch
            checked={hideTestFiles}
            ariaLabel="Hide test files in diffs"
            onCheckedChange={(checked) => setHideTestFiles(checked)}
          />
        }
      />
    </V1SettingsSection>
  );
}

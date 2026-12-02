// Settings › General: live client-local Sidebar & navigation preferences plus destination rail reset.
import {
  DEFAULT_GENERAL_CLIENT_SETTINGS,
  updateGeneralClientSettings,
  useGeneralClientSettings,
  V1SettingResetButton,
  V1SettingsButton,
  V1SettingsRow,
  V1SettingsSection,
  V1SettingsSelect,
  type GeneralClientSettings,
} from "@v1/surfaces/settings";

const PROJECT_GROUPING_OPTIONS: ReadonlyArray<{
  readonly value: GeneralClientSettings["sidebarProjectGroupingMode"];
  readonly label: string;
}> = [
  { value: "repository", label: "By repository" },
  { value: "repository_path", label: "By repository path" },
  { value: "separate", label: "Separate" },
];

const PROJECT_SORT_OPTIONS: ReadonlyArray<{
  readonly value: GeneralClientSettings["sidebarProjectSortOrder"];
  readonly label: string;
}> = [
  { value: "updated_at", label: "Recent activity" },
  { value: "created_at", label: "Creation date" },
  { value: "manual", label: "Manual order" },
];

const THREAD_SORT_OPTIONS: ReadonlyArray<{
  readonly value: GeneralClientSettings["sidebarThreadSortOrder"];
  readonly label: string;
}> = [
  { value: "updated_at", label: "Recent activity" },
  { value: "created_at", label: "Creation date" },
];

export interface GeneralSidebarSectionProps {
  readonly railCustomized?: boolean | undefined;
  readonly onResetRail?: (() => void) | undefined;
}

export function GeneralSidebarSection({
  railCustomized = false,
  onResetRail,
}: GeneralSidebarSectionProps = {}) {
  const settings = useGeneralClientSettings();

  return (
    <V1SettingsSection id="sidebar-navigation" title="Sidebar & navigation">
      <V1SettingsRow
        id="sidebar-project-grouping"
        title="Project grouping"
        description="How projects with multiple folders are grouped in the command palette and new thread header."
        resetAction={
          settings.sidebarProjectGroupingMode !==
          DEFAULT_GENERAL_CLIENT_SETTINGS.sidebarProjectGroupingMode ? (
            <V1SettingResetButton
              label="project grouping"
              onClick={() => {
                void updateGeneralClientSettings({
                  sidebarProjectGroupingMode:
                    DEFAULT_GENERAL_CLIENT_SETTINGS.sidebarProjectGroupingMode,
                });
              }}
            />
          ) : null
        }
        control={
          <V1SettingsSelect
            value={settings.sidebarProjectGroupingMode}
            options={PROJECT_GROUPING_OPTIONS}
            ariaLabel="Project grouping"
            onValueChange={(next) => {
              const match = PROJECT_GROUPING_OPTIONS.find((option) => option.value === next);
              if (match) {
                void updateGeneralClientSettings({ sidebarProjectGroupingMode: match.value });
              }
            }}
          />
        }
      />

      <V1SettingsRow
        id="sidebar-project-sort"
        title="Project sort order"
        description="Default ordering of projects in the command palette."
        resetAction={
          settings.sidebarProjectSortOrder !==
          DEFAULT_GENERAL_CLIENT_SETTINGS.sidebarProjectSortOrder ? (
            <V1SettingResetButton
              label="project sort order"
              onClick={() => {
                void updateGeneralClientSettings({
                  sidebarProjectSortOrder: DEFAULT_GENERAL_CLIENT_SETTINGS.sidebarProjectSortOrder,
                });
              }}
            />
          ) : null
        }
        control={
          <V1SettingsSelect
            value={settings.sidebarProjectSortOrder}
            options={PROJECT_SORT_OPTIONS}
            ariaLabel="Project sort order"
            onValueChange={(next) => {
              const match = PROJECT_SORT_OPTIONS.find((option) => option.value === next);
              if (match) {
                void updateGeneralClientSettings({ sidebarProjectSortOrder: match.value });
              }
            }}
          />
        }
      />

      <V1SettingsRow
        id="sidebar-thread-sort"
        title="Thread sort order"
        description="Default ordering of threads in the command palette."
        resetAction={
          settings.sidebarThreadSortOrder !==
          DEFAULT_GENERAL_CLIENT_SETTINGS.sidebarThreadSortOrder ? (
            <V1SettingResetButton
              label="thread sort order"
              onClick={() => {
                void updateGeneralClientSettings({
                  sidebarThreadSortOrder: DEFAULT_GENERAL_CLIENT_SETTINGS.sidebarThreadSortOrder,
                });
              }}
            />
          ) : null
        }
        control={
          <V1SettingsSelect
            value={settings.sidebarThreadSortOrder}
            options={THREAD_SORT_OPTIONS}
            ariaLabel="Thread sort order"
            onValueChange={(next) => {
              const match = THREAD_SORT_OPTIONS.find((option) => option.value === next);
              if (match) {
                void updateGeneralClientSettings({ sidebarThreadSortOrder: match.value });
              }
            }}
          />
        }
      />

      <V1SettingsRow
        id="destination-rail-layout"
        title="Destination rail layout"
        description="Left-rail destination order and visibility can be customized from the More (…) menu on the rail."
        status={
          railCustomized
            ? "Custom destination order or visibility is active on this device."
            : "Using default destination rail layout."
        }
        control={
          onResetRail ? (
            <V1SettingsButton
              variant="outline"
              size="compact"
              disabled={!railCustomized}
              onClick={onResetRail}
            >
              Reset rail
            </V1SettingsButton>
          ) : null
        }
      />
    </V1SettingsSection>
  );
}

// Settings › General: live client-local Sidebar & navigation preferences plus destination rail reset.
import {
  DEFAULT_SIDEBAR_ROW_LAYOUT,
  setSidebarRowLayout,
  useSidebarRowLayout,
} from "../../surfaces.ts";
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
} from "../../surfaces.settings.ts";
import { useWebT } from "../../i18n/index.ts";

export interface GeneralSidebarSectionProps {
  readonly railCustomized?: boolean | undefined;
  readonly onResetRail?: (() => void) | undefined;
}

export function GeneralSidebarSection({
  railCustomized = false,
  onResetRail,
}: GeneralSidebarSectionProps = {}) {
  const webT = useWebT();
  const settings = useGeneralClientSettings();
  const rowLayout = useSidebarRowLayout();

  const projectGroupingOptions: ReadonlyArray<{
    readonly value: GeneralClientSettings["sidebarProjectGroupingMode"];
    readonly label: string;
  }> = [
    { value: "repository", label: webT("settings.general.sidebar.groupingRepository") },
    { value: "repository_path", label: webT("settings.general.sidebar.groupingRepositoryPath") },
    { value: "separate", label: webT("settings.general.sidebar.groupingSeparate") },
  ];
  const projectSortOptions: ReadonlyArray<{
    readonly value: GeneralClientSettings["sidebarProjectSortOrder"];
    readonly label: string;
  }> = [
    { value: "updated_at", label: webT("settings.general.sidebar.sortRecent") },
    { value: "created_at", label: webT("settings.general.sidebar.sortCreated") },
    { value: "manual", label: webT("settings.general.sidebar.sortManual") },
  ];
  const threadSortOptions: ReadonlyArray<{
    readonly value: GeneralClientSettings["sidebarThreadSortOrder"];
    readonly label: string;
  }> = [
    { value: "updated_at", label: webT("settings.general.sidebar.sortRecent") },
    { value: "created_at", label: webT("settings.general.sidebar.sortCreated") },
  ];

  return (
    <V1SettingsSection id="sidebar-navigation" title={webT("settings.general.sidebar.sectionTitle")}>
      <V1SettingsRow
        id="sidebar-view"
        title={webT("settings.general.sidebar.viewTitle")}
        description={webT("settings.general.sidebar.viewDescription")}
        control={<V1SettingsSelect ariaLabel={webT("settings.general.sidebar.viewTitle")} value={settings.projectsSidebarEnabled ? "projects" : "activity"}
          options={[{ value: "activity", label: webT("settings.general.sidebar.viewActivity") }, { value: "projects", label: webT("settings.general.sidebar.viewProjects") }]}
          onValueChange={(next) => { if (next === "activity" || next === "projects") void updateGeneralClientSettings({ projectsSidebarEnabled: next === "projects" }); }} />}
      />
      <V1SettingsRow
        id="sidebar-row-layout"
        title={webT("settings.general.sidebar.rowLayoutTitle")}
        description={webT("settings.general.sidebar.rowLayoutDescription")}
        resetAction={rowLayout !== DEFAULT_SIDEBAR_ROW_LAYOUT ? <V1SettingResetButton label={webT("settings.general.sidebar.rowLayoutResetLabel")} onClick={() => setSidebarRowLayout(DEFAULT_SIDEBAR_ROW_LAYOUT)} /> : null}
        control={<V1SettingsSelect ariaLabel={webT("settings.general.sidebar.rowLayoutTitle")} value={rowLayout}
          options={[{ value: "auto", label: webT("settings.general.sidebar.rowLayoutAuto") }, { value: "two-line", label: webT("settings.general.sidebar.rowLayoutTwoLine") }, { value: "one-line", label: webT("settings.general.sidebar.rowLayoutOneLine") }]}
          onValueChange={(next) => { if (next === "auto" || next === "two-line" || next === "one-line") setSidebarRowLayout(next); }} />}
      />
      <V1SettingsRow
        id="sidebar-project-grouping"
        title={webT("settings.general.sidebar.groupingTitle")}
        description={webT("settings.general.sidebar.groupingDescription")}
        resetAction={
          settings.sidebarProjectGroupingMode !==
          DEFAULT_GENERAL_CLIENT_SETTINGS.sidebarProjectGroupingMode ? (
            <V1SettingResetButton
              label={webT("settings.general.sidebar.groupingResetLabel")}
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
            options={projectGroupingOptions}
            ariaLabel={webT("settings.general.sidebar.groupingTitle")}
            onValueChange={(next) => {
              const match = projectGroupingOptions.find((option) => option.value === next);
              if (match) {
                void updateGeneralClientSettings({ sidebarProjectGroupingMode: match.value });
              }
            }}
          />
        }
      />

      <V1SettingsRow
        id="sidebar-project-sort"
        title={webT("settings.general.sidebar.projectSortTitle")}
        description={webT("settings.general.sidebar.projectSortDescription")}
        resetAction={
          settings.sidebarProjectSortOrder !==
          DEFAULT_GENERAL_CLIENT_SETTINGS.sidebarProjectSortOrder ? (
            <V1SettingResetButton
              label={webT("settings.general.sidebar.projectSortResetLabel")}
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
            options={projectSortOptions}
            ariaLabel={webT("settings.general.sidebar.projectSortTitle")}
            onValueChange={(next) => {
              const match = projectSortOptions.find((option) => option.value === next);
              if (match) {
                void updateGeneralClientSettings({ sidebarProjectSortOrder: match.value });
              }
            }}
          />
        }
      />

      <V1SettingsRow
        id="sidebar-thread-sort"
        title={webT("settings.general.sidebar.threadSortTitle")}
        description={webT("settings.general.sidebar.threadSortDescription")}
        resetAction={
          settings.sidebarThreadSortOrder !==
          DEFAULT_GENERAL_CLIENT_SETTINGS.sidebarThreadSortOrder ? (
            <V1SettingResetButton
              label={webT("settings.general.sidebar.threadSortResetLabel")}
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
            options={threadSortOptions}
            ariaLabel={webT("settings.general.sidebar.threadSortTitle")}
            onValueChange={(next) => {
              const match = threadSortOptions.find((option) => option.value === next);
              if (match) {
                void updateGeneralClientSettings({ sidebarThreadSortOrder: match.value });
              }
            }}
          />
        }
      />

      <V1SettingsRow
        id="destination-rail-layout"
        title={webT("settings.general.sidebar.railTitle")}
        description={webT("settings.general.sidebar.railDescription")}
        status={
          railCustomized
            ? webT("settings.general.sidebar.railCustomized")
            : webT("settings.general.sidebar.railDefault")
        }
        control={
          onResetRail ? (
            <V1SettingsButton
              variant="outline"
              size="compact"
              disabled={!railCustomized}
              onClick={onResetRail}
            >
              {webT("settings.general.sidebar.railReset")}
            </V1SettingsButton>
          ) : null
        }
      />
    </V1SettingsSection>
  );
}

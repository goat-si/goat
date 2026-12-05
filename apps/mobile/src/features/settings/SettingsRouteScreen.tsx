import {
  navigationCustomizationAvailable,
  overflowNavigationTabs,
} from "../workspace/navigation-tab-order";
import {
  NAVIGATION_TAB_ICONS,
  WORKSPACE_TAB_LABELS,
  useNavigationTabOrder,
  useHiddenNavigationTabs,
} from "../workspace/navigation-tabs";
import { currentWorkspaceSelections } from "../workspace/workspace-selection-store";
import { rememberedSettingsPage } from "../workspace/workspace-tab-navigation";
import { useSelectWorkspaceTab } from "../workspace/useSelectWorkspaceTab";
import { useWorkspaceTabs } from "../workspace/WorkspaceTabsContext";
import {
  ScreenScrollView as ScrollView,
  ScreenScrollViewBottomInset,
} from "../../components/ui/ScreenScrollView";
import { EmptyState } from "../../components/ui/EmptyState";
import { GOAT_CONNECT_COMING_SOON, isGoatConnectEnabled } from "@goat/shared/goatConnect";
import * as Dialog from "../../components/ui/Dialog";
import { MemoryEnvironmentEntry } from "./SettingsMemoryRouteScreen";
import { useMobileGoatBotHomeSettings } from "../goat-bot/useMobileGoatBotHomeSettings";
import type { GoatSettingsPageTarget } from "./components/goat-settings-page-targets";
import { useAuth, useUser } from "@clerk/expo";
import { useNavigation, useNavigationState } from "@react-navigation/native";
import { use, useMemo, type ComponentProps, type ReactNode } from "react";
import { Linking, Platform, View } from "react-native";
import { useWorkspaceSurface } from "../workspace/useWorkspaceSurface";
import { useDeviceType } from "../../native/native-layout-metrics";
import { useCompactWorkspaceTabs } from "../workspace/useSystemWorkspaceTabBar";
import { deriveProjectGroupLabel } from "@goat/client-runtime/state/project-grouping";
import { useSafeAreaInsets } from "react-native-safe-area-context";

import { hasCloudPublicConfig } from "../cloud/publicConfig";
import { useAdaptiveWorkspaceLayout } from "../layout/AdaptiveWorkspaceLayout";
import { useEnvironments } from "../../state/environments";
import { useSavedRemoteConnections } from "../../state/use-remote-environment-registry";
import {
  isGoat2PenTarget,
  resolveSettingsSurfaceVisibility,
  type SettingsSurfaceVisibility,
} from "./SettingsRouteScreen.logic";
import { SettingsRow } from "./components/SettingsRow";
import { SettingsSection, SettingsSidebarContext } from "./components/SettingsSection";
import { SettingsScreen } from "./components/SettingsScreen";
import type { SettingsPageTarget } from "./components/settings-page-targets";
import {
  AndroidSettingsEnvironmentFilter,
  SettingsEnvironmentFilterHeader,
} from "./components/SettingsEnvironmentFilterHeader";
import { useSettingsEnvironmentFilter } from "./settings-environment-filter";
import { filterSettingsSections } from "./settings-search";
import { NativePrimaryColumnContext } from "../../native/v5-workspace-context";
import { useGT, useLanguagePreference } from "../../i18n/I18nProvider";
import { nativeLanguageName } from "@goat/client-runtime/locales";
import { SUPPORTED_LOCALES } from "../../i18n/locales";

export function SettingsRouteScreen() {
  const gt = useGT();
  const surface = useWorkspaceSurface();
  const deviceType = useDeviceType();
  const compactTabs = useCompactWorkspaceTabs();
  const workspace = useWorkspaceTabs();
  const { layout } = useAdaptiveWorkspaceLayout();
  const inSidebar = use(NativePrimaryColumnContext) !== null && layout.usesSplitView;
  // The page open beside the list: the route right above the Settings tab's route. While
  // another tab is open this list stays mounted, hidden, and must keep showing the page Settings
  // reopens on; otherwise returning shows it unselected for a frame before the page arrives.
  const selected = useNavigationState((state) => {
    const list = state.routes.findIndex((route) => route.name === "Settings");
    return list < 0
      ? rememberedSettingsPage(currentWorkspaceSelections())
      : (state.routes[list + 1]?.name ?? null);
  });
  const sidebar = useMemo(() => (inSidebar ? { selected } : null), [inSidebar, selected]);
  const { environments } = useEnvironments();
  const { selectedTargets } = useSettingsEnvironmentFilter();
  const visibility = useMemo(
    () =>
      resolveSettingsSurfaceVisibility({
        hasCloudConfig: hasCloudPublicConfig(),
        isGoatConnectEnabled: isGoatConnectEnabled(),
        environments,
        selectedTargets,
      }),
    [environments, selectedTargets],
  );
  const content = visibility.showAccountRow ? (
    <ConfiguredSettingsRouteScreen visibility={visibility} />
  ) : (
    <LocalSettingsRouteScreen visibility={visibility} />
  );

  return (
    <SettingsSidebarContext value={sidebar}>
      <View className={`flex-1 ${inSidebar ? surface.className : "bg-screen"}`}>
        <SettingsEnvironmentFilterHeader />
        <ScreenScrollViewBottomInset value={deviceType === "pad" || compactTabs ? 80 : 0}>
          {Platform.OS === "android" ? (
            <SettingsScreen
              title={gt("Settings")}
              trailing={<AndroidSettingsEnvironmentFilter />}
              search={
                workspace
                  ? {
                      value: workspace.state.tabs.settings.query,
                      onChangeText: (query) =>
                        workspace.dispatch({ type: "query", tab: "settings", query }),
                      placeholder: gt("Search settings"),
                    }
                  : undefined
              }
            >
              {content}
            </SettingsScreen>
          ) : (
            content
          )}
        </ScreenScrollViewBottomInset>
      </View>
    </SettingsSidebarContext>
  );
}

type SettingsListRow = ComponentProps<typeof SettingsRow> & {
  readonly id: string;
  /** Rendered instead of a plain row when the row needs its own hooks (GOAT memory entries). */
  readonly element?: ReactNode;
};

interface SettingsListSection {
  readonly title?: string;
  readonly rows: readonly SettingsListRow[];
}

function ConfiguredSettingsRouteScreen(props: {
  readonly visibility: SettingsSurfaceVisibility;
}) {
  const gt = useGT();
  const navigation = useNavigation();
  const { isLoaded, isSignedIn } = useAuth({ treatPendingAsSignedOut: true });
  const { user } = useUser();
  const { savedConnectionsById } = useSavedRemoteConnections();
  const accountLabel = !isLoaded
    ? gt("Checking")
    : !isSignedIn
      ? gt("Sign in")
      : (user?.primaryEmailAddress?.emailAddress ?? gt("Signed in"));

  return (
    <SettingsList
      visibility={props.visibility}
      connections={[
        {
          id: "account",
          icon: "person.crop.circle",
          label: gt("GOAT Account"),
          value: accountLabel,
          disabled: !isLoaded,
          onPress: () => navigation.navigate("SettingsAuth"),
        },
        ...(props.visibility.showHubDevicesRow ? [hubDevicesRow] : []),
        machinesRow(gt, Object.keys(savedConnectionsById).length),
        ...(props.visibility.showNotificationsRow ? [notificationsRow(gt("Notifications"))] : []),
      ]}
    />
  );
}

function LocalSettingsRouteScreen(props: { readonly visibility: SettingsSurfaceVisibility }) {
  const gt = useGT();
  const { savedConnectionsById } = useSavedRemoteConnections();
  return (
    <SettingsList
      visibility={props.visibility}
      connections={[
        ...(props.visibility.showHubDevicesRow ? [hubDevicesRow] : []),
        machinesRow(gt, Object.keys(savedConnectionsById).length),
        ...(props.visibility.showNotificationsRow ? [notificationsRow(gt("Notifications"))] : []),
        ...(props.visibility.showGoatConnectComingSoonRow ? [goatConnectComingSoonRow] : []),
      ]}
    />
  );
}

function notificationsRow(label: string): SettingsListRow {
  return {
    id: "SettingsNotifications",
    icon: "bell.badge",
    label,
    target: "SettingsNotifications",
  };
}

const hubDevicesRow: SettingsListRow = {
  id: "SettingsHubNodes",
  icon: "desktopcomputer",
  label: "Hub devices",
  target: "SettingsHubNodes",
};

const goatConnectComingSoonRow: SettingsListRow = {
  id: "goat-connect",
  icon: "globe",
  label: `${GOAT_CONNECT_COMING_SOON.title} · ${GOAT_CONNECT_COMING_SOON.status}`,
  value: GOAT_CONNECT_COMING_SOON.description,
  valuePosition: "below",
  onPress: () => {
    void Linking.openURL(GOAT_CONNECT_COMING_SOON.guideUrl).catch(() => {
      Dialog.alert("Could not open guide", "Try opening the Tailscale guide again.");
    });
  },
};

/** Paired machines, named as GOAT 2 names them everywhere else; "None" before the first pairing. */
function machinesRow(gt: ReturnType<typeof useGT>, count: number): SettingsListRow {
  return {
    id: "SettingsEnvironments",
    icon: "desktopcomputer",
    label: gt("Machines"),
    value: count > 0 ? `${count}` : gt("None"),
    valuePosition: "trailing",
    target: "SettingsEnvironments",
  };
}

function SettingsList(props: {
  readonly connections: readonly SettingsListRow[];
  readonly visibility: SettingsSurfaceVisibility;
}) {
  const gt = useGT();
  // UIKit's scroll-edge material takes the scroll view's own color; like the chat list, match
  // the sidebar's surface so the bar doesn't darken over content at rest.
  // Grouped cards only lift off the screen surface; the drawer is as dark as they are.
  const listSurface = use(SettingsSidebarContext) ? "bg-drawer" : "bg-screen";
  const insets = useSafeAreaInsets();
  const workspace = useWorkspaceTabs();
  const query = workspace?.state.tabs.settings.query ?? "";
  const overflowRows = useOverflowRows();
  const indexSections = useSettingsIndexSections(props.visibility);
  const sections = filterSettingsSections(
    [
      { rows: overflowRows },
      { title: gt("Connections"), rows: props.connections },
      ...indexSections,
    ],
    query,
  );

  return (
    <View collapsable={false} className="flex-1">
      <ScrollView
        contentInsetAdjustmentBehavior="automatic"
        keyboardShouldPersistTaps="handled"
        showsVerticalScrollIndicator={false}
        className={`flex-1 ${listSurface}`}
        contentContainerClassName="gap-4 px-5 pt-4"
        contentContainerStyle={{
          // The workspace's clearance keeps the last row above its search field and keyboard.
          paddingBottom: Math.max(
            Math.max(insets.bottom, 18) + 18,
            workspace?.bottomClearance ?? 0,
          ),
        }}
      >
        {sections.length ? (
          sections.map((section) => (
            <SettingsSection key={section.title ?? "tabs"} title={section.title}>
              {section.rows.map(({ id, element, ...row }) =>
                element === undefined ? (
                  <SettingsRow key={id} {...row} />
                ) : (
                  <View key={id}>{element}</View>
                ),
              )}
            </SettingsSection>
          ))
        ) : (
          <EmptyState
            variant="plain"
            title={gt("No results")}
            detail={gt("No settings match “{query}”.", { query: query.trim() })}
          />
        )}
      </ScrollView>
    </View>
  );
}

function useSettingsIndexSections(
  visibility: SettingsSurfaceVisibility,
): SettingsListSection[] {
  const gt = useGT();
  const language = useLanguagePreference();
  const { selectedTargets, projectGroups, selectedProjectKey } = useSettingsEnvironmentFilter();
  const serverTargets = selectedTargets.filter((target) => !isGoat2PenTarget(target));
  const noServerTargets = serverTargets.length === 0;
  const selectedProject = projectGroups.find((group) => group.key === selectedProjectKey);
  const scopedProjectMembers =
    selectedProject?.members
      .map((member) => member.project)
      .filter((project) =>
        selectedTargets.some((target) => target.environmentId === project.environmentId),
      ) ?? [];
  const projectLabel =
    selectedProject && scopedProjectMembers.length > 0
      ? deriveProjectGroupLabel({
          groupKey: selectedProject.key,
          representative: scopedProjectMembers[0]!,
          members: scopedProjectMembers,
        })
      : (selectedProject?.label ?? gt("Unavailable project"));
  const { supported: goatBotHomeSupported } = useMobileGoatBotHomeSettings();
  const page = (
    target: SettingsPageTarget | GoatSettingsPageTarget,
    icon: SettingsListRow["icon"],
    label: string,
    extra?: Pick<SettingsListRow, "disabled" | "value">,
  ): SettingsListRow => ({ id: target, icon, label, target, ...extra });
  const serverPage = (target: SettingsPageTarget, icon: SettingsListRow["icon"], label: string) =>
    page(target, icon, label, { disabled: noServerTargets });
  return [
    {
      title: gt("Interface"),
      rows: [
        page("SettingsAppearance", "paintbrush", gt("Appearance")),
        page("SettingsLanguage", "globe", gt("Language"), {
          value: SUPPORTED_LOCALES.includes(language)
            ? nativeLanguageName(language)
            : gt("System default"),
        }),
        ...(navigationCustomizationAvailable()
          ? [page("SettingsNavigation", "line.3.horizontal", gt("Navigation tabs"))]
          : []),
        ...(Platform.OS === "ios" ? [page("SettingsKeyboard", "keyboard", gt("Keyboard"))] : []),
        page("SettingsMicrophone", "mic", gt("Microphone")),
      ],
    },
    {
      title: gt("Automations"),
      rows: [
        ...(goatBotHomeSupported ? [page("SettingsGoatBot", "text.bubble", "GOAT Bot")] : []),
        ...(goatBotHomeSupported ? [page("SettingsChannels", "bubble.left.and.bubble.right", "Channels")] : []),
        page("SettingsDecisionInbox", "questionmark.bubble", gt("Decision inbox")),
        ...(visibility.showScheduledTasksRow
          ? [page("SettingsScheduledTasks", "clock", gt("Scheduled tasks"))]
          : []),
      ],
    },
    {
      title: gt("Projects & threads"),
      rows: [
        ...(selectedProjectKey !== null
          ? [page("SettingsProjectOverview", "folder", gt("Overview"), { value: projectLabel })]
          : []),
        page("SettingsOrganization", "folder", gt("Project grouping")),
        page("SettingsThreads", "text.bubble", gt("Thread behavior")),
        page("SettingsFollowUp", "arrow.turn.left.up", gt("Follow-ups")),
        page("SettingsArchive", "archivebox", gt("Archived threads")),
      ],
    },
    ...(visibility.showServerSettingsSection
      ? [
          {
            title: "Server settings",
            rows: [
              ...serverTargets.map(
                (target): SettingsListRow => ({
                  id: `memory-${target.environmentId}`,
                  icon: "brain",
                  label: "Memory",
                  element: <MemoryEnvironmentEntry environmentId={target.environmentId} />,
                }),
              ),
              serverPage("SettingsProviderAccounts", "person.crop.circle", "Provider accounts"),
              serverPage("SettingsEnvironmentNewThreads", "text.bubble", "New threads"),
              serverPage(
                "SettingsEnvironmentSourceControl",
                "arrow.triangle.branch",
                gt("Source control"),
              ),
              serverPage("SettingsEnvironmentAgentBehavior", "text.alignleft", "Agent behavior"),
              serverPage("SettingsEnvironmentMaintenance", "arrow.clockwise", gt("Maintenance")),
            ],
          },
        ]
      : []),
    {
      title: gt("App"),
      rows: [page("SettingsAbout", "info.circle", gt("About GOAT 2"))],
    },
  ];
}

function useOverflowRows(): SettingsListRow[] {
  const order = useNavigationTabOrder();
  const hidden = useHiddenNavigationTabs();
  const { layout } = useAdaptiveWorkspaceLayout();
  const tabs =
    Platform.OS === "android" && layout.usesSplitView ? [] : overflowNavigationTabs(order, hidden);
  const selectTab = useSelectWorkspaceTab();
  return tabs.map((tab) => ({
    id: tab,
    icon: NAVIGATION_TAB_ICONS[tab],
    label: WORKSPACE_TAB_LABELS[tab],
    onPress: () => selectTab(tab),
  }));
}

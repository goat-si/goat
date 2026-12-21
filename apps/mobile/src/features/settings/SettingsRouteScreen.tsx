import {
  navigationCustomizationAvailable,
  overflowNavigationTabs,
} from "../workspace/navigation-tab-order";
import {
  NAVIGATION_TAB_ICONS,
  useNavigationTabOrder,
  useHiddenNavigationTabs,
} from "../workspace/navigation-tabs";
import { localizedWorkspaceTabLabel } from "../workspace/workspace-tab-labels";
import { currentWorkspaceSelections } from "../workspace/workspace-selection-store";
import { rememberedSettingsPage } from "../workspace/workspace-tab-navigation";
import { useSelectWorkspaceTab } from "../workspace/useSelectWorkspaceTab";
import { useWorkspaceTabs } from "../workspace/WorkspaceTabsContext";
import {
  ScreenScrollView as ScrollView,
  ScreenScrollViewBottomInset,
} from "../../components/ui/ScreenScrollView";
import { EmptyState } from "../../components/ui/EmptyState";
import { GOAT_CONNECT_COMING_SOON, isGoatConnectEnabled } from "@goat2/client/goat-connect";
import * as Dialog from "../../components/ui/Dialog";
import { MemoryEnvironmentEntry } from "./SettingsMemoryEntryPoints";
import { useMobileGoatBotHomeSettings } from "../goat-bot/useMobileGoatBotHomeSettings";
import type { GoatSettingsPageTarget } from "./components/goat-settings-page-targets";
import { useNavigationState } from "@react-navigation/native";
import { use, useMemo, type ComponentProps, type ReactNode } from "react";
import { Linking, Platform, View } from "react-native";
import { useWorkspaceSurface } from "../workspace/useWorkspaceSurface";
import { usePaneVisible } from "../../lib/paneVisibility";
import { useDeviceType } from "../../native/native-layout-metrics";
import { useCompactWorkspaceTabs } from "../workspace/useSystemWorkspaceTabBar";
import { museDockBottomClearance } from "../workspace/workspace-tabs-state";
import { deriveProjectGroupLabel } from "@goat2/client-runtime/state/project-grouping";
import { useSafeAreaInsets } from "react-native-safe-area-context";

import { hasCloudPublicConfig } from "../cloud/publicConfig";
import { useAdaptiveWorkspaceLayout } from "../layout/AdaptiveWorkspaceLayout";
import { useEnvironments } from "../../state/environments";
import { useFleetMachineCounts } from "../../state/use-fleet-machine-counts";
import { useSavedRemoteConnections } from "../../state/use-remote-environment-registry";
import {
  isGoat2PenTarget,
  resolveSettingsSurfaceVisibility,
  type SettingsSurfaceVisibility,
} from "./SettingsRouteScreen.logic";
import { SettingsRow } from "./components/SettingsRow";
import { SettingsSection, SettingsSidebarContext } from "./components/SettingsSection";
import { MobileSetupChecklistSection } from "./onboarding/MobileSetupChecklistSection";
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
import { nativeLanguageName } from "@goat2/client/locales";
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
  const content = <LocalSettingsRouteScreen visibility={visibility} />;

  const compactDockInset = compactTabs
    ? museDockBottomClearance({ bottomInset: 0, showsComposer: false })
    : 0;

  return (
    <SettingsSidebarContext value={sidebar}>
      <View className={`flex-1 ${inSidebar ? surface.className : "bg-screen"}`}>
        <SettingsEnvironmentFilterHeader />
        <ScreenScrollViewBottomInset value={deviceType === "pad" ? 80 : compactDockInset}>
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
  readonly searchTerms?: readonly string[];
  /** Rendered instead of a plain row when the row needs its own hooks (GOAT memory entries). */
  readonly element?: ReactNode;
};

interface SettingsListSection {
  readonly title?: string;
  readonly rows: readonly SettingsListRow[];
}

function LocalSettingsRouteScreen(props: { readonly visibility: SettingsSurfaceVisibility }) {
  const gt = useGT();
  const paneVisible = usePaneVisible();
  const { savedConnectionsById } = useSavedRemoteConnections();
  const { fleetTotal } = useFleetMachineCounts({ visible: paneVisible });
  return (
    <SettingsList
      visibility={props.visibility}
      connections={[
        ...(props.visibility.showGoat2AccountRow ? [goat2AccountRow(gt)] : []),
        ...(props.visibility.showHubDevicesRow ? [hubDevicesRow(gt)] : []),
        machinesRow(gt, Object.keys(savedConnectionsById).length, fleetTotal),
        ...(props.visibility.showNotificationsRow ? [notificationsRow(gt("Notifications"))] : []),
        ...(props.visibility.showGoatConnectComingSoonRow ? [goatConnectComingSoonRow(gt)] : []),
      ]}
    />
  );
}

function goat2AccountRow(gt: ReturnType<typeof useGT>): SettingsListRow {
  return {
    id: "SettingsAccount",
    icon: "person.crop.circle",
    label: gt("Account"),
    target: "SettingsAccount",
  };
}

function notificationsRow(label: string): SettingsListRow {
  return {
    id: "SettingsNotifications",
    icon: "bell.badge",
    label,
    target: "SettingsNotifications",
  };
}

function hubDevicesRow(gt: ReturnType<typeof useGT>): SettingsListRow {
  return {
    id: "SettingsHubNodes",
    icon: "desktopcomputer",
    label: gt("Hub devices"),
    target: "SettingsHubNodes",
  };
}

function goatConnectComingSoonRow(gt: ReturnType<typeof useGT>): SettingsListRow {
  return {
    id: "goat-connect",
    icon: "globe",
    label: `${GOAT_CONNECT_COMING_SOON.title} · ${GOAT_CONNECT_COMING_SOON.status}`,
    value: GOAT_CONNECT_COMING_SOON.description,
    valuePosition: "below",
    onPress: () => {
      void Linking.openURL(GOAT_CONNECT_COMING_SOON.guideUrl).catch(() => {
        Dialog.alert(gt("Could not open guide"), gt("Try opening the Tailscale guide again."));
      });
    },
  };
}

/** Direct paired hosts, with relayed fleet total when the Hub exposes additional machines; "None" before pairing. */
function machinesRow(
  gt: ReturnType<typeof useGT>,
  pairedCount: number,
  fleetCount: number,
): SettingsListRow {
  const value =
    pairedCount === 0
      ? gt("None")
      : fleetCount > pairedCount
        ? gt("{paired} · {fleet} in fleet", { paired: pairedCount, fleet: fleetCount })
        : `${pairedCount}`;
  return {
    id: "SettingsEnvironments",
    icon: "desktopcomputer",
    label: gt("Paired hosts"),
    searchTerms: [gt("Machines")],
    value,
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
  const compactTabs = useCompactWorkspaceTabs();
  const deviceType = useDeviceType();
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
          // On compact iOS phones and iPad, ScreenScrollViewBottomInset already reserves the bottom
          // tab bar height above the automatic safe area; keep modest trailing padding so the bottom
          // "App" section clears the bar cleanly without double-counting.
          paddingBottom:
            compactTabs || deviceType === "pad"
              ? 24
              : Math.max(Math.max(insets.bottom, 18) + 18, workspace?.bottomClearance ?? 0),
        }}
      >
        {query.trim().length === 0 ? (
          <MobileSetupChecklistSection visibility={props.visibility} />
        ) : null}
        {sections.length ? (
          sections.map((section) => (
            <SettingsSection key={section.title ?? "tabs"} title={section.title}>
              {section.rows.map(({ id, element, searchTerms: _searchTerms, ...row }) =>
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
  const goat2Targets = selectedTargets.filter(isGoat2PenTarget);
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
  // Each entry hides itself unless that host can open Memory.
  const memoryRow = (target: (typeof selectedTargets)[number]): SettingsListRow => ({
    id: `memory-${target.environmentId}`,
    icon: "book",
    label: gt("Memory"),
    element: <MemoryEnvironmentEntry environmentId={target.environmentId} />,
  });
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
        ...(goatBotHomeSupported ? [page("SettingsGoatBot", "text.bubble", gt("GOAT Bot"))] : []),
        ...(goatBotHomeSupported ? [page("SettingsChannels", "bubble.left.and.bubble.right", gt("Channels"))] : []),
        ...(goatBotHomeSupported ? [page("SettingsConnectors", "square.grid.2x2", gt("Connectors"))] : []),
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
        // GOAT 2 hosts have no Server settings section; their Memory sits with projects.
        ...goat2Targets.map(memoryRow),
      ],
    },
    ...(visibility.showServerSettingsSection
      ? [
          {
            title: gt("Server settings"),
            rows: [
              ...serverTargets.map(memoryRow),
              serverPage("SettingsProviderAccounts", "person.crop.circle", gt("Provider accounts")),
              serverPage("SettingsEnvironmentNewThreads", "text.bubble", gt("New threads")),
              serverPage(
                "SettingsEnvironmentSourceControl",
                "arrow.triangle.branch",
                gt("Source control"),
              ),
              serverPage("SettingsEnvironmentAgentBehavior", "text.alignleft", gt("Agent behavior")),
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
  const gt = useGT();
  const order = useNavigationTabOrder();
  const hidden = useHiddenNavigationTabs();
  const { layout } = useAdaptiveWorkspaceLayout();
  const tabs =
    Platform.OS === "android" && layout.usesSplitView ? [] : overflowNavigationTabs(order, hidden);
  const selectTab = useSelectWorkspaceTab();
  return tabs.map((tab) => ({
    id: tab,
    icon: NAVIGATION_TAB_ICONS[tab],
    label: localizedWorkspaceTabLabel(tab, gt),
    onPress: () => selectTab(tab),
  }));
}

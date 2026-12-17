import { isDraftThreadRoute } from "./features/threads/thread-route-state";
import { createWorkspaceStackNavigator } from "./features/layout/createWorkspaceStackNavigator";
import {
  createPathConfigForStaticNavigation,
  CommonActions,
  getPathFromState,
  NavigationState,
  StackActions,
  useNavigation,
} from "@react-navigation/native";
import {
  createNativeStackScreen,
  type NativeStackNavigationOptions,
} from "@react-navigation/native-stack";
import { createElement, useEffect, useRef, type ComponentType, type ReactNode } from "react";
import { Platform, Pressable, ScrollView, StyleSheet } from "react-native";
import { useResolveClassNames } from "uniwind";
import { AppText as Text } from "./components/ui/AppText";
import { useMotionReduced } from "./components/motion/useMotionReduced";
import {
  buildRootStackScreenOptions,
  extractRoutePresentations,
} from "./components/motion/stackTransitionOptions";
import { useUniwindTheme } from "./lib/useUniwindTheme";
import { useSafeGT } from "./i18n/safeGT";
import { getCompactBrandHeaderOptions } from "./components/CompactBrandTitle";
import { WorkspaceConnectionStatusProvider } from "./features/home/WorkspaceConnectionTitle";
import { WorkspaceRootScreen } from "./features/workspace/WorkspaceRootScreen";
import { AndroidWorkspaceTabsProvider } from "./features/workspace/AndroidWorkspaceTabsProvider";
import {
  RenderErrorBoundary,
  RenderFailureView,
  type RenderFailureProps,
} from "./components/RenderErrorBoundary";
import { AdaptiveWorkspaceLayout } from "./features/layout/AdaptiveWorkspaceLayout";
import { selectedPullRequestKey } from "./features/pull-requests/pullRequestSelection";
import {
  HardwareKeyboardCommandOverlay,
  HardwareKeyboardCommandProvider,
} from "./features/keyboard/HardwareKeyboardCommandProvider";
import { ExistingThreadSettingsRouteProvider } from "./features/threads/existing-thread-settings-route";
import { draftRouteFlowProps } from "./draft-route-flow";
import * as Deferred from "./deferred-route-screens";
import {
  useAfterFirstFrameReady,
  usePostPaintReady,
} from "./deferred-startup-coordinators";
import { resolveRootStackLocations } from "./root-stack-locations";
import { registerMobileMediaStudioNavigation } from "./features/media-gen/events";
import { rootNavigationRef } from "./lib/rootNavigation";
import { NewTaskFlowProvider } from "./features/threads/new-task-flow-provider";
import { goatSettingsScreens } from "./features/settings/goat-settings-screens";
import { SettingsEnvironmentFilterProvider } from "./features/settings/settings-environment-filter";
import { openSettings, settingsOpenIn } from "./features/settings/settings-navigation";
import { DEFAULT_SETTINGS_PAGE } from "./features/workspace/workspace-tab-navigation";
import {
  isWorkspaceOverlayRoute,
  registerPresentedRoutes,
} from "./features/layout/workspace-overlay-routes";
import { useIncomingShare } from "./features/sharing/IncomingShareProvider";
import {
  EMPTY_INCOMING_SHARE_PRESENTATION_STATE,
  transitionIncomingSharePresentation,
} from "./features/sharing/incoming-share-presentation";
import { NATIVE_LIQUID_GLASS_SUPPORTED } from "./native/native-glass";
import { useRequiredAdaptiveViewport } from "./native/adaptive-layout-context";
import { nativeHeaderScrollEdgeEffects } from "./native/StackHeader";
import { HORIZONTAL_FORM_SHEET_OPTIONS, formSheetDetents } from "./native/sheet-surface";
import {
  selectWorkspaceDetail,
  workspaceDetailRouter,
} from "./features/workspace/workspace-detail-selection";
const HEADER_SCROLL_EDGE_EFFECTS = nativeHeaderScrollEdgeEffects(Platform.OS, Platform.Version);
registerMobileMediaStudioNavigation((environmentId) => {
  if (rootNavigationRef.isReady()) rootNavigationRef.dispatch(CommonActions.navigate("MediaStudio", { environmentId }));
});
// Keep Android 15 Material 3 sheet corners consistent across every routed formSheet.
const ANDROID_FORM_SHEET_OPTIONS = {
  ...HORIZONTAL_FORM_SHEET_OPTIONS,
  ...(Platform.OS === "android" ? { sheetCornerRadius: 28 } : {}),
};
type AppScreenOptions = NativeStackNavigationOptions & {
  readonly unstable_navigationItemStyle?: "editor";
  readonly unstable_headerMinimizationBehavior?: "onScrollUp" | "never";
};
const GLASS_HEADER_OPTIONS: AppScreenOptions = {
  headerBackButtonDisplayMode: "minimal",
  headerBackTitle: "",
  headerLargeTitle: false,
  headerShadowVisible: false,
  headerShown: true,
  headerStyle: NATIVE_LIQUID_GLASS_SUPPORTED ? { backgroundColor: "transparent" } : undefined,
  headerTitleStyle: { fontSize: 18, fontWeight: "600" },
  headerTransparent: NATIVE_LIQUID_GLASS_SUPPORTED,
  scrollEdgeEffects: NATIVE_LIQUID_GLASS_SUPPORTED ? HEADER_SCROLL_EDGE_EFFECTS : undefined,
  unstable_navigationItemStyle: NATIVE_LIQUID_GLASS_SUPPORTED ? "editor" : undefined,
};
// Hiding Android's native header after mount can leave detail panes measured short.
// These screens render their own Material toolbar, so hide it from the first layout.
const DETAIL_HEADER_OPTIONS: AppScreenOptions = {
  ...GLASS_HEADER_OPTIONS,
  headerShown: Platform.OS !== "android",
};

// Like Messages on the Duo: reading back through history (scrolling up) minimizes the
// header, and reversing toward the latest message restores it. Other devices ignore it.
const THREAD_HEADER_OPTIONS: AppScreenOptions = {
  ...DETAIL_HEADER_OPTIONS,
  unstable_headerMinimizationBehavior: "onScrollUp",
};

// The Duo minimizes headers on scroll down by default. Home and the pull request lists
// stutter against it on hardware (not reproducible in the simulator), so they keep theirs.
const FIXED_DUO_HEADER: AppScreenOptions = { unstable_headerMinimizationBehavior: "never" };

const SOLID_HEADER_OPTIONS: AppScreenOptions = {
  headerBackButtonDisplayMode: "minimal",
  headerBackTitle: "",
  headerLargeTitle: false,
  headerShadowVisible: false,
  headerShown: true,
  headerTitleStyle: { fontSize: 18, fontWeight: "600" },
  headerTransparent: false,
  unstable_navigationItemStyle: Platform.OS === "ios" ? "editor" : undefined,
};

const SHEET_SOLID_HEADER_OPTIONS: AppScreenOptions = {
  ...SOLID_HEADER_OPTIONS,
  unstable_navigationItemStyle: undefined,
};

const SHEET_GLASS_HEADER_OPTIONS: AppScreenOptions = {
  ...GLASS_HEADER_OPTIONS,
  unstable_navigationItemStyle: undefined,
};

const SHOWCASE_ENABLED = process.env.EXPO_PUBLIC_SHOWCASE === "1";

let legalHeaderButtonsModule:
  | {
      readonly SettingsLegalDocumentCloseHeaderButton: ComponentType;
      readonly SettingsLegalDocumentExternalHeaderButton: ComponentType;
    }
  | undefined;
function loadLegalHeaderButtons() {
  legalHeaderButtonsModule ??= require("./features/settings/components/SettingsLegalDocumentHeaderButtons") as {
    readonly SettingsLegalDocumentCloseHeaderButton: ComponentType;
    readonly SettingsLegalDocumentExternalHeaderButton: ComponentType;
  };
  return legalHeaderButtonsModule;
}
function DeferredSettingsLegalDocumentCloseHeaderButton() {
  return createElement(loadLegalHeaderButtons().SettingsLegalDocumentCloseHeaderButton);
}
function DeferredSettingsLegalDocumentExternalHeaderButton() {
  return createElement(loadLegalHeaderButtons().SettingsLegalDocumentExternalHeaderButton);
}

let notificationNavigationModule:
  | { readonly useAgentNotificationNavigation: (pathname: string, state: NavigationState) => void }
  | undefined;
function ActiveAgentNotificationCoordinator(props: {
  readonly pathname: string;
  readonly state: NavigationState;
}) {
  notificationNavigationModule ??= require("./features/agent-awareness/notificationNavigation") as {
    readonly useAgentNotificationNavigation: (pathname: string, state: NavigationState) => void;
  };
  notificationNavigationModule.useAgentNotificationNavigation(props.pathname, props.state);
  return null;
}
function DeferredAgentNotificationCoordinator(props: {
  readonly pathname: string;
  readonly state: NavigationState;
}) {
  const ready = useAfterFirstFrameReady();
  return ready ? (
    <ActiveAgentNotificationCoordinator pathname={props.pathname} state={props.state} />
  ) : null;
}

let appShortcutsModule: { readonly useAppShortcuts: (state: NavigationState) => void } | undefined;
function ActiveAppShortcutsCoordinator(props: { readonly state: NavigationState }) {
  appShortcutsModule ??= require("./features/shortcuts/useAppShortcuts") as {
    readonly useAppShortcuts: (state: NavigationState) => void;
  };
  appShortcutsModule.useAppShortcuts(props.state);
  return null;
}
function DeferredAppShortcutsCoordinator(props: { readonly state: NavigationState }) {
  const ready = useAfterFirstFrameReady();
  return ready ? <ActiveAppShortcutsCoordinator state={props.state} /> : null;
}

let notesOutboxModule: { readonly useNotesOutboxWorker: () => void } | undefined;
function ActiveNotesOutboxWorker() {
  notesOutboxModule ??= require("./features/notes/notes-state") as {
    readonly useNotesOutboxWorker: () => void;
  };
  notesOutboxModule.useNotesOutboxWorker();
  return null;
}
function DeferredNotesOutboxWorker() {
  const ready = usePostPaintReady();
  return ready ? <ActiveNotesOutboxWorker /> : null;
}

let goatBotHomeWorkerComponent: ComponentType | undefined;
function loadMobileGoatBotHomeWorker(): ComponentType {
  goatBotHomeWorkerComponent ??= (
    require("./features/goat-bot/MobileGoatBotHomeWorker") as {
      readonly MobileGoatBotHomeWorker: ComponentType;
    }
  ).MobileGoatBotHomeWorker;
  return goatBotHomeWorkerComponent;
}
function DeferredMobileGoatBotHomeWorker() {
  const ready = usePostPaintReady();
  return ready ? createElement(loadMobileGoatBotHomeWorker()) : null;
}

let artifactNoticeComponent: ComponentType | undefined;
function loadArtifactNotice(): ComponentType {
  artifactNoticeComponent ??= (
    require("./features/artifacts/ArtifactNotice") as { readonly ArtifactNotice: ComponentType }
  ).ArtifactNotice;
  return artifactNoticeComponent;
}
function DeferredArtifactNotice() {
  const ready = usePostPaintReady();
  return ready ? createElement(loadArtifactNotice()) : null;
}

let showcaseCoordinatorComponent: ComponentType<{ readonly pathname: string }> | undefined;
function loadShowcaseCaptureCoordinator(): ComponentType<{ readonly pathname: string }> {
  showcaseCoordinatorComponent ??= (
    require("./features/showcase/ShowcaseCaptureCoordinator") as {
      readonly ShowcaseCaptureCoordinator: ComponentType<{ readonly pathname: string }>;
    }
  ).ShowcaseCaptureCoordinator;
  return showcaseCoordinatorComponent;
}
function DeferredShowcaseCaptureCoordinator(props: { readonly pathname: string }) {
  if (!SHOWCASE_ENABLED) return null;
  return createElement(loadShowcaseCaptureCoordinator(), props);
}

const LEGAL_DOCUMENT_HEADER_OPTIONS: AppScreenOptions = {
  ...SHEET_SOLID_HEADER_OPTIONS,
  headerShown: Platform.OS !== "android",
  headerBackVisible: false,
  headerLeft: () => <DeferredSettingsLegalDocumentCloseHeaderButton />,
  headerRight: () => <DeferredSettingsLegalDocumentExternalHeaderButton />,
  presentation: "fullScreenModal",
};

// Thread settings keep the Duo's vertical bar so cancel, search, filter and confirm sit in the
// rail. The picker stack spans the sheet so its header reaches the rail, and insets its content.
const THREAD_SETTINGS_SHEET_OPTIONS = {
  presentation: "formSheet" as const,
  sheetAllowedDetents: [1],
  sheetGrabberVisible: true,
  nativeContentInsetHorizontally: false,
};

// The composer's reasoning popover, as tall as its controls like the web popover.
const THREAD_TRAITS_SHEET_OPTIONS = {
  gestureEnabled: true,
  headerShown: false,
  presentation: "formSheet" as const,
  sheetAllowedDetents: "fitToContents" as const,
  sheetGrabberVisible: true,
  ...(Platform.OS === "android" ? { sheetCornerRadius: 28 } : {}),
};

// The model catalog opens over the popover and needs the full height for search and groups.
const THREAD_MODEL_PICKER_OPTIONS = {
  gestureEnabled: true,
  ...(Platform.OS === "android"
    ? { headerShown: false, presentation: "card" as const }
    : { ...SHEET_GLASS_HEADER_OPTIONS, ...THREAD_SETTINGS_SHEET_OPTIONS, title: "Models" }),
};

// Settings pages are root routes so they share the workspace's columns and header. The
// `Settings` route marks the Settings tab as open (see settings-navigation.ts).
const SETTINGS_PAGE_OPTIONS = SHEET_GLASS_HEADER_OPTIONS;

const SETTINGS_SCREENS = {
  Settings: createNativeStackScreen({
    screen: Deferred.SettingsRouteScreen,
    linking: "settings",
    options: {
      ...SETTINGS_PAGE_OPTIONS,
      title: "Settings",
      ...(Platform.OS === "android" ? { animation: "none" as const } : {}),
      // Android draws its own app bar here. Hidden only from inside the screen, the native one
      // showed for the first frame of the Settings tab and pushed the page down.
      headerShown: Platform.OS !== "android",
      headerBackVisible: false,
    },
  }),
  SettingsEnvironments: createNativeStackScreen({
    screen: Deferred.SettingsEnvironmentsRouteScreen,
    linking: "settings/environments",
    options: {
      ...SETTINGS_PAGE_OPTIONS,
      title: "Environments",
    },
  }),
  SettingsEnvironmentDetail: createNativeStackScreen({
    screen: Deferred.SettingsEnvironmentDetailRouteScreen,
    linking: "settings/environments/:environmentId",
    options: { ...SETTINGS_PAGE_OPTIONS, title: "Environment" },
  }),
  SettingsEnvironmentNewThreads: createNativeStackScreen({
    screen: Deferred.SettingsEnvironmentNewThreadsRouteScreen,
    linking: "settings/new-threads",
    options: { ...SETTINGS_PAGE_OPTIONS, title: "New threads" },
  }),
  SettingsEnvironmentSourceControl: createNativeStackScreen({
    screen: Deferred.SettingsEnvironmentSourceControlRouteScreen,
    linking: "settings/source-control",
    options: { ...SETTINGS_PAGE_OPTIONS, title: "Source control" },
  }),
  SettingsEnvironmentAgentBehavior: createNativeStackScreen({
    screen: Deferred.SettingsEnvironmentAgentBehaviorRouteScreen,
    linking: "settings/agent-behavior",
    options: { ...SETTINGS_PAGE_OPTIONS, title: "Agent behavior" },
  }),
  SettingsProviderAccounts: createNativeStackScreen({
    screen: Deferred.SettingsProviderAccountsRouteScreen,
    linking: "settings/provider-accounts",
    options: { ...SETTINGS_PAGE_OPTIONS, title: "Provider accounts" },
  }),
  SettingsEnvironmentMaintenance: createNativeStackScreen({
    screen: Deferred.SettingsEnvironmentMaintenanceRouteScreen,
    linking: "settings/maintenance",
    options: { ...SETTINGS_PAGE_OPTIONS, title: "Maintenance" },
  }),
  SettingsNotifications: createNativeStackScreen({
    screen: Deferred.SettingsNotificationsRouteScreen,
    linking: "settings/notifications",
    options: { ...SETTINGS_PAGE_OPTIONS, title: "Notifications" },
  }),
  SettingsThreads: createNativeStackScreen({
    screen: Deferred.SettingsThreadsRouteScreen,
    linking: "settings/thread-preferences",
    options: { ...SETTINGS_PAGE_OPTIONS, title: "Thread behavior" },
  }),
  SettingsAbout: createNativeStackScreen({
    screen: Deferred.SettingsAboutRouteScreen,
    linking: "settings/about",
    options: { ...SETTINGS_PAGE_OPTIONS, title: "About GOAT 2" },
  }),
  SettingsEnvironmentNew: createNativeStackScreen({
    screen: Deferred.ConnectionsNewRouteScreen,
    linking: "settings/environment-new",
    options: {
      ...SETTINGS_PAGE_OPTIONS,
      title: "Add Environment",
    },
  }),
  SettingsArchive: createNativeStackScreen({
    screen: Deferred.ArchivedThreadsRouteScreen,
    linking: "settings/archive",
    options: {
      ...SETTINGS_PAGE_OPTIONS,
      title: "Archived threads",
    },
  }),
  SettingsNavigation: createNativeStackScreen({
    screen: Deferred.SettingsNavigationRouteScreen,
    linking: "settings/navigation-tabs",
    options: { ...SETTINGS_PAGE_OPTIONS, title: "Navigation tabs" },
  }),
  SettingsAppearance: createNativeStackScreen({
    screen: Deferred.SettingsAppearanceRouteScreen,
    linking: "settings/appearance",
    options: {
      ...SETTINGS_PAGE_OPTIONS,
      title: "Appearance",
    },
  }),
  SettingsProjectGrouping: createNativeStackScreen({
    screen: Deferred.SettingsProjectGroupingRouteScreen,
    linking: "settings/project-grouping",
    options: {
      ...SETTINGS_PAGE_OPTIONS,
      title: "Project grouping",
    },
  }),
  SettingsOrganization: createNativeStackScreen({
    screen: Deferred.SettingsProjectGroupingRouteScreen,
    linking: "settings/organization",
    options: {
      ...SETTINGS_PAGE_OPTIONS,
      title: "Project grouping",
    },
  }),
  SettingsLanguage: createNativeStackScreen({
    screen: Deferred.SettingsLanguageRouteScreen,
    linking: "settings/language",
    options: { ...SETTINGS_PAGE_OPTIONS, title: "Language" },
  }),
  SettingsProjectOverview: createNativeStackScreen({
    screen: Deferred.SettingsProjectOverviewRouteScreen,
    linking: "settings/project",
    options: { ...SETTINGS_PAGE_OPTIONS, title: "Project overview" },
  }),
  SettingsKeyboard: createNativeStackScreen({
    screen: Deferred.SettingsKeyboardRouteScreen,
    linking: "settings/keyboard",
    options: {
      ...SETTINGS_PAGE_OPTIONS,
      title: "Keyboard",
    },
  }),
  SettingsMicrophone: createNativeStackScreen({
    screen: Deferred.SettingsMicrophoneRouteScreen,
    linking: "settings/microphone",
    options: {
      ...SETTINGS_PAGE_OPTIONS,
      title: "Microphone",
    },
  }),
  SettingsFollowUp: createNativeStackScreen({
    screen: Deferred.SettingsFollowUpRouteScreen,
    linking: "settings/follow-ups",
    options: {
      ...SETTINGS_PAGE_OPTIONS,
      title: "Follow-ups",
    },
  }),
  SettingsScheduledTasks: createNativeStackScreen({
    screen: Deferred.SettingsScheduledTasksRouteScreen,
    linking: "settings/scheduled-tasks",
    options: {
      ...SETTINGS_PAGE_OPTIONS,
      title: "Scheduled Tasks",
      headerTitleStyle: { fontSize: 16, fontWeight: "600" },
    },
  }),
  SettingsScheduledTaskNew: createNativeStackScreen({
    screen: Deferred.SettingsScheduledTaskNewRouteScreen,
    linking: "settings/scheduled-tasks/new",
    options: { ...SETTINGS_PAGE_OPTIONS, title: "New scheduled task" },
  }),
  SettingsScheduledTaskEdit: createNativeStackScreen({
    screen: Deferred.SettingsScheduledTaskEditRouteScreen,
    options: { ...SETTINGS_PAGE_OPTIONS, title: "Edit scheduled task" },
  }),
  SettingsScheduledTaskBranch: createNativeStackScreen({
    screen: Deferred.ScheduledTaskBranchPickerRouteScreen,
    options: { ...SETTINGS_PAGE_OPTIONS, title: "Base branch" },
  }),
  SettingsScheduledTaskModel: createNativeStackScreen({
    screen: Deferred.ScheduledTaskModelPickerRouteScreen,
    options: {
      ...SETTINGS_PAGE_OPTIONS,
      headerShown: false,
      ...(Platform.OS === "android"
        ? { presentation: "card" as const }
        : {
            ...THREAD_SETTINGS_SHEET_OPTIONS,
          }),
    },
  }),
  SettingsClientStorage: createNativeStackScreen({
    screen: Deferred.SettingsClientStorageRouteScreen,
    linking: "settings/client-storage",
    options: {
      ...SETTINGS_PAGE_OPTIONS,
      title: "Storage on this device",
    },
  }),
  SettingsDiagnostics: createNativeStackScreen({
    screen: Deferred.SettingsDiagnosticsRouteScreen,
    linking: "settings/diagnostics",
    options: {
      ...SETTINGS_PAGE_OPTIONS,
      title: "Diagnostics",
    },
  }),
  // These params snapshot the tap time, local filters, and freshly aggregated pools.
  // A linking path would round-trip them as URL query strings and preserve stale values.
  SettingsUsageAccount: createNativeStackScreen({
    screen: Deferred.UsageLimitAccountScreen,
    options: { ...SETTINGS_PAGE_OPTIONS, title: "Account" },
  }),
  SettingsOpenSourceLicenses: createNativeStackScreen({
    screen: Deferred.SettingsOpenSourceLicensesRouteScreen,
    linking: "settings/open-source-licenses",
    options: {
      ...SETTINGS_PAGE_OPTIONS,
      title: "Open source licenses",
    },
  }),
  SettingsOpenSourceLicense: createNativeStackScreen({
    screen: Deferred.SettingsOpenSourceLicenseRouteScreen,
    linking: "settings/open-source-licenses/:entryKey",
    options: {
      ...SETTINGS_PAGE_OPTIONS,
      title: "License notice",
    },
  }),
  SettingsUsage: createNativeStackScreen({
    screen: Deferred.UsageRouteScreen,
    linking: "settings/usage",
    options: {
      ...SETTINGS_PAGE_OPTIONS,
      title: "Usage",
    },
  }),
  ...goatSettingsScreens(SETTINGS_PAGE_OPTIONS),
};

// iOS 26 header morphing requires one UINavigationBar; nested stacks make the whole screen slide.
const THREAD_LINKING_PREFIX = "threads/:environmentId/:threadId";

function RootStackLayout(props: {
  readonly children: React.ReactNode;
  readonly state: NavigationState;
}) {
  const navigation = useNavigation();
  const { pendingShare } = useIncomingShare();
  const sharePresentationRef = useRef(EMPTY_INCOMING_SHARE_PRESENTATION_STATE);
  const pathConfig = getNavigationPathConfig();
  const locations = resolveRootStackLocations(
    props.state,
    (target) => getPathFromState(target, pathConfig),
    isWorkspaceOverlayRoute,
  );
  const settingsOpen = settingsOpenIn(
    props.state.routes
      .slice(0, props.state.index + 1)
      .filter((route) => !isWorkspaceOverlayRoute(route.name)),
  );
  const draftFlowProps = draftRouteFlowProps(props.state);
  const activeRouteName = props.state.routes[props.state.index]?.name;
  // oxlint-disable-next-line goat/react-effect-budget -- schedules one-shot idle warmup of lightweight detail routes once Thread or GoatBot opens
  useEffect(() => {
    if (activeRouteName === "Thread") {
      Deferred.scheduleDetailRouteGroupPreload("thread");
    } else if (activeRouteName === "GoatBot") {
      Deferred.scheduleDetailRouteGroupPreload("goat-bot");
    }
  }, [activeRouteName]);
  useEffect(() => {
    const transition = transitionIncomingSharePresentation(sharePresentationRef.current, {
      isShareSheetPresented: isDraftThreadRoute(props.state.routes[props.state.index]),
      pendingShareId: pendingShare?.id ?? null,
    });
    sharePresentationRef.current = transition.state;
    if (!transition.shareIdToPresent) {
      return;
    }
    navigation.dispatch(
      selectWorkspaceDetail({
        name: "Thread",
        params: { draft: { incomingShareId: transition.shareIdToPresent } },
      }),
    );
  }, [navigation, pendingShare, props.state]);

  return (
    <NewTaskFlowProvider {...draftFlowProps}>
      <HardwareKeyboardCommandProvider pathname={locations.pathname}>
        <DeferredAgentNotificationCoordinator
          pathname={locations.workspacePathname}
          state={props.state}
        />
        <DeferredAppShortcutsCoordinator state={props.state} />
        <DeferredNotesOutboxWorker />
        <DeferredMobileGoatBotHomeWorker />
        <DeferredShowcaseCaptureCoordinator pathname={locations.pathname} />
        <SettingsEnvironmentFilterProvider open={settingsOpen}>
          <ExistingThreadSettingsRouteProvider>
            <WorkspaceConnectionStatusProvider>
              <AndroidWorkspaceTabsProvider state={props.state}>
                <AdaptiveWorkspaceLayout
                  pathname={locations.workspacePathname}
                  workspaceRouteKey={locations.workspaceRouteKey}
                  selectedPullRequestKey={selectedPullRequestKey(props.state)}
                >
                  {props.children}
                  <HardwareKeyboardCommandOverlay />
                  <DeferredArtifactNotice />
                </AdaptiveWorkspaceLayout>
              </AndroidWorkspaceTabsProvider>
            </WorkspaceConnectionStatusProvider>
          </ExistingThreadSettingsRouteProvider>
        </SettingsEnvironmentFilterProvider>
      </HardwareKeyboardCommandProvider>
    </NewTaskFlowProvider>
  );
}

function NotFoundScreen() {
  const navigation = useNavigation();
  const screenBgStyle = StyleSheet.flatten(useResolveClassNames("bg-screen"));
  const primaryBgStyle = StyleSheet.flatten(useResolveClassNames("bg-primary"));
  const returnHomeButtonStyle = StyleSheet.flatten([
    {
      borderRadius: 999,
      paddingHorizontal: 20,
      paddingVertical: 14,
    },
    primaryBgStyle,
  ]);

  return (
    <ScrollView
      contentInsetAdjustmentBehavior="automatic"
      contentContainerStyle={{
        flexGrow: 1,
        alignItems: "center",
        justifyContent: "center",
        gap: 16,
        paddingHorizontal: 24,
        paddingVertical: 32,
      }}
      style={[{ flex: 1 }, screenBgStyle]}
    >
      <Text className="text-3xl font-goat-bold text-foreground" selectable>
        Route not found
      </Text>
      <Pressable
        style={returnHomeButtonStyle}
        onPress={() => navigation.dispatch(StackActions.replace("Home"))}
      >
        <Text className="text-base font-goat-bold text-primary-foreground">Return home</Text>
      </Pressable>
    </ScrollView>
  );
}

const RootStackConfig = createWorkspaceStackNavigator({
  initialRouteName: "Home",
  UNSTABLE_router: workspaceDetailRouter,
  // React Navigation calls layouts inline; compiled components would share the navigator's memo cache.
  layout: (props) => <RootStackLayout {...props} />,
  screenOptions: {
    headerShown: false,
  },
  screens: {
    ...(__DEV__
      ? {
          ComponentCatalog: createNativeStackScreen({
            screen: Deferred.ComponentCatalogScreen,
            linking: "dev/components",
            options: { title: "UI components" },
          }),
        }
      : {}),
    Home: createNativeStackScreen({
      screen: WorkspaceRootScreen,
      linking: { path: "", alias: ["bots", "threads", "inbox", "library"] },
      options: {
        ...GLASS_HEADER_OPTIONS,
        ...FIXED_DUO_HEADER,
        headerShown: Platform.OS !== "android",
        contentStyle: { backgroundColor: "transparent" },
        headerBackVisible: false,
        ...getCompactBrandHeaderOptions(),
      },
    }),
    ArtifactViewer: createNativeStackScreen({
      screen: Deferred.ArtifactViewerScreen,
      options: {
        ...SOLID_HEADER_OPTIONS,
        headerShown: Platform.OS !== "android",
        title: "Artifact",
      },
    }),
    MediaStudio: createNativeStackScreen({
      screen: Deferred.MobileMediaStudioScreen,
      linking: "media/:environmentId",
      options: {
        ...SOLID_HEADER_OPTIONS,
        headerShown: Platform.OS !== "android",
        title: "Media",
      },
    }),
    Notes: createNativeStackScreen({
      screen: Deferred.NotesRouteScreen,
      linking: "notes",
      options: { ...SOLID_HEADER_OPTIONS, title: "Notes" },
    }),
    Note: createNativeStackScreen({
      screen: Deferred.NoteRouteScreen,
      linking: "notes/:environmentId/:path",
      options: { ...SOLID_HEADER_OPTIONS, title: "Note" },
    }),
    NoteConflict: createNativeStackScreen({
      screen: Deferred.NoteConflictRouteScreen,
      options: { ...SOLID_HEADER_OPTIONS, title: "Compare versions" },
    }),
    NoteStartWork: createNativeStackScreen({
      screen: Deferred.NoteStartWorkRouteScreen,
      options: {
        ...SHEET_SOLID_HEADER_OPTIONS,
        title: "Start work",
        ...ANDROID_FORM_SHEET_OPTIONS,
        sheetAllowedDetents: formSheetDetents(0.92),
        sheetGrabberVisible: true,
      },
    }),
    Decisions: createNativeStackScreen({
      screen: Deferred.DecisionsRouteScreen,
      linking: "decisions",
      options: { ...SOLID_HEADER_OPTIONS, title: "Decisions" },
    }),
    PullRequests: createNativeStackScreen({
      screen: Deferred.PullRequestsRouteScreen,
      linking: "pull-requests",
      options: { ...GLASS_HEADER_OPTIONS, title: "Pull requests" },
    }),
    PullRequest: createNativeStackScreen({
      screen: Deferred.PullRequestRouteScreen,
      linking: {
        path: "pull-requests/:environmentId/:projectId/:repository/:number",
        parse: { number: Number },
      },
      options: { ...DETAIL_HEADER_OPTIONS, ...FIXED_DUO_HEADER },
    }),
    PullRequestGuideStop: createNativeStackScreen({
      screen: Deferred.PullRequestGuideStopScreen,
      options: DETAIL_HEADER_OPTIONS,
    }),
    PullRequestFile: createNativeStackScreen({
      screen: Deferred.PullRequestFileRouteScreen,
      options: DETAIL_HEADER_OPTIONS,
    }),
    PullRequestFiles: createNativeStackScreen({
      screen: Deferred.PullRequestFilesSheet,
      options: {
        ...(Platform.OS === "ios" ? SHEET_GLASS_HEADER_OPTIONS : undefined),
        ...ANDROID_FORM_SHEET_OPTIONS,
        sheetAllowedDetents: formSheetDetents(0.6),
        sheetGrabberVisible: true,
      },
    }),
    PullRequestReviewers: createNativeStackScreen({
      screen: Deferred.PullRequestReviewersScreen,
      options: {
        ...DETAIL_HEADER_OPTIONS,
        ...FIXED_DUO_HEADER,
        ...ANDROID_FORM_SHEET_OPTIONS,
        sheetAllowedDetents: formSheetDetents(0.75),
        sheetGrabberVisible: true,
        headerBackVisible: false,
      },
    }),
    PullRequestLabels: createNativeStackScreen({
      screen: Deferred.PullRequestLabelsScreen,
      // Presented like PullRequestFilterSearch, whose search sheet it shares.
      options:
        Platform.OS === "android"
          ? { presentation: "card", headerShown: false }
          : {
              ...DETAIL_HEADER_OPTIONS,
              ...ANDROID_FORM_SHEET_OPTIONS,
              sheetAllowedDetents: formSheetDetents(0.75),
              sheetGrabberVisible: true,
              headerBackVisible: false,
            },
    }),
    PullRequestFilterSearch: createNativeStackScreen({
      screen: Deferred.PullRequestFilterSearchScreen,
      // Android pushes it like the branch picker; a formSheet there leaves the list's header
      // peeking above it once the keyboard opens.
      options:
        Platform.OS === "android"
          ? { presentation: "card", headerShown: false }
          : {
              ...DETAIL_HEADER_OPTIONS,
              ...ANDROID_FORM_SHEET_OPTIONS,
              sheetAllowedDetents: formSheetDetents(0.75),
              sheetGrabberVisible: true,
              headerBackVisible: false,
            },
    }),
    PullRequestDiscussion: createNativeStackScreen({
      screen: Deferred.PullRequestDiscussionScreen,
      options: DETAIL_HEADER_OPTIONS,
    }),
    PullRequestInlineComment: createNativeStackScreen({
      screen: Deferred.PullRequestInlineCommentScreen,
      options: {
        ...(Platform.OS === "android"
          ? { presentation: "fullScreenModal" as const }
          : { ...SHEET_GLASS_HEADER_OPTIONS, ...ANDROID_FORM_SHEET_OPTIONS }),
        sheetAllowedDetents: Platform.OS === "android" ? undefined : formSheetDetents(0.75),
        sheetGrabberVisible: Platform.OS !== "android",
      },
    }),
    PullRequestReview: createNativeStackScreen({
      screen: Deferred.PullRequestReviewSheet,
      options: {
        ...(Platform.OS === "ios" ? SHEET_GLASS_HEADER_OPTIONS : undefined),
        ...ANDROID_FORM_SHEET_OPTIONS,
        sheetAllowedDetents: formSheetDetents(0.75),
        sheetGrabberVisible: true,
      },
    }),
    PullRequestEdit: createNativeStackScreen({
      screen: Deferred.PullRequestEditScreen,
      options: {
        ...(Platform.OS === "ios" ? SHEET_GLASS_HEADER_OPTIONS : undefined),
        ...ANDROID_FORM_SHEET_OPTIONS,
        sheetAllowedDetents: formSheetDetents(0.75),
        sheetGrabberVisible: true,
      },
    }),
    GoatBot: createNativeStackScreen({
      linking: "bot",
      screen: Deferred.GoatBotRouteScreen,
      options: { ...DETAIL_HEADER_OPTIONS, title: "GOAT Bot" },
    }),
    Thread: createNativeStackScreen({
      screen: Deferred.ThreadRouteScreen,
      linking: { path: "threads/:environmentId?/:threadId?", alias: ["new/draft"] },
      options: THREAD_HEADER_OPTIONS,
    }),
    NewTaskProject: createNativeStackScreen({
      screen: Deferred.NewTaskRouteScreen,
      linking: { path: "new", alias: ["new/project"] },
      options: { ...GLASS_HEADER_OPTIONS, title: "Choose project" },
    }),
    NewTaskEnvironment: createNativeStackScreen({
      linking: "new/draft/environment",
      screen: Deferred.NewTaskEnvironmentPickerRouteScreen,
      options: { ...GLASS_HEADER_OPTIONS, title: "Environment" },
    }),
    NewTaskBranch: createNativeStackScreen({
      linking: "new/draft/branch",
      screen: Deferred.NewTaskBranchPickerRouteScreen,
      options: { ...GLASS_HEADER_OPTIONS, title: "Branch" },
    }),
    AddProject: createNativeStackScreen({
      linking: "new/add-project",
      screen: Deferred.AddProjectSourceRoute,

      options: {
        ...GLASS_HEADER_OPTIONS,
        title: "Add project",
      },
    }),
    AddProjectRepository: createNativeStackScreen({
      linking: "new/add-project/repository",
      screen: Deferred.AddProjectRepositoryRoute,
      options: GLASS_HEADER_OPTIONS,
    }),
    AddProjectDestination: createNativeStackScreen({
      linking: "new/add-project/destination",
      screen: Deferred.AddProjectDestinationRoute,
      options: GLASS_HEADER_OPTIONS,
    }),
    AddProjectLocal: createNativeStackScreen({
      linking: "new/add-project/local",
      screen: Deferred.AddProjectLocalRoute,
      options: GLASS_HEADER_OPTIONS,
    }),
    AddProjectNew: createNativeStackScreen({
      linking: "new/add-project/new",
      screen: Deferred.AddProjectNewRoute,
      options: GLASS_HEADER_OPTIONS,
    }),
    NewTaskFiles: createNativeStackScreen({
      linking: "new/draft/files",
      screen: Deferred.ThreadFilesTreeScreen,
      options: SOLID_HEADER_OPTIONS,
    }),
    NewTaskFile: createNativeStackScreen({
      linking: "new/draft/files/:path*",
      screen: Deferred.ThreadFileScreen,
      options: SOLID_HEADER_OPTIONS,
    }),
    NewTaskAttachment: createNativeStackScreen({
      screen: Deferred.AttachmentFileScreen,
      linking: "new/draft/attachments/:attachmentId",
      options: SOLID_HEADER_OPTIONS,
    }),
    NewTaskThreadSettings: createNativeStackScreen({
      screen: Deferred.NewTaskThreadSettingsRouteScreen,
      linking: "new/draft/settings",
      options: THREAD_TRAITS_SHEET_OPTIONS,
    }),
    NewTaskModelPicker: createNativeStackScreen({
      screen: Deferred.NewTaskModelPickerRouteScreen,
      options: THREAD_MODEL_PICKER_OPTIONS,
    }),
    ThreadTerminal: createNativeStackScreen({
      screen: Deferred.ThreadTerminalRouteScreen,
      linking: `${THREAD_LINKING_PREFIX}/terminal`,
      options: SOLID_HEADER_OPTIONS,
    }),
    ThreadInspectorFullscreen: createNativeStackScreen({
      screen: Deferred.FullscreenThreadRouteScreen,
      options: {
        ...THREAD_HEADER_OPTIONS,
        presentation: "fullScreenModal",
      },
    }),
    ThreadDevicePreview: createNativeStackScreen({
      screen: Deferred.DevicePreviewRouteScreen,
      linking: `${THREAD_LINKING_PREFIX}/devices`,
      options: {
        presentation: "fullScreenModal",
        headerShown: false,
        gestureEnabled: false,
        autoHideHomeIndicator: true,
        navigationBarHidden: true,
      },
    }),
    ThreadBrowserPreview: createNativeStackScreen({
      screen: Deferred.BrowserPreviewRouteScreen,
      linking: `${THREAD_LINKING_PREFIX}/browser`,
      options: {
        presentation: "fullScreenModal",
        headerShown: false,
        gestureEnabled: false,
      },
    }),
    ThreadReview: createNativeStackScreen({
      screen: Deferred.ReviewSheet,
      linking: `${THREAD_LINKING_PREFIX}/review`,
      options: GLASS_HEADER_OPTIONS,
    }),
    ThreadReviewComment: createNativeStackScreen({
      screen: Deferred.ReviewCommentComposerSheet,
      linking: `${THREAD_LINKING_PREFIX}/review-comment`,
      options: {
        // Android formSheets cannot host the keyboard-driven comment composer.
        ...(Platform.OS === "android"
          ? { presentation: "fullScreenModal" as const }
          : ANDROID_FORM_SHEET_OPTIONS),
        sheetAllowedDetents: Platform.OS === "android" ? undefined : formSheetDetents(0.55),
        sheetGrabberVisible: Platform.OS !== "android",
      },
    }),
    ProjectFiles: createNativeStackScreen({
      screen: Deferred.ThreadFilesTreeScreen,
      linking: "projects/:environmentId/:projectId/files",
      options: {
        ...GLASS_HEADER_OPTIONS,
        title: "Files",
      },
    }),
    ThreadFiles: createNativeStackScreen({
      screen: Deferred.ThreadFilesTreeScreen,
      linking: `${THREAD_LINKING_PREFIX}/files`,
      options: {
        ...GLASS_HEADER_OPTIONS,
        title: "Files",
      },
    }),
    ThreadFile: createNativeStackScreen({
      screen: Deferred.ThreadFileScreen,
      linking: `${THREAD_LINKING_PREFIX}/files/:path*`,
      options: GLASS_HEADER_OPTIONS,
    }),
    ThreadMcpApp: createNativeStackScreen({
      screen: Deferred.McpAppFullscreenScreen,
      linking: `${THREAD_LINKING_PREFIX}/apps/:itemId`,
      options: {
        presentation: "fullScreenModal",
        headerShown: false,
        gestureEnabled: false,
      },
    }),
    ThreadAttachment: createNativeStackScreen({
      screen: Deferred.AttachmentFileScreen,
      linking: `${THREAD_LINKING_PREFIX}/attachments/:attachmentId`,
      options: SOLID_HEADER_OPTIONS,
    }),
    ThreadSettingsSheet: createNativeStackScreen({
      screen: Deferred.ExistingThreadSettingsRouteScreen,
      options: THREAD_TRAITS_SHEET_OPTIONS,
    }),
    ThreadModelPicker: createNativeStackScreen({
      screen: Deferred.ExistingThreadModelPickerRouteScreen,
      options: THREAD_MODEL_PICKER_OPTIONS,
    }),
    ThreadQueue: createNativeStackScreen({
      screen: Deferred.ThreadQueueSheet,
      options: {
        ...ANDROID_FORM_SHEET_OPTIONS,
        headerShown: false,
        sheetAllowedDetents: formSheetDetents(0.65, 0.95),
        sheetGrabberVisible: true,
      },
    }),
    ThreadBackgroundWork: createNativeStackScreen({
      screen: Deferred.ThreadBackgroundWorkSheet,
      options: {
        ...ANDROID_FORM_SHEET_OPTIONS,
        headerShown: false,
        sheetAllowedDetents: formSheetDetents(0.5, 0.9),
        sheetGrabberVisible: true,
      },
    }),
    ThreadAgents: createNativeStackScreen({
      screen: Deferred.ThreadAgentsSheet,
      options: {
        ...ANDROID_FORM_SHEET_OPTIONS,
        headerShown: false,
        sheetAllowedDetents: formSheetDetents(0.5, 0.9),
        sheetGrabberVisible: true,
      },
    }),
    GitOverview: createNativeStackScreen({
      screen: Deferred.GitOverviewSheet,
      linking: `${THREAD_LINKING_PREFIX}/git`,
      options: {
        ...(Platform.OS === "ios" ? SHEET_GLASS_HEADER_OPTIONS : undefined),
        ...ANDROID_FORM_SHEET_OPTIONS,
        sheetAllowedDetents: formSheetDetents(0.55),
        sheetGrabberVisible: true,
      },
    }),
    ThreadPullRequests: createNativeStackScreen({
      screen: Deferred.ThreadPullRequestsSheet,
      linking: `${THREAD_LINKING_PREFIX}/pull-requests`,
      options: {
        ...(Platform.OS === "ios" ? SHEET_GLASS_HEADER_OPTIONS : undefined),
        ...ANDROID_FORM_SHEET_OPTIONS,
        sheetAllowedDetents: formSheetDetents(0.55),
        sheetGrabberVisible: true,
      },
    }),
    GitCommit: createNativeStackScreen({
      screen: Deferred.GitCommitSheet,
      linking: `${THREAD_LINKING_PREFIX}/git/commit`,
      options: {
        ...(Platform.OS === "ios" ? SHEET_GLASS_HEADER_OPTIONS : undefined),
        ...ANDROID_FORM_SHEET_OPTIONS,
        sheetAllowedDetents: formSheetDetents(0.8),
        sheetGrabberVisible: true,
      },
    }),
    GitBranches: createNativeStackScreen({
      screen: Deferred.GitBranchesSheet,
      linking: `${THREAD_LINKING_PREFIX}/git/branches`,
      options: {
        ...(Platform.OS === "ios" ? SHEET_GLASS_HEADER_OPTIONS : undefined),
        ...ANDROID_FORM_SHEET_OPTIONS,
        sheetAllowedDetents: formSheetDetents(0.55),
        sheetGrabberVisible: true,
      },
    }),
    GitConfirm: createNativeStackScreen({
      screen: Deferred.GitConfirmSheet,
      linking: `${THREAD_LINKING_PREFIX}/git-confirm`,
      options: {
        ...ANDROID_FORM_SHEET_OPTIONS,
        sheetAllowedDetents: [0.55, 0.7],
        sheetGrabberVisible: true,
      },
    }),
    ...SETTINGS_SCREENS,
    SettingsLegal: createNativeStackScreen({
      screen: Deferred.SettingsLegalRouteScreen,
      linking: "settings/legal",
      options: {
        ...LEGAL_DOCUMENT_HEADER_OPTIONS,
        title: "Legal",
      },
    }),
    Connections: createNativeStackScreen({
      screen: Deferred.ConnectionsRouteScreen,
      linking: "connections",
      options: {
        title: "Environments",
        ...(Platform.OS === "android"
          ? { presentation: "card" as const, headerShown: false }
          : {
              ...ANDROID_FORM_SHEET_OPTIONS,
              sheetAllowedDetents: [0.55, 0.7],
              sheetGrabberVisible: true,
            }),
      },
    }),
    ConnectionsNew: createNativeStackScreen({
      screen: Deferred.ConnectionsNewRouteScreen,
      linking: "connections/new",
      options: {
        // Mount the iOS header immediately to avoid remounting the pairing form.
        ...(Platform.OS === "ios" ? SHEET_GLASS_HEADER_OPTIONS : undefined),
        title: "Pair a machine",
        ...ANDROID_FORM_SHEET_OPTIONS,
        sheetAllowedDetents: formSheetDetents(Platform.OS === "ios" ? 0.72 : 0.55),
        sheetGrabberVisible: true,
      },
    }),
    Pair: createNativeStackScreen({
      screen: Deferred.ConnectionsNewRouteScreen,
      linking: "pair",
      options: {
        // Keep the iOS header visible from the first render so the sheet's
        // native header stack mounts without remounting the pairing form.
        ...(Platform.OS === "ios" ? SHEET_GLASS_HEADER_OPTIONS : undefined),
        title: "Pair a machine",
        ...ANDROID_FORM_SHEET_OPTIONS,
        sheetAllowedDetents: Platform.OS === "ios" ? formSheetDetents(0.72) : [0.55, 0.7],
        sheetGrabberVisible: true,
      },
    }),
    NotFound: createNativeStackScreen({
      screen: NotFoundScreen,
      linking: "*",
    }),
  },
});

function GuardedScreenLayout(props: {
  readonly children: ReactNode;
  readonly route: { readonly name: string; readonly params?: object | undefined };
}) {
  return (
    <RenderErrorBoundary
      resetKeys={[props.route.params]}
      renderFallback={(fallback) => (
        <ScreenRenderFallback {...fallback} routeName={props.route.name} />
      )}
    >
      {props.children}
    </RenderErrorBoundary>
  );
}

function ScreenRenderFallback(props: RenderFailureProps & { readonly routeName: string }) {
  const navigation = useNavigation();
  const gt = useSafeGT();
  const exit = navigation.canGoBack()
    ? { label: gt("Go back"), onPress: () => navigation.goBack() }
    : props.routeName === "Home"
      ? // Home itself failed, and the Settings list renders inside it; open a Settings page.
        {
          label: gt("Open settings"),
          onPress: () => openSettings(navigation, DEFAULT_SETTINGS_PAGE),
        }
      : { label: gt("Return home"), onPress: () => navigation.dispatch(StackActions.replace("Home")) };

  return <RenderFailureView {...props} exit={exit} />;
}

const ROOT_ROUTE_PRESENTATIONS = extractRoutePresentations(
  RootStackConfig.config.screens as Readonly<Record<string, unknown>> | undefined,
);

registerPresentedRoutes(
  Object.entries(ROOT_ROUTE_PRESENTATIONS).flatMap(([name, presentation]) =>
    presentation !== "card" ? [name] : [],
  ),
);

export const RootStack = RootStackConfig.with(function AdaptiveRootStack({ Navigator }) {
  // The same window measurement the workspace uses (platform rail, iPad native columns, folds).
  const usesSplitView = useRequiredAdaptiveViewport().layout.usesSplitView;
  const reducedMotion = useMotionReduced();
  const themeVariables = useUniwindTheme();
  const screenToken = themeVariables["--color-screen"];
  const sheetToken = themeVariables["--color-sheet"];
  const screenBackgroundColor = typeof screenToken === "string" ? screenToken : undefined;
  const sheetBackgroundColor = typeof sheetToken === "string" ? sheetToken : undefined;

  /* oxlint-disable react/no-unstable-nested-components -- React Navigation invokes screenLayout as a render callback. */
  return (
    <Navigator
      screenLayout={(props) => <GuardedScreenLayout {...props} />}
      screenOptions={({ route }) =>
        buildRootStackScreenOptions({
          routeName: route.name,
          platform: Platform.OS,
          presentation: ROOT_ROUTE_PRESENTATIONS[route.name] ?? "card",
          usesSplitView,
          reducedMotion,
          screenBackgroundColor,
          sheetBackgroundColor,
        })
      }
    />
  );

  /* oxlint-enable react/no-unstable-nested-components */
});

type RootStackType = typeof RootStack;

let cachedNavigationPathConfig:
  | { readonly screens: NonNullable<ReturnType<typeof createPathConfigForStaticNavigation>> }
  | undefined;
function getNavigationPathConfig() {
  cachedNavigationPathConfig ??= {
    screens: createPathConfigForStaticNavigation(RootStack) ?? {},
  };
  return cachedNavigationPathConfig;
}

declare module "@react-navigation/native" {
  interface RootNavigator extends RootStackType {}
}

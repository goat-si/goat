import { installThreadOutboxDelivery } from "./state/threadOutboxDelivery";
import { installComposerAttachmentUploads } from "./state/composer-attachment-uploads";
import { installPermissionUpdateNotice } from "./features/connection/permissionUpdateNotice";
import * as Linking from "expo-linking";
import * as SplashScreen from "expo-splash-screen";
import { requireNativeModule } from "expo";
import { useCallback, useEffect, useRef, useState } from "react";
import { Platform, StatusBar } from "react-native";
import { GestureHandlerRootView } from "react-native-gesture-handler";
import { KeyboardProvider } from "react-native-keyboard-controller";
import { SafeAreaProvider } from "react-native-safe-area-context";
import {
  createStaticNavigation,
  getActionFromState,
  getStateFromPath,
} from "@react-navigation/native";

import { useAtomValue } from "@effect/atom-react";
import { ProjectChipIconRasterizer } from "./native/ProjectChipIconImages";
import { ThreadArrangementHost } from "./features/threads/ThreadArrangementSheet";
import * as Dialog from "./components/ui/Dialog";
import { installCloudAccountService } from "./features/cloud/CloudAuthProvider";
import { prepareNativeShowcaseCapture } from "./features/showcase/nativeShowcaseScene";
import { IncomingShareProvider } from "./features/sharing/IncomingShareProvider";
import { useAppearancePreferences } from "./features/settings/appearance/AppearancePreferencesProvider";
import { AppProviders } from "./AppProviders";
import { RootStack } from "./Stack";
import { appAtomRegistry } from "./state/atom-registry";
import { installKeptSummaryPersistence } from "./features/goat-bot/keptPerComputerStore";
import { mobileKeptSummaryPersistence } from "./features/goat-bot/keptSummaryPersistence";
import { followKeptPerComputerCatalog } from "./features/goat-bot/useKeptPerComputer";
import { subscribeComposerDraftModelReconciliation } from "./state/use-composer-drafts";
import { environmentThreadShells, threadEnvironment } from "./state/threads";
import { environmentShell, shellCachesReadAtom } from "./state/shell";
import { OverlayPortalHost } from "./components/ui/OverlayPortal";
import {
  shouldHandleAppLink,
  restoreDraftLinkState,
  withoutPairingTarget,
  pairingFormLinkAction,
} from "./lib/appLinking";
import { APP_SCHEMES } from "@goat/shared/mobileAppIdentity";
import { hasCloudPublicConfig } from "./features/cloud/publicConfig";
import { takeScheduledTaskNewLink } from "./features/settings/scheduled-task-editor-state";
import {
  disposeOnFoundationReplace,
  type FoundationHotModule,
} from "./lib/foundation-fast-refresh";
import { useMobileNavigationTheme } from "./lib/useMobileNavigationTheme";
import { useUiRuntimeMemoryWarningGc } from "./lib/useUiRuntimeMemoryWarningGc";
import { SubscriptionUsageCoordinator } from "./widgets/SubscriptionUsageCoordinator";
import { VoiceInputProvider } from "./features/voice-input/VoiceInputProvider";
import { GlobalVoiceInputControl } from "./features/voice-input/GlobalVoiceInputControl";
import {
  launchSplashHomeRowsPending,
  settleLaunchSplashHomeRows,
  splashCanHide,
  useLaunchSplashHomeRowsPending,
} from "./features/home/home-launch-splash";
import {
  restoreSettingsLinkState,
  settingsLinkAction,
} from "./features/settings/settings-navigation";
import {
  hydrateWorkspaceSelections,
  launchWorkspaceURL,
  recordWorkspaceSelections,
  settingsLinkPage,
} from "./features/workspace/workspace-selection-store";
import { workspaceDetailLinkAction } from "./features/workspace/workspace-detail-selection";
import { NativeLayoutMetricsProvider } from "./native/native-layout-metrics";

import { attachRootNavigation, rootNavigationRef as navigationRef } from "./lib/rootNavigation";
import { pruneNewTaskFlowStates } from "./features/threads/new-task-flow-state";
import { pruneNewTaskBranchCheckouts } from "./features/threads/NewTaskDraftRouteScreen";
import "../global.css";

if (process.env.EXPO_PUBLIC_SHOWCASE === "1") {
  prepareNativeShowcaseCapture();
}

void SplashScreen.preventAutoHideAsync().catch(() => {});
void hydrateWorkspaceSelections();

const appLinking = {
  prefixes: [Linking.createURL("/"), ...APP_SCHEMES.map((scheme) => `${scheme}://`)],
  // Keep the compact thread list available beneath a directly opened thread.
  config: { initialRouteName: "Home" },
  filter: (url: string) => shouldHandleAppLink(url, hasCloudPublicConfig()),
  getInitialURL: async () => (await Linking.getInitialURL()) ?? (await launchWorkspaceURL()),
  getActionFromState: (
    state: Parameters<typeof getActionFromState>[0],
    options: Parameters<typeof getActionFromState>[1],
  ): ReturnType<typeof getActionFromState> => {
    const current = navigationRef.isReady() ? navigationRef.getRootState() : undefined;
    return (
      // Our router handles the selection; React Navigation's type only lists its own actions.
      (workspaceDetailLinkAction(state) as ReturnType<typeof getActionFromState>) ??
      pairingFormLinkAction(state, current) ??
      settingsLinkAction(state, current) ??
      getActionFromState(state, options)
    );
  },
  getStateFromPath: (path: string, options: Parameters<typeof getStateFromPath>[1]) =>
    takeScheduledTaskNewLink(
      restoreSettingsLinkState(
        restoreDraftLinkState(withoutPairingTarget(getStateFromPath(path, options)), path),
        settingsLinkPage(),
      ),
    ),
};

const Navigation = createStaticNavigation(RootStack);

declare const module: { readonly hot?: FoundationHotModule } | undefined;

const appServiceDisposers = [
  installPermissionUpdateNotice(),
  installThreadOutboxDelivery(),
  installComposerAttachmentUploads(),
  installKeptSummaryPersistence(appAtomRegistry, mobileKeptSummaryPersistence),
  installCloudAccountService(),
  followKeptPerComputerCatalog(appAtomRegistry),
];
disposeOnFoundationReplace(typeof module === "undefined" ? undefined : module.hot, () => {
  for (const dispose of appServiceDisposers) dispose();
});

// Cached shells are local reads that end in a fraction of this time; the limit keeps a failed
// read, or a list that does not lay out, from holding the splash screen.
const SPLASH_WAIT_MS = 350;

function SplashScreenCoordinatorActive({ onHidden }: { readonly onHidden: () => void }) {
  const { isReady } = useAppearancePreferences();
  const shellCachesRead = useAtomValue(shellCachesReadAtom);
  const homeRowsPending = useLaunchSplashHomeRowsPending();
  const [waitEnded, setWaitEnded] = useState(false);
  const hidden = useRef(false);

  // oxlint-disable-next-line goat/react-effect-budget -- bounds how long the native splash screen waits for cached shells and their rows
  useEffect(() => {
    const timer = setTimeout(() => setWaitEnded(true), SPLASH_WAIT_MS);
    return () => clearTimeout(timer);
  }, []);

  useEffect(() => {
    const canHide = splashCanHide({
      preferencesReady: isReady,
      shellCachesRead,
      // Home holds the splash in a layout effect of the commit that gives it rows. That can be
      // this commit, after this render read the store.
      homeRowsPending: homeRowsPending || launchSplashHomeRowsPending(),
      waitEnded,
    });
    if (!canHide || hidden.current) return;
    hidden.current = true;
    settleLaunchSplashHomeRows();
    void SplashScreen.hide();
    onHidden();
  }, [isReady, shellCachesRead, homeRowsPending, waitEnded, onHidden]);

  return null;
}

function SplashScreenCoordinator() {
  const [done, setDone] = useState(false);
  const handleHidden = useCallback(() => setDone(true), []);
  // Unmount once the splash hides so shellCachesReadAtom drops its per-environment shell subscriptions.
  return done ? null : <SplashScreenCoordinatorActive onHidden={handleHidden} />;
}

export default function App() {
  useUiRuntimeMemoryWarningGc();
  useEffect(
    () =>
      subscribeComposerDraftModelReconciliation({
        registry: appAtomRegistry,
        threadShellAtom: environmentThreadShells.quietThreadShellAtom,
        threadRefsAtom: environmentThreadShells.threadRefsAtom,
        shellStateAtom: environmentShell.stateAtom,
        pendingThreadIdsAtom: threadEnvironment.pendingThreadIdsAtom,
      }),
    [],
  );

  return (
    <AppProviders>
      <AppContent />
    </AppProviders>
  );
}

function DeferredSubscriptionUsageCoordinator() {
  const [mounted, setMounted] = useState(false);
  // oxlint-disable-next-line goat/react-effect-budget -- defer widget quota sync past first paint so Frame 0 stays unblocked
  useEffect(() => {
    const timer = setTimeout(() => setMounted(true), 250);
    return () => clearTimeout(timer);
  }, []);
  return mounted ? <SubscriptionUsageCoordinator /> : null;
}

function AppContent() {
  const { themeAppearance } = useAppearancePreferences();
  const navigationTheme = useMobileNavigationTheme();

  // oxlint-disable-next-line goat/react-effect-budget -- synchronize the Android navigation bar with the app theme
  useEffect(() => {
    if (Platform.OS !== "android") return;
    void requireNativeModule<{ setNavigationBarStyle(light: boolean): Promise<void> }>(
      "GoatNativeControls",
    ).setNavigationBarStyle(themeAppearance === "light");
  }, [themeAppearance]);

  return (
    <>
      <SplashScreenCoordinator />
      <DeferredSubscriptionUsageCoordinator />
      <GestureHandlerRootView className="flex-1">
        <KeyboardProvider statusBarTranslucent>
          <SafeAreaProvider>
            <VoiceInputProvider>
              <StatusBar barStyle={themeAppearance === "dark" ? "light-content" : "dark-content"} />
              {/* native-stack needs the theme's dark flag to select dark native headers. */}
              <GlobalVoiceInputControl>
                <NativeLayoutMetricsProvider>
                  <IncomingShareProvider>
                    <Navigation
                      ref={attachRootNavigation}
                      linking={appLinking}
                      onReady={() => {
                        const state = navigationRef.getRootState();
                        recordWorkspaceSelections(state);
                        // A launch that opens another route has no Home rows for the splash to wait for.
                        if (state && state.routes[state.index]?.name !== "Home")
                          settleLaunchSplashHomeRows();
                        if (state) {
                          pruneNewTaskFlowStates(state);
                          pruneNewTaskBranchCheckouts(state);
                        }
                      }}
                      theme={navigationTheme}
                      onStateChange={(state) => {
                        recordWorkspaceSelections(state);
                        // A launch that opens another route has no Home rows for the splash to wait for.
                        if (state && state.routes[state.index]?.name !== "Home")
                          settleLaunchSplashHomeRows();
                        if (state) {
                          pruneNewTaskFlowStates(state);
                          pruneNewTaskBranchCheckouts(state);
                        }
                      }}
                    />
                  </IncomingShareProvider>
                  <Dialog.Host />
                  <ThreadArrangementHost />
                  <ProjectChipIconRasterizer />
                </NativeLayoutMetricsProvider>
              </GlobalVoiceInputControl>
              <OverlayPortalHost />
            </VoiceInputProvider>
          </SafeAreaProvider>
        </KeyboardProvider>
      </GestureHandlerRootView>
    </>
  );
}

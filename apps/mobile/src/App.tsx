import * as Linking from "expo-linking";
import * as SplashScreen from "expo-splash-screen";
import { requireNativeModule, requireOptionalNativeModule } from "expo";
import { createElement, useCallback, useEffect, useRef, useState, type ComponentType } from "react";
import { AppState, Platform, StatusBar } from "react-native";
import { GestureHandlerRootView } from "react-native-gesture-handler";
import { KeyboardProvider } from "react-native-keyboard-controller";
import { SafeAreaProvider } from "react-native-safe-area-context";
import {
  createStaticNavigation,
  getActionFromState,
  getStateFromPath,
  type NavigationState,
} from "@react-navigation/native";

import "./lib/screenActivity";

import * as Dialog from "./components/ui/Dialog";
import { accountPenPairing } from "./features/cloud";
import { installCloudAccountService } from "./features/cloud/CloudAuthProvider";
import { IncomingShareProvider } from "./features/sharing/IncomingShareProvider";
import { useAppearancePreferences } from "./features/settings/appearance/AppearancePreferencesProvider";
import { AppProviders } from "./AppProviders";
import { RootStack } from "./Stack";
import {
  POST_PAINT_DEFER_MS,
  cancelNextFrame,
  scheduleNextFrame,
  useAfterFirstFrameReady,
  usePostPaintReady,
} from "./deferred-startup-coordinators";
import { appAtomRegistry } from "./state/atom-registry";
import {
  foregroundResumeCoordinator,
  installForegroundResumeCoordinator,
} from "./state/foreground-resume-coordinator";
import { connectionRefusedAtom, installKeptSummaryPersistence } from "./features/goat-bot/keptPerComputerStore";
import { mobileKeptSummaryPersistence } from "./features/goat-bot/keptSummaryPersistence";
import { followKeptPerComputerCatalog } from "./features/goat-bot/useKeptPerComputer";
import {
  installComposerDraftBackgroundFlush,
  subscribeComposerDraftModelReconciliation,
} from "./state/use-composer-drafts";
import { retireResumeCache } from "./connection/resumeCacheRetirement";
import { clearConversationCache } from "./connection/conversation-cache";
import { installQueryCacheOwner } from "@goat2/client-runtime/state/runtime";
import { queryGeneration, refuseCachedQueries } from "./persistence/pairedDisplayCache";
import { clearMobileResumeData, connectionAtomRuntime } from "./connection/runtime";
import { clearMobileThreadCache, environmentThreadShells, threadEnvironment } from "./state/threads";
import {
  isDurableHotShellStorageAvailable,
  isRustHotShellBackendActive,
  isRustHotShellBootstrapPending,
  registerHotShellBackendInstalledHook,
  waitForRustHotShellReady,
} from "./persistence/hot-shell-store";
import { installDisplayCache } from "./installDisplayCache";
import { environmentShell, forgetHotShellMachine, installHotShellPersistence } from "./state/shell";
import "./connection/cache-persistence-flush";
import { markInteractive } from "./lib/startupMetrics";
import { OverlayPortalHost } from "./components/ui/OverlayPortal";
import {
  findLinkedRoute,
  shouldHandleAppLink,
  restoreDraftLinkState,
  restoreWorkspaceTabLinkState,
  withoutPairingTarget,
  pairingFormLinkAction,
  workspaceTabLinkAction,
} from "./lib/appLinking";
import { APP_SCHEMES } from "@goat2/client/mobile-app-identity";
import { afterFirstFrameAndIdle, createColdLinkDeferral } from "./lib/coldPairingLink";
import { hasCloudPublicConfig } from "./features/cloud/publicConfig";
import {
  disposeOnFoundationReplace,
  type FoundationHotModule,
} from "./lib/foundation-fast-refresh";
import { useMobileNavigationTheme } from "./lib/useMobileNavigationTheme";
import { useUiRuntimeMemoryWarningGc } from "./lib/useUiRuntimeMemoryWarningGc";
import { VoiceInputProvider } from "./features/voice-input/VoiceInputProvider";
import { GlobalVoiceInputControl } from "./features/voice-input/GlobalVoiceInputControl";
import {
  FRAME_ZERO_SPLASH_GUARD_MS,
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
import { AdaptiveLayoutProvider } from "./native/AdaptiveLayoutProvider";

import { attachRootNavigation, rootNavigationRef as navigationRef } from "./lib/rootNavigation";
import { pruneNewTaskFlowStates } from "./features/threads/new-task-flow-state";
import { installMobilePerfHarness } from "./perf/perfHarness";
import { claimPenDirectHintOwner, type PenDirectHintNative } from "./connection/penDirectAddrs";
import { penTransportLaunch } from "./connection/penTransportSwitch";
import { penServicesLaunch, type PenServicesNative } from "./lib/penServicesSwitch";
import "../global.css";

if (process.env.EXPO_PUBLIC_SHOWCASE === "1") {
  const showcase =
    require("./features/showcase/nativeShowcaseScene") as typeof import("./features/showcase/nativeShowcaseScene");
  showcase.prepareNativeShowcaseCapture();
}

void SplashScreen.preventAutoHideAsync().catch(() => {});
void hydrateWorkspaceSelections();
// Attach the session tracer before the navigation container mounts.
installMobilePerfHarness();
// Resolve machine-socket crash recovery & direct-hint claim safely: if Launch #2 closed the
// migrated legacy SQLite DB and Rust KV hydration is still pending/deferred, wait until Rust
// hydrates persisted crash latches (never permitting an unmarked claim on transient deferral!).
let penTransportBootstrapped = false;
const runPenTransportBootstrap = () => {
  if (penTransportBootstrapped) return;
  penTransportBootstrapped = true;
  penTransportLaunch();
  claimPenDirectHintOwner(
    () => requireOptionalNativeModule<PenDirectHintNative>("GoatPenRs"),
    AppState.currentState === "active",
  );
};
if (isDurableHotShellStorageAvailable() || isRustHotShellBackendActive()) {
  runPenTransportBootstrap();
} else {
  registerHotShellBackendInstalledHook(runPenTransportBootstrap);
  void waitForRustHotShellReady().then((ready) => {
    if (ready) {
      runPenTransportBootstrap();
      return;
    }
    // Only fall back to non-durable claim when Rust shell bootstrap is NOT pending/deferred (unlinked build).
    if (!isRustHotShellBootstrapPending()) {
      runPenTransportBootstrap();
    }
  });
}
// Decide each Pen service group's backend (Go or Rust) and resolve its crash recovery once per JS runtime.
penServicesLaunch({
  isForeground: () => AppState.currentState === "active",
  subscribeAppState: (listener) => AppState.addEventListener("change", listener),
  native: () => requireOptionalNativeModule<PenServicesNative>("GoatPenRs"),
});

// Android cold pairing links wait for the navigator before opening the Pair sheet (#5634).
const coldLinks = createColdLinkDeferral({
  platform: Platform.OS,
  isNavigationReady: () => navigationRef.isReady(),
  readInitialURL: () => Linking.getInitialURL(),
  fallbackURL: () => launchWorkspaceURL(),
  addUrlListener: (listener) => {
    const subscription = Linking.addEventListener("url", ({ url }) => listener(url));
    return () => subscription.remove();
  },
  afterFirstFrame: afterFirstFrameAndIdle,
});

let scheduledTaskLinkModule:
  | { readonly takeScheduledTaskNewLink: <T>(state: T) => T }
  | undefined;
function applyScheduledTaskNewLink<T>(state: T): T {
  scheduledTaskLinkModule ??= require("./features/settings/scheduled-task-editor-state") as {
    readonly takeScheduledTaskNewLink: <T>(state: T) => T;
  };
  return scheduledTaskLinkModule.takeScheduledTaskNewLink(state);
}

let branchCheckoutStoreModule:
  | { readonly pruneNewTaskBranchCheckouts: (state: NavigationState) => void }
  | undefined;
function runPruneNewTaskBranchCheckouts(state: NavigationState): void {
  branchCheckoutStoreModule ??= require("./features/threads/new-task-branch-checkout-store") as {
    readonly pruneNewTaskBranchCheckouts: (state: NavigationState) => void;
  };
  branchCheckoutStoreModule.pruneNewTaskBranchCheckouts(state);
}

let projectChipIconComponent: ComponentType | undefined;
function loadProjectChipIconRasterizer(): ComponentType {
  projectChipIconComponent ??= (
    require("./native/ProjectChipIconImages") as {
      readonly ProjectChipIconRasterizer: ComponentType;
    }
  ).ProjectChipIconRasterizer;
  return projectChipIconComponent;
}
function DeferredProjectChipIconRasterizer() {
  const ready = useAfterFirstFrameReady();
  return ready ? createElement(loadProjectChipIconRasterizer()) : null;
}

let threadArrangementHostComponent: ComponentType | undefined;
function loadThreadArrangementHost(): ComponentType {
  threadArrangementHostComponent ??= (
    require("./features/threads/ThreadArrangementHost") as {
      readonly ThreadArrangementHost: ComponentType;
    }
  ).ThreadArrangementHost;
  return threadArrangementHostComponent;
}
function DeferredThreadArrangementHost() {
  const ready = usePostPaintReady();
  return ready ? createElement(loadThreadArrangementHost()) : null;
}

function useDeferredAppServices(): void {
  // oxlint-disable-next-line goat/react-effect-budget -- installs outbox delivery, attachment uploads, Android camera recovery, and permission notices after Frame-0 paint
  useEffect(() => {
    let disposed = false;
    let disposeOutbox: (() => void) | undefined;
    let disposeUploads: (() => void) | undefined;

    const frame = scheduleNextFrame(() => {
      if (disposed) return;
      const { installThreadOutboxDelivery } = require("./state/threadOutboxDelivery") as {
        readonly installThreadOutboxDelivery: () => () => void;
      };
      const { installComposerAttachmentUploads } =
        require("./state/composer-attachment-uploads") as {
          readonly installComposerAttachmentUploads: () => () => void;
        };
      disposeOutbox = installThreadOutboxDelivery();
      disposeUploads = installComposerAttachmentUploads();
      if (Platform.OS === "android") {
        const { recoverPendingComposerCameraPhoto } =
          require("./state/composerCameraRecovery") as {
            readonly recoverPendingComposerCameraPhoto: () => Promise<void>;
          };
        void recoverPendingComposerCameraPhoto();
      }
    });

    let disposePermissionNotice: (() => void) | undefined;
    const noticeTimer = setTimeout(() => {
      if (disposed) return;
      const { installPermissionUpdateNotice } =
        require("./features/connection/permissionUpdateNotice") as {
          readonly installPermissionUpdateNotice: () => () => void;
        };
      disposePermissionNotice = installPermissionUpdateNotice();
    }, POST_PAINT_DEFER_MS);

    return () => {
      disposed = true;
      cancelNextFrame(frame);
      clearTimeout(noticeTimer);
      disposeOutbox?.();
      disposeUploads?.();
      disposePermissionNotice?.();
    };
  }, []);
}

const appLinking = {
  prefixes: [Linking.createURL("/"), ...APP_SCHEMES.map((scheme) => `${scheme}://`)],
  // Keep the compact thread list available beneath a directly opened thread.
  config: { initialRouteName: "Home" },
  filter: (url: string) => shouldHandleAppLink(url, hasCloudPublicConfig()),
  getInitialURL: coldLinks.getInitialURL,
  subscribe: coldLinks.subscribe,
  getActionFromState: (
    state: Parameters<typeof getActionFromState>[0],
    options: Parameters<typeof getActionFromState>[1],
  ): ReturnType<typeof getActionFromState> => {
    const current = navigationRef.isReady() ? navigationRef.getRootState() : undefined;
    return (
      // Our router handles the selection; React Navigation's type only lists its own actions.
      (workspaceDetailLinkAction(state) as ReturnType<typeof getActionFromState>) ??
      (workspaceTabLinkAction(state, current) as ReturnType<typeof getActionFromState>) ??
      pairingFormLinkAction(state, current) ??
      settingsLinkAction(state, current) ??
      getActionFromState(state, options)
    );
  },
  getStateFromPath: (path: string, options: Parameters<typeof getStateFromPath>[1]) => {
    const restored = restoreSettingsLinkState(
      restoreWorkspaceTabLinkState(
        restoreDraftLinkState(withoutPairingTarget(getStateFromPath(path, options)), path),
        path,
      ),
      settingsLinkPage(),
    );
    return findLinkedRoute(restored, ["SettingsScheduledTaskNew"])
      ? applyScheduledTaskNewLink(restored)
      : restored;
  },
};

const Navigation = createStaticNavigation(RootStack);

declare const module: { readonly hot?: FoundationHotModule } | undefined;

const appServiceDisposers = [
  installForegroundResumeCoordinator(AppState, Platform.OS),
  installKeptSummaryPersistence(appAtomRegistry, mobileKeptSummaryPersistence, accountPenPairing),
  installCloudAccountService(),
  followKeptPerComputerCatalog(appAtomRegistry),
  installDisplayCache(appAtomRegistry, mobileKeptSummaryPersistence, connectionRefusedAtom, (id) => {
    void retireResumeCache(id, async () => {
      const [{ runtime }, { MobileDatabase }, Effect] = await Promise.all([
        import("./lib/runtime"), import("./persistence/mobile-database"), import("effect/Effect"),
      ]);
      await Promise.all([
        clearConversationCache({ type: "environment", environmentId: id }),
        runtime.runPromise(Effect.flatMap(MobileDatabase, (database) => database.clearEnvironmentCache(id))),
      ]);
    }).catch(() => console.warn("The retired pairing's cache remains blocked."));
    clearMobileThreadCache(id);
    clearMobileResumeData(id);
    forgetHotShellMachine(id);
  }),
  installQueryCacheOwner(connectionAtomRuntime, { generation: queryGeneration, failed: refuseCachedQueries }),
  installHotShellPersistence(appAtomRegistry),
  installComposerDraftBackgroundFlush(AppState, Platform.OS),
];
disposeOnFoundationReplace(typeof module === "undefined" ? undefined : module.hot, () => {
  for (const dispose of appServiceDisposers) dispose();
});

// Defer non-critical widget publishing past Frame-0 first paint.
const SUBSCRIPTION_USAGE_DEFER_MS = 150;

type SubscriptionUsageCoordinatorModule = typeof import("./widgets/SubscriptionUsageCoordinator");

// The widget coordinator (usage snapshot atoms, widget theme, native publish) loads with its mount.
let subscriptionUsageModule: SubscriptionUsageCoordinatorModule | undefined;
function loadSubscriptionUsageCoordinator() {
  subscriptionUsageModule ??=
    require("./widgets/SubscriptionUsageCoordinator") as SubscriptionUsageCoordinatorModule;
  return subscriptionUsageModule.SubscriptionUsageCoordinator;
}

// The focused machine's appearance (agent theme, layout slots, review banner) loads after first paint, like the
// widget coordinator: its session state stays out of the startup graph.
type HostAppearanceBridgeModule = typeof import("./features/settings/appearance/HostAppearanceBridge");
let hostAppearanceModule: HostAppearanceBridgeModule | undefined;
function loadHostAppearanceBridge() {
  hostAppearanceModule ??=
    require("./features/settings/appearance/HostAppearanceBridge") as HostAppearanceBridgeModule;
  return hostAppearanceModule.HostAppearanceBridge;
}
function DeferredHostAppearanceBridge() {
  const [mounted, setMounted] = useState(false);
  // oxlint-disable-next-line goat/react-effect-budget -- mounts the host appearance bridge after first paint
  useEffect(() => {
    const timer = setTimeout(() => setMounted(true), SUBSCRIPTION_USAGE_DEFER_MS);
    return () => clearTimeout(timer);
  }, []);
  return mounted ? createElement(loadHostAppearanceBridge()) : null;
}

function ActiveSplashScreenCoordinator({ onHidden }: { readonly onHidden: () => void }) {
  const { isReady, isBootAppearanceReady } = useAppearancePreferences();
  const homeRowsPending = useLaunchSplashHomeRowsPending();
  const [waitEnded, setWaitEnded] = useState(false);
  const hidden = useRef(false);

  // oxlint-disable-next-line goat/react-effect-budget -- short Frame-0 guard (<100ms) so an unmounted list cannot hold the native splash
  useEffect(() => {
    const timer = setTimeout(() => setWaitEnded(true), FRAME_ZERO_SPLASH_GUARD_MS);
    return () => clearTimeout(timer);
  }, []);

  useEffect(() => {
    const canHide = splashCanHide({
      preferencesReady: isReady,
      bootAppearanceReady: isBootAppearanceReady,
      // readHotShellSnapshotSync() already completed synchronously at module load
      // (returning either cached state or null on fresh install).
      hotShellReady: true,
      homeRowsPending: homeRowsPending || launchSplashHomeRowsPending(),
      waitEnded,
    });
    if (!canHide || hidden.current) return;
    hidden.current = true;
    settleLaunchSplashHomeRows();
    void SplashScreen.hide();
    onHidden();
  }, [isReady, isBootAppearanceReady, homeRowsPending, waitEnded, onHidden]);

  return null;
}

export function SplashScreenCoordinator() {
  const [hidden, setHidden] = useState(false);
  const handleHidden = useCallback(() => setHidden(true), []);
  return hidden ? null : <ActiveSplashScreenCoordinator onHidden={handleHidden} />;
}

function DeferredSubscriptionUsageCoordinator() {
  const [mounted, setMounted] = useState(false);

  // oxlint-disable-next-line goat/react-effect-budget -- defers subscription usage widget work >= 100ms past Frame-0 interactive paint
  useEffect(() => {
    const timer = setTimeout(() => setMounted(true), SUBSCRIPTION_USAGE_DEFER_MS);
    return () => clearTimeout(timer);
  }, []);

  return mounted ? createElement(loadSubscriptionUsageCoordinator()) : null;
}

export default function App() {
  useUiRuntimeMemoryWarningGc();
  useDeferredAppServices();
  useEffect(
    () =>
      subscribeComposerDraftModelReconciliation({
        registry: appAtomRegistry,
        threadShellAtom: environmentThreadShells.threadShellAtom,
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

function AppContent() {
  const { themeAppearance } = useAppearancePreferences();
  const navigationTheme = useMobileNavigationTheme();
  const hasSeenDraftRef = useRef(false);

  const pruneDraftState = useCallback((state: NavigationState) => {
    pruneNewTaskFlowStates(state);
    if (
      hasSeenDraftRef.current ||
      state.routes.some(
        (route) =>
          route.name === "Thread" &&
          Boolean((route.params as { readonly draft?: unknown } | undefined)?.draft),
      )
    ) {
      hasSeenDraftRef.current = true;
      runPruneNewTaskBranchCheckouts(state);
    }
  }, []);

  // oxlint-disable-next-line goat/react-effect-budget -- synchronize the Android navigation bar with the app theme and retry after foreground resume settles
  useEffect(() => {
    if (Platform.OS !== "android") return;
    const syncNavigationBarStyle = () => {
      void requireNativeModule<{ setNavigationBarStyle(light: boolean): Promise<void> }>(
        "GoatNativeControls",
      )
        .setNavigationBarStyle(themeAppearance === "light")
        .catch(() => {});
    };
    syncNavigationBarStyle();
    return foregroundResumeCoordinator.subscribeResume("deferred", syncNavigationBarStyle);
  }, [themeAppearance]);

  return (
    <>
      <SplashScreenCoordinator />
      <DeferredSubscriptionUsageCoordinator />
      <GestureHandlerRootView className="flex-1">
        <KeyboardProvider statusBarTranslucent navigationBarTranslucent>
          <SafeAreaProvider>
            <VoiceInputProvider>
              <StatusBar barStyle={themeAppearance === "dark" ? "light-content" : "dark-content"} />
              {/* native-stack needs the theme's dark flag to select dark native headers. */}
              <NativeLayoutMetricsProvider>
                <AdaptiveLayoutProvider>
                  <GlobalVoiceInputControl>
                    <IncomingShareProvider>
                      <Navigation
                        ref={attachRootNavigation}
                        linking={appLinking}
                        onReady={() => {
                          const state = navigationRef.getRootState();
                          recordWorkspaceSelections(state);
                          coldLinks.markReady();
                          // A launch that opens another route has no Home rows for the splash to wait for.
                          if (state && state.routes[state.index]?.name !== "Home") {
                            settleLaunchSplashHomeRows();
                            markInteractive({ source: "navigation-ready-non-home" });
                          }
                          if (state) {
                            pruneDraftState(state);
                          }
                        }}
                        theme={navigationTheme}
                        onStateChange={(state) => {
                          recordWorkspaceSelections(state);
                          // A launch that opens another route has no Home rows for the splash to wait for.
                          if (state && state.routes[state.index]?.name !== "Home") {
                            settleLaunchSplashHomeRows();
                          }
                          if (state) {
                            pruneDraftState(state);
                          }
                        }}
                      />
                    </IncomingShareProvider>
                    <Dialog.Host />
                    <DeferredThreadArrangementHost />
                    <DeferredProjectChipIconRasterizer />
                    <DeferredHostAppearanceBridge />
                  </GlobalVoiceInputControl>
                  <OverlayPortalHost />
                </AdaptiveLayoutProvider>
              </NativeLayoutMetricsProvider>
            </VoiceInputProvider>
          </SafeAreaProvider>
        </KeyboardProvider>
      </GestureHandlerRootView>
    </>
  );
}

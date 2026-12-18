// @vitest-environment jsdom
import { act, type ReactNode } from "react";
import { createRoot } from "react-dom/client";
import { RegistryContext } from "@effect/atom-react";
import { Atom, AtomRegistry } from "effect/reactivity";
import { afterEach, beforeEach, describe, expect, it, vi } from "vite-plus/test";

import type { HotShellSnapshot } from "../../persistence/hot-shell-store";
import {
  FRAME_ZERO_SPLASH_GUARD_MS,
  getLaunchSplashHomeRowsListenerCountForTests,
  holdLaunchSplashForHomeRows,
  resetLaunchSplashHomeRowsForTests,
} from "./home-launch-splash";

const mocks = vi.hoisted(() => ({
  splashHide: vi.fn(async () => true),
  preferencesReady: true,
  bootAppearanceReady: false,
  useAppearancePreferences: vi.fn(),
}));

vi.mock("../../../global.css", () => ({}));
vi.mock("expo", () => ({ requireNativeModule: vi.fn() }));
vi.mock("expo-linking", () => ({
  createURL: vi.fn(() => "goat2://"),
  getInitialURL: vi.fn(async () => null),
}));
vi.mock("expo-splash-screen", () => ({
  preventAutoHideAsync: vi.fn(async () => true),
  hide: mocks.splashHide,
}));
vi.mock("react-native", () => ({
  AppState: { addEventListener: () => ({ remove: () => {} }) },
  Platform: { OS: "ios" },
  StatusBar: () => null,
}));
vi.mock("react-native-gesture-handler", () => ({
  GestureHandlerRootView: ({ children }: { children?: ReactNode }) => children,
}));
vi.mock("react-native-keyboard-controller", () => ({
  KeyboardProvider: ({ children }: { children?: ReactNode }) => children,
}));
vi.mock("react-native-safe-area-context", () => ({
  SafeAreaProvider: ({ children }: { children?: ReactNode }) => children,
}));
vi.mock("@react-navigation/native", () => ({
  createStaticNavigation: () => () => null,
  getActionFromState: vi.fn(),
  getStateFromPath: vi.fn(),
}));
vi.mock("../../state/threadOutboxDelivery", () => ({
  installThreadOutboxDelivery: () => () => {},
}));
vi.mock("../../state/composer-attachment-uploads", () => ({
  installComposerAttachmentUploads: () => () => {},
}));
vi.mock("../connection/permissionUpdateNotice", () => ({
  installPermissionUpdateNotice: () => () => {},
}));
vi.mock("../../native/ProjectChipIconImages", () => ({
  ProjectChipIconRasterizer: () => null,
}));
vi.mock("../threads/ThreadArrangementHost", () => ({
  ThreadArrangementHost: () => null,
}));
vi.mock("../../components/ui/Dialog", () => ({
  Host: () => null,
}));
vi.mock("../cloud/CloudAuthProvider", () => ({
  installCloudAccountService: () => () => {},
}));
vi.mock("../showcase/nativeShowcaseScene", () => ({
  prepareNativeShowcaseCapture: vi.fn(),
}));
vi.mock("../sharing/IncomingShareProvider", () => ({
  IncomingShareProvider: ({ children }: { children?: ReactNode }) => children,
}));
vi.mock("../settings/appearance/AppearancePreferencesProvider", () => ({
  useAppearancePreferences: () => {
    mocks.useAppearancePreferences();
    return {
      isReady: mocks.preferencesReady,
      isBootAppearanceReady: mocks.bootAppearanceReady,
      themeAppearance: "light" as const,
    };
  },
}));
vi.mock("../../AppProviders", () => ({
  AppProviders: ({ children }: { children?: ReactNode }) => children,
}));
vi.mock("../../Stack", () => ({
  RootStack: {},
}));
vi.mock("../../state/atom-registry", () => ({
  appAtomRegistry: AtomRegistry.make(),
}));
vi.mock("../../connection/runtime", () => ({ connectionAtomRuntime: {}, clearMobileResumeData: vi.fn() }));
// App claims the Pen direct-hint owner at module evaluation; the real module reaches expo-secure-store.
vi.mock("../../connection/penDirectAddrs", () => ({
  claimPenDirectHintOwner: vi.fn(() => "go"),
}));
vi.mock("../../installDisplayCache", () => ({ installDisplayCache: () => () => {} }));
vi.mock("../goat-bot/keptPerComputerStore", () => ({
  connectionRefusedAtom: vi.fn(),
  installKeptSummaryPersistence: () => () => {},
}));
vi.mock("../goat-bot/keptSummaryPersistence", () => ({
  mobileKeptSummaryPersistence: {},
}));
vi.mock("../goat-bot/useKeptPerComputer", () => ({
  followKeptPerComputerCatalog: () => () => {},
}));
vi.mock("../../state/composerCameraRecovery", () => ({
  recoverPendingComposerCameraPhoto: async () => {},
}));
vi.mock("../../state/use-composer-drafts", () => ({
  installComposerDraftBackgroundFlush: () => () => {},
  subscribeComposerDraftModelReconciliation: () => () => {},
}));
vi.mock("../../state/threads", () => ({
  environmentThreadShells: { threadShellAtom: null, threadRefsAtom: null },
  threadEnvironment: { pendingThreadIdsAtom: null },
}));
vi.mock("../../state/shell", async () => {
  const { Atom: EffectAtom } = await import("effect/reactivity");
  const atom = EffectAtom.make<HotShellSnapshot | null>(null).pipe(EffectAtom.keepAlive);
  return {
    environmentShell: { stateAtom: null },
    hotShellSnapshotAtom: atom,
    installHotShellPersistence: () => () => {},
  };
});
vi.mock("../../lib/startupMetrics", () => ({
  markInteractive: vi.fn(),
}));
vi.mock("../../components/ui/OverlayPortal", () => ({
  OverlayPortalHost: () => null,
}));
vi.mock("../../lib/appLinking", () => ({
  shouldHandleAppLink: () => false,
  restoreDraftLinkState: (state: unknown) => state,
  withoutPairingTarget: (state: unknown) => state,
  pairingFormLinkAction: () => undefined,
}));
vi.mock("@goat2/client/mobile-app-identity", () => ({
  APP_SCHEMES: ["goat2"],
}));
vi.mock("../cloud/publicConfig", () => ({
  hasCloudPublicConfig: () => false,
}));
vi.mock("../settings/scheduled-task-editor-state", () => ({
  takeScheduledTaskNewLink: (state: unknown) => state,
}));
vi.mock("../../lib/foundation-fast-refresh", () => ({
  disposeOnFoundationReplace: vi.fn(),
}));
vi.mock("../../lib/useMobileNavigationTheme", () => ({
  useMobileNavigationTheme: () => ({}),
}));
vi.mock("../../lib/useUiRuntimeMemoryWarningGc", () => ({
  useUiRuntimeMemoryWarningGc: vi.fn(),
}));
vi.mock("../../widgets/SubscriptionUsageCoordinator", () => ({
  SubscriptionUsageCoordinator: () => null,
}));
vi.mock("../voice-input/VoiceInputProvider", () => ({
  VoiceInputProvider: ({ children }: { children?: ReactNode }) => children,
}));
vi.mock("../voice-input/GlobalVoiceInputControl", () => ({
  GlobalVoiceInputControl: ({ children }: { children?: ReactNode }) => children,
}));
vi.mock("../settings/settings-navigation", () => ({
  restoreSettingsLinkState: (state: unknown) => state,
  settingsLinkAction: () => undefined,
}));
vi.mock("../workspace/workspace-selection-store", () => ({
  hydrateWorkspaceSelections: vi.fn(async () => {}),
  launchWorkspaceURL: vi.fn(async () => null),
  recordWorkspaceSelections: vi.fn(),
  settingsLinkPage: () => null,
}));
vi.mock("../workspace/workspace-detail-selection", () => ({
  workspaceDetailLinkAction: () => undefined,
}));
vi.mock("../../native/native-layout-metrics", () => ({
  NativeLayoutMetricsProvider: ({ children }: { children?: ReactNode }) => children,
}));
vi.mock("../../lib/rootNavigation", () => ({
  attachRootNavigation: vi.fn(),
  rootNavigationRef: { isReady: () => false, getRootState: () => undefined },
}));
vi.mock("../threads/new-task-flow-state", () => ({
  pruneNewTaskFlowStates: vi.fn(),
}));
vi.mock("../threads/new-task-branch-checkout-store", () => ({
  pruneNewTaskBranchCheckouts: vi.fn(),
}));
vi.mock("../../perf/perfHarness", () => ({
  installMobilePerfHarness: vi.fn(),
}));

import { SplashScreenCoordinator } from "../../App";
import { hotShellSnapshotAtom as mockedHotShellSnapshotAtom } from "../../state/shell";

function makeSnapshot(savedAt: number): HotShellSnapshot {
  return {
    schemaVersion: 1,
    savedAt,
    lastRoute: "Home",
    activeMachineId: null,
    machines: [],
    cards: [],
    pinnedBots: [],
    inboxCounts: { needsYou: 0, unread: 0, pendingApprovals: 0 },
    cursors: {},
    composerDrafts: {},
    outboxCount: 0,
  };
}

describe("SplashScreenCoordinator", () => {
  beforeEach(() => {
    (globalThis as { IS_REACT_ACT_ENVIRONMENT?: boolean }).IS_REACT_ACT_ENVIRONMENT = true;
    vi.useFakeTimers();
    mocks.splashHide.mockClear();
    mocks.useAppearancePreferences.mockClear();
    mocks.preferencesReady = true;
    mocks.bootAppearanceReady = false;
    resetLaunchSplashHomeRowsForTests();
  });

  afterEach(() => {
    vi.useRealTimers();
  });

  it("hides splash immediately at 0ms on fresh install (hotShellSnapshotAtom === null) without waiting 80ms", async () => {
    const registry = AtomRegistry.make();
    const container = document.createElement("div");
    document.body.appendChild(container);
    const root = createRoot(container);

    try {
      // Fresh install: hotShellSnapshotAtom is null.
      expect(registry.get(mockedHotShellSnapshotAtom)).toBeNull();

      await act(async () => {
        root.render(
          <RegistryContext.Provider value={registry}>
            <SplashScreenCoordinator />
          </RegistryContext.Provider>,
        );
      });

      // Must hide IMMEDIATELY at 0ms (never delayed by FRAME_ZERO_SPLASH_GUARD_MS = 80ms).
      expect(mocks.splashHide).toHaveBeenCalledTimes(1);
      // Active listener child must be unmounted with zero remaining subscriptions or timers.
      expect(getLaunchSplashHomeRowsListenerCountForTests()).toBe(0);
      expect(vi.getTimerCount()).toBe(0);
    } finally {
      await act(async () => root.unmount());
      container.remove();
      registry.dispose();
    }
  });

  it("unmounts active subscriptions after hiding so 500ms hotShellSnapshotAtom ticks and homeRows cause zero re-renders", async () => {
    const registry = AtomRegistry.make();
    const container = document.createElement("div");
    document.body.appendChild(container);
    const root = createRoot(container);

    try {
      // Hold splash briefly for Home rows on first render.
      const releaseHomeRows = holdLaunchSplashForHomeRows();

      await act(async () => {
        root.render(
          <RegistryContext.Provider value={registry}>
            <SplashScreenCoordinator />
          </RegistryContext.Provider>,
        );
      });

      expect(mocks.splashHide).toHaveBeenCalledTimes(0);
      expect(getLaunchSplashHomeRowsListenerCountForTests()).toBe(1);

      // Release home rows before the 80ms guard expires -> splash hides immediately and unmounts child.
      await act(async () => {
        releaseHomeRows();
      });

      expect(mocks.splashHide).toHaveBeenCalledTimes(1);
      expect(getLaunchSplashHomeRowsListenerCountForTests()).toBe(0);
      expect(vi.getTimerCount()).toBe(0);

      const renderCountAfterHide = mocks.useAppearancePreferences.mock.calls.length;

      // Simulate 5 subsequent 500ms hotShellSnapshotAtom persistence updates + homeRows hold attempts.
      await act(async () => {
        for (let tick = 1; tick <= 5; tick++) {
          registry.set(
            mockedHotShellSnapshotAtom as Atom.Writable<HotShellSnapshot | null>,
            makeSnapshot(1_700_000_000_000 + tick * 500),
          );
          const lateRelease = holdLaunchSplashForHomeRows();
          lateRelease();
          vi.advanceTimersByTime(500);
        }
        vi.advanceTimersByTime(FRAME_ZERO_SPLASH_GUARD_MS);
      });

      expect(mocks.useAppearancePreferences.mock.calls.length).toBe(renderCountAfterHide);
      expect(mocks.splashHide).toHaveBeenCalledTimes(1);
      expect(getLaunchSplashHomeRowsListenerCountForTests()).toBe(0);
    } finally {
      await act(async () => root.unmount());
      container.remove();
      registry.dispose();
    }
  });

  it("hides splash at 0ms using mirrored boot appearance without waiting for full Runtime.layer preferences", async () => {
    mocks.preferencesReady = false;
    mocks.bootAppearanceReady = true;
    const registry = AtomRegistry.make();
    const container = document.createElement("div");
    document.body.appendChild(container);
    const root = createRoot(container);

    try {
      await act(async () => {
        root.render(
          <RegistryContext.Provider value={registry}>
            <SplashScreenCoordinator />
          </RegistryContext.Provider>,
        );
      });

      expect(mocks.splashHide).toHaveBeenCalledTimes(1);
      expect(getLaunchSplashHomeRowsListenerCountForTests()).toBe(0);
      expect(vi.getTimerCount()).toBe(0);
    } finally {
      await act(async () => root.unmount());
      container.remove();
      registry.dispose();
    }
  });

  it("hides splash at the 80ms guard when neither full preferences nor boot mirror is ready yet", async () => {
    mocks.preferencesReady = false;
    mocks.bootAppearanceReady = false;
    const registry = AtomRegistry.make();
    const container = document.createElement("div");
    document.body.appendChild(container);
    const root = createRoot(container);

    try {
      await act(async () => {
        root.render(
          <RegistryContext.Provider value={registry}>
            <SplashScreenCoordinator />
          </RegistryContext.Provider>,
        );
      });

      expect(mocks.splashHide).toHaveBeenCalledTimes(0);

      await act(async () => {
        vi.advanceTimersByTime(FRAME_ZERO_SPLASH_GUARD_MS);
      });

      expect(mocks.splashHide).toHaveBeenCalledTimes(1);
    } finally {
      await act(async () => root.unmount());
      container.remove();
      registry.dispose();
    }
  });
});

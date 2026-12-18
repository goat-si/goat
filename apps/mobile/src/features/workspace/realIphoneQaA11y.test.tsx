// @vitest-environment jsdom
import { RegistryContext } from "@effect/atom-react";
import { EnvironmentId, ThreadId } from "@goat2/contracts";
import { AtomRegistry } from "effect/reactivity";
import { act, type ReactNode } from "react";
import { createRoot } from "react-dom/client";
import { beforeEach, describe, expect, it, vi } from "vite-plus/test";

import { makeThreadShellFixture } from "../../test-fixtures";
import { initialWorkspaceTabsState } from "./workspace-tabs-state";

const mocks = vi.hoisted(() => ({
  platform: {
    OS: "ios" as "ios" | "android",
    select: (obj: Record<string, unknown>) => obj.ios ?? obj.default,
  },
  selectTab: vi.fn(),
  selectDetail: vi.fn(),
  navigate: vi.fn(),
  dispatch: vi.fn(),
  openSettings: vi.fn(),
  workspace: {
    state: null as unknown as ReturnType<typeof initialWorkspaceTabsState>,
    settingsOpen: false,
    dispatch: vi.fn(),
    isTabActive: () => true,
    getScrollOffset: () => 0,
    recordScrollOffset: vi.fn(),
    bottomClearance: 0,
    bottomSafeArea: 0,
    usesFloatingDock: true,
  },
  lastMenuViewProps: null as Record<string, unknown> | null,
  lastRowPressableProps: null as Record<string, unknown> | null,
}));

vi.mock("react-native", () => ({
  Platform: mocks.platform,
  I18nManager: { isRTL: false },
  StyleSheet: { absoluteFill: {} },
  useWindowDimensions: () => ({ width: 390, height: 844, fontScale: 1 }),
  View: (props: {
    children?: ReactNode;
    testID?: string;
    accessibilityRole?: string;
    accessibilityLabel?: string;
  }) => (
    <div
      data-testid={props.testID}
      role={props.accessibilityRole}
      aria-label={props.accessibilityLabel}
    >
      {props.children}
    </div>
  ),
  Text: (props: { children?: ReactNode; accessibilityRole?: string }) => (
    <span role={props.accessibilityRole}>{props.children}</span>
  ),
  Pressable: (props: {
    children?: ReactNode | ((state: { pressed: boolean }) => ReactNode);
    testID?: string;
    accessibilityRole?: string;
    accessibilityLabel?: string;
    accessibilityState?: { selected?: boolean; disabled?: boolean };
    accessibilityActions?: ReadonlyArray<{ name: string; label?: string }>;
    onPress?: (event?: unknown) => void;
    onAccessibilityTap?: () => void;
    onAccessibilityAction?: (event: { nativeEvent: { actionName: string } }) => void;
    disabled?: boolean;
  }) => {
    if (props.accessibilityLabel?.includes("Alpha thread")) {
      mocks.lastRowPressableProps = props as unknown as Record<string, unknown>;
    }
    return (
      <button
        type="button"
        data-testid={props.testID}
        role={props.accessibilityRole}
        aria-label={props.accessibilityLabel}
        aria-selected={props.accessibilityState?.selected}
        aria-disabled={props.accessibilityState?.disabled ? "true" : undefined}
        onClick={() => props.onPress?.({ nativeEvent: {}, persist: () => {} })}
      >
        {typeof props.children === "function" ? props.children({ pressed: false }) : props.children}
      </button>
    );
  },
}));

vi.mock("@react-native-menu/menu", () => ({
  MenuView: (props: Record<string, unknown> & { children?: ReactNode }) => {
    mocks.lastMenuViewProps = props;
    return (
      <div
        data-testid="native-menu-view"
        role={props.accessibilityRole as string | undefined}
        aria-label={props.accessibilityLabel as string | undefined}
        data-accessible={props.accessible === undefined ? undefined : String(props.accessible)}
      >
        {props.children}
      </div>
    );
  },
}));

vi.mock("react-native-gesture-handler", () => ({
  GestureDetector: (props: { children?: ReactNode }) => <>{props.children}</>,
  Gesture: {
    Manual: () => {
      const g = {
        enabled: () => g,
        onTouchesDown: () => g,
        onTouchesUp: () => g,
        onTouchesCancelled: () => g,
      };
      return g;
    },
    Hover: () => {
      const g = {
        manualActivation: () => g,
        enabled: () => g,
        cancelsTouchesInView: () => g,
        runOnJS: () => g,
        onBegin: () => g,
        onFinalize: () => g,
      };
      return g;
    },
  },
}));

vi.mock("react-native-worklets", () => ({
  scheduleOnUI: (fn: (...args: unknown[]) => void, ...args: unknown[]) => fn(...args),
  scheduleOnRN: (fn: (...args: unknown[]) => void, ...args: unknown[]) => fn(...args),
}));
vi.mock("react-native-reanimated", () => ({
  default: {
    View: (props: { children?: ReactNode; testID?: string }) => (
      <div data-testid={props.testID}>{props.children}</div>
    ),
  },
  makeMutable: (value: unknown) => ({ value }),
  useAnimatedStyle: () => ({}),
  useReducedMotion: () => true,
  useSharedValue: (value: unknown) => ({ value }),
  withSpring: (value: unknown) => value,
  cancelAnimation: () => {},
}));

vi.mock("react-native-safe-area-context", () => ({
  useSafeAreaInsets: () => ({ top: 44, right: 0, bottom: 34, left: 0 }),
}));

vi.mock("react-native-svg", () => ({
  default: (props: { children?: ReactNode }) => <svg>{props.children}</svg>,
  Path: () => <path />,
}));

vi.mock("uniwind", () => ({
  withUniwind: <T,>(Component: T) => Component,
  useResolveClassNames: () => ({ backgroundColor: "#cccccc" }),
}));

vi.mock("expo", () => ({
  requireNativeModule: () => ({}),
  requireOptionalNativeModule: () => null,
  requireNativeView: () => () => null,
}));
vi.mock("expo-crypto", () => ({
  getRandomBytes: (size: number) => new Uint8Array(size),
  digest: async () => new ArrayBuffer(32),
  CryptoDigestAlgorithm: { SHA256: "SHA-256" },
}));
vi.mock("expo-secure-store", () => ({}));
vi.mock("expo-haptics", () => ({
  selectionAsync: vi.fn(async () => {}),
}));

vi.mock("@react-navigation/native", () => ({
  CommonActions: { navigate: (name: string) => ({ type: "NAVIGATE", payload: { name } }) },
  useNavigation: () => ({ navigate: mocks.navigate, dispatch: mocks.dispatch }),
  useRoute: () => ({ name: "Settings" }),
  useIsFocused: () => true,
}));

vi.mock("../../components/ui/AppSymbol", () => ({
  SymbolView: (props: { name: string }) => <span data-symbol={props.name} />,
}));

vi.mock("../../components/ui/AppText", () => ({
  AppText: (props: { children?: ReactNode; accessibilityRole?: string }) => (
    <span role={props.accessibilityRole}>{props.children}</span>
  ),
}));

vi.mock("../../components/ui/GlassSurface", () => ({
  GlassSurface: (props: { children?: ReactNode }) => <div>{props.children}</div>,
}));

vi.mock("../../i18n/safeGT", () => ({
  useSafeGT: () => (source: string, vars?: Record<string, unknown>) =>
    vars
      ? source.replace(/\{([a-zA-Z0-9_]+)\}/g, (match, key: string) =>
          vars[key] === undefined ? match : String(vars[key]),
        )
      : source,
}));

vi.mock("../settings/appearance/AppearancePreferencesProvider", () => ({
  useAppearancePreferences: () => ({ themeAppearance: "dark" }),
}));

vi.mock("../settings/settings-navigation", () => ({
  openSettings: mocks.openSettings,
}));

vi.mock("./useSelectWorkspaceTab", () => ({
  useSelectWorkspaceTab: () => mocks.selectTab,
}));

vi.mock("./useSelectWorkspaceDetail", () => ({
  useSelectWorkspaceDetail: () => mocks.selectDetail,
}));

vi.mock("./WorkspaceTabsContext", () => ({
  useWorkspaceTabs: () => mocks.workspace,
}));

vi.mock("./workspace-dock-keyboard", () => ({
  useDockKeyboardVisible: () => false,
}));

vi.mock("../showcase/mobilePreviewDemo", () => ({
  isMobilePreviewDemoAllowed: () => false,
  useMobilePreviewDemoState: () => ({
    enabled: false,
    accountName: "",
    inbox: [],
  }),
}));

vi.mock("../../state/threads", async () => {
  const { Atom } = await import("effect/reactivity");
  return {
    decisionInbox: {
      summaryAtom: Atom.make({ count: 0 }).pipe(Atom.keepAlive),
    },
    threadEnvironment: {
      pendingSyncAtom: () => Atom.make(new Set<string>() as ReadonlySet<string>).pipe(Atom.keepAlive),
      visit: { _tag: "visit" },
      interruptTurn: { _tag: "interruptTurn" },
    },
  };
});

vi.mock("../../state/use-visible-atom-value", () => ({
  useAtomValueWhileVisible: () => ({ count: 0 }),
}));

vi.mock("../../state/use-atom-command", () => ({
  useAtomCommand: () => vi.fn(async () => ({ _tag: "Success", value: {} })),
}));

vi.mock("../../state/session", () => ({
  useEnvironmentScope: () => true,
  useEnvironmentScopeDenied: () => false,
}));

vi.mock("../../state/use-thread-pr", () => ({ useThreadPr: () => null }));
vi.mock("../threads/useForkThread", () => ({
  useThreadRowFork: () => ({ menuActions: [], handleMenuEvent: () => false }),
}));
vi.mock("../threads/use-visible-second-clock", () => ({
  useVisibleSecondClock: () => Date.parse("2026-12-18T12:00:00.000Z"),
}));
vi.mock("../../lib/clock", () => ({
  useNowAfter: () => Date.parse("2026-12-18T12:00:00.000Z"),
}));
vi.mock("../../lib/useUniwindTheme", () => ({
  useUniwindTheme: () => ({
    "--color-card": "#111111",
    "--color-screen": "#111111",
    "--color-drawer": "#111111",
    "--color-thread-selected": "#222222",
    "--color-border": "#333333",
  }),
}));
vi.mock("../home/swipe-row-activation", () => ({
  useSwipeRowDormant: () => false,
}));
vi.mock("../home/thread-swipe-actions", () => ({
  ThreadSwipeable: (props: { children: (close: () => void) => ReactNode }) => (
    <div data-testid="thread-swipeable">{props.children(() => {})}</div>
  ),
}));
vi.mock("../../components/ProjectFavicon", () => ({ ProjectFavicon: () => null }));
vi.mock("../../components/ProviderIcon", () => ({
  ProviderIcon: () => null,
  ProviderInstanceIcon: () => null,
}));
vi.mock("../../components/EnvironmentMachineSymbol", () => ({
  EnvironmentMachineSymbol: () => null,
}));
vi.mock("../../components/ui/AppActivityIndicator", () => ({
  AppActivityIndicator: () => <span data-testid="spinner" />,
}));
vi.mock("../threads/CustomSnoozeSheet", () => ({ CustomSnoozeSheet: () => null }));
vi.mock("../../lib/copyTextWithHaptic", () => ({ copyTextWithHaptic: vi.fn() }));
vi.mock("../../lib/copyThreadReference", () => ({ copyThreadShell: vi.fn() }));
vi.mock("../../components/ui/Dialog", () => ({ alert: vi.fn() }));

vi.mock("expo-constants", () => ({ default: { expoConfig: {} } }));
vi.mock("../../lib/runtime", async () => {
  const Layer = await import("effect/Layer");
  return { layer: Layer.empty };
});
vi.mock("../../state/threadOutboxWaitReasons", () => ({
  useQueuedMessageWaitReason: () => null,
}));
vi.mock("../../state/threadOutboxRetryRequests", () => ({
  retryQueuedMessage: vi.fn(),
  UPLOAD_RETRY_EXHAUSTED_REASON: "upload_retry_exhausted",
}));
vi.mock("../../state/thread-order", async () => {
  const { Atom } = await import("effect/reactivity");
  return {
    threadArrangementOpenAtom: Atom.make(false).pipe(Atom.keepAlive),
  };
});
vi.mock("../../state/atom-registry", () => ({
  appAtomRegistry: { set: vi.fn(), get: vi.fn() },
}));
vi.mock("./AccountMenuPopover", async (importOriginal) => {
  const actual = await importOriginal<typeof import("./AccountMenuPopover")>();
  return actual;
});
vi.mock("../../state/workspace", () => ({
  useWorkspaceState: () => ({ environments: [] }),
}));
vi.mock("../fleet/fleetModel", () => ({
  useFleetUiState: () => ({ selectedEnvironmentId: null }),
  computeFleetCounts: () => ({ total: 0, online: 0, needsYou: 0, offline: 0 }),
}));
vi.mock("../fleet/useFleetMachines", () => ({
  useFleetMachines: () => [],
}));
vi.mock("../media-gen/events", () => ({
  openMobileMediaStudio: vi.fn(),
}));
vi.mock("../threads/use-pending-draft-branch", () => ({
  usePendingDraftBranch: () => null,
}));
vi.mock("../../components/ui/AdaptiveSheetContainer", () => ({
  AdaptiveSheetContainer: (props: { children?: ReactNode }) => <div>{props.children}</div>,
}));
vi.mock("../../lib/menu-action-colors", () => ({
  withMenuActionIconColors: <T,>(actions: T) => actions,
}));
vi.mock("../../native/v5-workspace-context", async () => {
  const { createContext } = await import("react");
  return {
    NativeWorkspaceTabActivityContext: createContext(null),
  };
});
vi.mock("../threads/turnThreadIntoProject", () => ({
  canTurnThreadIntoProject: () => false,
  turnThreadIntoProject: vi.fn(),
}));

const { WorkspaceMuseDock } = await import("./WorkspaceMuseDock");
const { WorkspaceTabHeader } = await import("./WorkspaceTabHeader");
const { SettingsRow } = await import("../settings/components/SettingsRow");
const { SettingsSidebarContext } = await import("../settings/components/SettingsSidebarContext");
const { ThreadListV2Row } = await import("../threads/thread-list-v2-items");

Object.assign(globalThis, { IS_REACT_ACT_ENVIRONMENT: true });

function render(node: ReactNode) {
  const host = document.createElement("div");
  const root = createRoot(host);
  const registry = AtomRegistry.make();
  act(() => {
    root.render(<RegistryContext.Provider value={registry}>{node}</RegistryContext.Provider>);
  });
  return {
    host,
    unmount: () => {
      act(() => root.unmount());
      registry.dispose();
    },
  };
}

describe("OPT-19 real-iPhone QA VoiceOver & accessibility contracts", () => {
  beforeEach(() => {
    mocks.platform.OS = "ios";
    mocks.selectTab.mockReset();
    mocks.selectDetail.mockReset();
    mocks.navigate.mockReset();
    mocks.dispatch.mockReset();
    mocks.openSettings.mockReset();
    mocks.workspace.settingsOpen = false;
    mocks.workspace.state = initialWorkspaceTabsState("bots");
    mocks.lastMenuViewProps = null;
    mocks.lastRowPressableProps = null;
  });

  it("exposes every bottom dock tab consistently with role='tab' and selected state on iOS and Android across every screen", () => {
    for (const os of ["ios", "android"] as const) {
      mocks.platform.OS = os;
      for (const activeTab of ["bots", "threads", "inbox", "library"] as const) {
        mocks.workspace.settingsOpen = false;
        mocks.workspace.state = initialWorkspaceTabsState(activeTab);
        const { host, unmount } = render(<WorkspaceMuseDock onNewTask={() => {}} />);

        expect(host.querySelector('[role="tablist"]')).not.toBeNull();
        expect(host.querySelector('[role="tabbar"]')).toBeNull();
        for (const tab of ["bots", "threads", "inbox", "library"] as const) {
          const el = host.querySelector(`[data-testid="muse-tab-${tab}"]`);
          expect(el?.getAttribute("role")).toBe("tab");
          expect(el?.getAttribute("aria-selected")).toBe(String(tab === activeTab));
        }
        unmount();
      }
    }
  });

  it("exposes Settings rows (Appearance, Language, Keyboard, Microphone) as role='button', never 'tab'", () => {
    for (const sidebar of [null, { selected: "SettingsAppearance" }] as const) {
      const { host, unmount } = render(
        <SettingsSidebarContext value={sidebar}>
          <SettingsRow icon="paintbrush" label="Appearance" target="SettingsAppearance" />
          <SettingsRow icon="globe" label="Language" value="English" target="SettingsLanguage" />
          <SettingsRow icon="keyboard" label="Keyboard" target="SettingsKeyboard" />
          <SettingsRow icon="mic" label="Microphone" target="SettingsMicrophone" />
        </SettingsSidebarContext>,
      );

      for (const label of ["Appearance", "Language, English", "Keyboard", "Microphone"]) {
        const button = host.querySelector(`button[aria-label="${label}"]`);
        expect(button).not.toBeNull();
        expect(button?.getAttribute("role")).toBe("button");
      }
      expect(host.querySelector('[role="tab"]')).toBeNull();
      unmount();
    }
  });

  it("exposes Account menu trigger consistently as role='button' across tabs", () => {
    const onOpen = vi.fn();
    const { host, unmount } = render(
      <WorkspaceTabHeader onOpenAccountMenu={onOpen} title={<span>Threads</span>} trailing={null} />,
    );
    const trigger = host.querySelector<HTMLButtonElement>('button[aria-label="Account menu"]');
    expect(trigger).not.toBeNull();
    expect(trigger?.getAttribute("role")).toBe("button");
    expect(host.querySelector('[role="tab"]')).toBeNull();
    act(() => trigger?.click());
    expect(onOpen).toHaveBeenCalledOnce();
    unmount();
  });

  it("activates ThreadListV2Row via VoiceOver onAccessibilityTap on both the MenuView container and RowPressable without breaking swipe", () => {
    const thread = makeThreadShellFixture({
      environmentId: EnvironmentId.make("env-1"),
      id: ThreadId.make("thread-alpha"),
      title: "Alpha thread",
    });
    const onSelectThread = vi.fn();
    const noop = () => {};
    const { host, unmount } = render(
      <ThreadListV2Row
        thread={thread}
        variant="card"
        wokeAt={null}
        timeLabel="2m"
        snoozePresetMinute=""
        project={null}
        providers={undefined}
        providerInstance={null}
        environmentLabel={null}
        onSelectThread={onSelectThread}
        onOpenThreadPullRequests={noop}
        onDeleteThread={noop}
        onNewThreadOnBranch={noop}
        onRenameThread={noop}
        onRegenerateThreadTitle={noop}
        onMarkThreadUnread={noop}
        onSettleThread={async () => true}
        onSnoozeThread={noop}
        onUnsnoozeThread={noop}
        onUnsettleThread={noop}
        onArchiveThread={noop}
        onPinThread={noop}
        onUnpinThread={noop}
        onSetThreadAutoSettle={noop}
        settlementSupported
        snoozeSupported
        snoozePresets={undefined}
        pinningSupported
        autoSettleOptOutSupported={false}
        titleRegenerationSupported={false}
        forkWorkspaceSupported={false}
        onSwipeableWillOpen={noop}
        onSwipeableClose={noop}
      />,
    );

    // Swipe wrapper stays intact.
    expect(host.querySelector('[data-testid="thread-swipeable"]')).not.toBeNull();

    // The outer native MenuView container (which intercepts iOS Fabric accessibility focus)
    // must expose button role and activate the row when VoiceOver triggers accessibilityActivate.
    expect(mocks.lastMenuViewProps).not.toBeNull();
    expect(mocks.lastMenuViewProps?.accessibilityRole).toBe("button");
    expect(typeof mocks.lastMenuViewProps?.onAccessibilityTap).toBe("function");

    act(() => {
      (mocks.lastMenuViewProps?.onAccessibilityTap as () => void)();
    });
    expect(onSelectThread).toHaveBeenCalledTimes(1);
    expect(onSelectThread).toHaveBeenCalledWith(thread);

    // Direct accessibility activation on the inner RowPressable also opens the thread.
    expect(typeof mocks.lastRowPressableProps?.onAccessibilityTap).toBe("function");
    act(() => {
      (mocks.lastRowPressableProps?.onAccessibilityTap as () => void)();
    });
    expect(onSelectThread).toHaveBeenCalledTimes(2);

    // Custom accessibilityAction "activate" also opens the thread.
    act(() => {
      (
        mocks.lastRowPressableProps?.onAccessibilityAction as (event: {
          nativeEvent: { actionName: string };
        }) => void
      )({ nativeEvent: { actionName: "activate" } });
    });
    expect(onSelectThread).toHaveBeenCalledTimes(3);

    // While the long-press menu is open, neither outer MenuView nor inner RowPressable activation navigates behind it.
    act(() => {
      (mocks.lastMenuViewProps?.onOpenMenu as () => void)();
      (mocks.lastMenuViewProps?.onAccessibilityTap as () => void)();
      (mocks.lastRowPressableProps?.onAccessibilityTap as () => void)();
      (
        mocks.lastMenuViewProps?.onAccessibilityAction as (event: {
          nativeEvent: { actionName: string };
        }) => void
      )({ nativeEvent: { actionName: "activate" } });
      (
        mocks.lastRowPressableProps?.onAccessibilityAction as (event: {
          nativeEvent: { actionName: string };
        }) => void
      )({ nativeEvent: { actionName: "activate" } });
    });
    expect(onSelectThread).toHaveBeenCalledTimes(3);

    act(() => {
      (mocks.lastMenuViewProps?.onCloseMenu as () => void)();
      (mocks.lastMenuViewProps?.onAccessibilityTap as () => void)();
    });
    expect(onSelectThread).toHaveBeenCalledTimes(4);

    unmount();
  });
});

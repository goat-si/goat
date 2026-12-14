import { encodeRemoteMachineThreadId } from "@goat2/client";
import type { EnvironmentProject } from "@goat2/client-runtime/state/shell";
import { ThreadId, ProjectId } from "@goat2/contracts";
import { makeThreadShellFixture } from "../../test-fixtures";
import { act, Profiler, type ReactNode } from "react";
import { createRoot } from "react-dom/client";
import { afterEach, beforeEach, expect, it, vi } from "vite-plus/test";

const { state, Children, Button } = vi.hoisted(() => ({
  state: {
    projects: [] as EnvironmentProject[],
    threads: [] as ReturnType<typeof makeThreadShellFixture>[],
    groups: vi.fn(),
    options: vi.fn(),
    os: "android",
    enabled: true,
    ota: false,
    split: false,
    bot: false,
    native: true,
    check: vi.fn(),
    checkOta: vi.fn(async () => ({ isAvailable: false, isRollBackToEmbedded: false })),
    openURL: vi.fn(),
    device: vi.fn(() => ({ versionName: "1.0", versionCode: 1 })),
    download: vi.fn(async () => ({ fileName: "beta.apk", sha256: "abc", sizeBytes: 100 })),
    install: vi.fn(async () => ({ status: "launched" })),
  },
  Children: ({ children }: { children: ReactNode }) => children,
  Button: ({
    label,
    onPress,
    loading,
  }: {
    label: string;
    onPress: () => void;
    loading?: boolean;
  }) => (
    <button disabled={loading} onClick={onPress}>
      {label}
    </button>
  ),
}));

// Keep both routes, the launch effect, build gate, controller and APK views real.
vi.mock("react-native", () => ({
  Platform: {
    get OS() {
      return state.os;
    },
    select: (values: Record<string, unknown>) => values[state.os],
  },
  AppState: { currentState: "active", addEventListener: () => ({ remove: vi.fn() }) },
  Linking: { openURL: state.openURL },
  View: ({ children }: { children: ReactNode }) => <div>{children}</div>,
  Pressable: ({
    accessibilityLabel,
    onPress,
  }: {
    accessibilityLabel: string;
    onPress: () => void;
  }) => <button onClick={onPress}>{accessibilityLabel}</button>,
  Switch: ({ value, onValueChange }: { value: boolean; onValueChange: (value: boolean) => void }) => (
    <input type="checkbox" checked={value} onChange={(event) => onValueChange(event.target.checked)} />
  ),
  useWindowDimensions: () => ({ width: 390, fontScale: 1 }),
}));
vi.mock("expo-constants", () => ({
  default: {
    expoConfig: {
      version: "1.0",
      extra: {
        get androidSelfUpdateEnabled() {
          return state.enabled;
        },
      },
    },
  },
}));
vi.mock("expo-application", () => ({
  applicationId: "si.goat.goat2.mobile",
  nativeBuildVersion: "1",
}));
vi.mock("expo-updates", () => ({
  get isEnabled() {
    return state.ota;
  },
  checkForUpdateAsync: state.checkOta,
}));
vi.mock("../../native/lazyNativeModules", () => ({
  loadExpo: async () => ({
    requireOptionalNativeModule: () =>
      state.native
        ? {
            getDeviceInfo: state.device,
            downloadAndVerifyApk: state.download,
            installVerifiedApk: state.install,
          }
        : null,
  }),
}));
vi.mock("../updates/androidReleaseChecker", () => ({
  createAndroidReleaseChecker: () => ({ check: state.check }),
}));
vi.mock("../../i18n/I18nProvider", () => ({
  useSafeGT: () => (s: string) => s,
  useGT: () => (s: string) => s,
}));
vi.mock("../../components/ui/AppText", () => ({ AppText: Children }));
vi.mock("../../components/ui/Button", () => ({ Button }));
vi.mock("../../components/ui/Progress", () => ({ Progress: () => null }));
vi.mock("../../components/ui/AppSymbol", () => ({ SymbolView: () => null }));
vi.mock("../../components/ui/Dialog", () => ({ alert: vi.fn() }));
vi.mock("../../components/ui/ScreenScrollView", () => ({ ScreenScrollView: Children }));
vi.mock("react-native-safe-area-context", () => ({ useSafeAreaInsets: () => ({ bottom: 0 }) }));
vi.mock("../settings/components/SettingsScreen", () => ({ SettingsScreen: Children }));
vi.mock("../settings/components/SettingsSection", () => ({ SettingsSection: Children }));
vi.mock("../settings/components/SettingsRow", () => ({ SettingsRow: Button }));
vi.mock("../../lib/clock", () => ({ useDeadlinePassed: () => false }));

vi.mock("../../lib/uuid", () => ({ uuidv4: vi.fn() }));
vi.mock("@react-navigation/native", () => ({ useNavigation: () => ({}) }));
vi.mock("../../components/ui/Toolbar", () => ({ Toolbar: () => null }));
vi.mock("../../components/ui/AndroidScreenHeader", () => ({ AndroidScreenHeader: () => null }));
vi.mock("../../native/StackHeader", () => ({ NativeStackScreenOptions: () => null }));
vi.mock("../../native/native-layout-metrics", () => ({
  useDeviceType: () => "phone",
  useNativeColumnLayoutMetrics: () => null,
}));
vi.mock("../../state/entities", () => ({ useProjects: () => state.projects }));
vi.mock("../../state/threads", () => ({ steadyNavigationThreadShellsAtom: null }));
vi.mock("../../state/workspace", () => ({
  useWorkspaceState: () => ({ environments: [], state: {} }),
}));
vi.mock("../../state/use-environment-pull-refresh", () => ({ useHomePullRefresh: () => ({}) }));
vi.mock("../../state/use-pending-new-tasks", () => ({
  useLaunchingThreads: () => state.threads,
  usePendingNewTasks: () => [],
}));
vi.mock("../../state/use-remote-environment-registry", () => ({
  useSavedRemoteConnections: () => ({}),
}));
vi.mock("../layout/AdaptiveWorkspaceLayout", () => ({
  useAdaptiveWorkspaceLayout: () => ({ layout: { usesSplitView: state.split }, panes: {} }),
}));
vi.mock("../layout/WorkspaceEmptyDetail", () => ({ WorkspaceEmptyDetail: () => "Split" }));
vi.mock("../connection/OfflineHubRecoveryBanner", () => ({ OfflineHubRecoveryBanner: () => null }));
vi.mock("../connection/hubEnvironment", () => ({ selectHubEnvironmentId: () => null }));
vi.mock("../connection/useStoredHubEnvironment", () => ({ useStoredHubEnvironment: () => ({}) }));
vi.mock("../workspace/WorkspaceTabsContext", () => ({
  useWorkspaceTabs: () => (state.bot ? null : { state: { tabs: { threads: { query: "" } } } }),
}));
vi.mock("../workspace/useSelectWorkspaceTab", () => ({ useSelectWorkspaceTab: () => vi.fn() }));
vi.mock("../workspace/useSelectWorkspaceDetail", () => ({
  useSelectWorkspaceDetail: () => vi.fn(),
}));
vi.mock("../settings/settings-navigation", () => ({ openSettings: vi.fn() }));
vi.mock("../goat-bot/MobileBotList", () => ({ MobileBotList: () => "Bot" }));
vi.mock("../goat-bot/GoatBotModelAndroidMenu", () => ({ GoatBotModelAndroidMenu: () => null }));
vi.mock("../goat-bot/useMobileGoatBotModel", () => ({ useMobileGoatBotModelMenu: () => null }));
vi.mock("../goat-bot/useMobileGoatBotHomeMode", () => ({
  useMobileGoatBotModeButton: () => ({ mode: state.bot ? "bot" : "threads" }),
}));
vi.mock("./ThreadUndoNotice", () => ({ ThreadUndoNotice: () => null }));
vi.mock("./MobileThreadGroupsSection", () => ({ MobileThreadGroupsSection: state.groups }));
vi.mock("./HomeScreen", () => ({ HomeScreen: ({ threads, projectOptions }: { threads: typeof state.threads; projectOptions: unknown }) => {
  state.options(projectOptions);
  return threads[0]?.title ?? "Threads";
} }));
vi.mock("./HomeHeader", () => ({ HomeHeader: () => null }));
vi.mock("./WorkspaceConnectionTitle", () => ({ getConnectionAwareBrandHeaderOptions: () => ({}) }));
vi.mock("./home-route-visibility", () => ({
  useHomeRouteVisibility: () => ({ visible: true }),
  useAtomValueWhileVisible: () => [],
}));
vi.mock("./home-list-options", () => ({
  useHomeListOptions: () => ({
    options: { selectedEnvironmentId: null, selectedProjectKey: null },
  }),
}));
vi.mock("./useThreadListActions", () => ({ useThreadListActions: () => ({}) }));
vi.mock("./usePendingTaskListActions", () => ({ usePendingTaskListActions: () => ({}) }));

const available = (tagName: string) => ({
  status: "available",
  release: {
    tagName,
    versionName: tagName,
    asset: {
      apkFileName: "beta.apk",
      apkDownloadUrl: "apk",
      sha256DownloadUrl: "digest",
      apkSizeBytes: 100,
    },
  },
});

let container: HTMLDivElement;
let root: ReturnType<typeof createRoot>;
const commits = vi.fn();

beforeEach(() => {
  vi.resetModules();
  vi.clearAllMocks();
  vi.stubGlobal("IS_REACT_ACT_ENVIRONMENT", true);
  Object.assign(state, {
    os: "android",
    enabled: true,
    ota: false,
    native: true,
    split: false,
    bot: false,
  });
  state.check.mockResolvedValue(available("2.0"));
  container = document.createElement("div");
  root = createRoot(container);
});

afterEach(async () => {
  await act(async () => root.unmount());
  vi.unstubAllGlobals();
});

async function home() {
  const { HomeRouteScreen } = await import("./HomeRouteScreen");
  const { WorkspaceTabHeaderAboveContext } =
    await import("../workspace/workspace-tab-header-context");
  await act(async () =>
    root.render(
      <Profiler id="home" onRender={commits}>
        <WorkspaceTabHeaderAboveContext value={!state.split && !state.bot}>
          <HomeRouteScreen />
        </WorkspaceTabHeaderAboveContext>
      </Profiler>,
    ),
  );
  await act(async () => vi.dynamicImportSettled());
}

async function about() {
  const { SettingsAboutRouteScreen } = await import("../settings/SettingsAboutRouteScreen");
  await act(async () => root.render(<SettingsAboutRouteScreen />));
}

function button(label: string) {
  return [...container.querySelectorAll("button")].find((b) => b.textContent === label);
}

async function press(label: string) {
  const action = button(label);
  expect(action, label).toBeDefined();
  await act(async () => action?.click());
}

it.each(["Threads", "Split", "Bot"])("shows the launch result once on %s Home", async (mode) => {
  state.split = mode === "Split";
  state.bot = mode === "Bot";
  await home();
  expect(state.check).toHaveBeenCalledExactlyOnceWith(expect.anything(), { manual: false });
  expect(container.textContent).toContain(mode);
  expect(container.textContent?.match(/Update available/g)).toHaveLength(1);
  await press("Update");
  expect(state.install).toHaveBeenCalledWith("beta.apk", "abc");
});

it("keeps quiet on current checks, dismisses just this release and keeps About actionable", async () => {
  state.check.mockResolvedValueOnce({ status: "up-to-date" });
  await home();
  expect(container.innerHTML).toBe("Threads");
  const { androidApkUpdater } = await import("../updates/androidApkUpdater");
  const count = commits.mock.calls.length;
  state.check.mockResolvedValueOnce({ status: "up-to-date" });
  await act(async () => androidApkUpdater.checkForUpdate({ manual: true }));
  expect(commits).toHaveBeenCalledTimes(count);
  await act(async () => androidApkUpdater.checkForUpdate());
  await press("Dismiss update notice");
  expect(container.innerHTML).toBe("Threads");
  await about();
  expect(button("Update")).toBeDefined();
  await home();
  expect(container.innerHTML).toBe("Threads");
  state.check.mockResolvedValueOnce(available("3.0"));
  await act(async () => androidApkUpdater.checkForUpdate());
  expect(button("Update")).toBeDefined();
});

it("checks manually and launches the verified install on About without Expo OTA", async () => {
  await about();
  expect(container.textContent).toMatch(/Version.*Android Beta update.*Check beta builds/);
  expect(button("Check for app updates")).toBeUndefined();
  await press("Check");
  expect(state.check).toHaveBeenCalledExactlyOnceWith(expect.anything(), { manual: true });
  await press("Update");
  expect(state.download).toHaveBeenCalledExactlyOnceWith("apk", "digest", "beta.apk");
  expect(state.install).toHaveBeenCalledExactlyOnceWith("beta.apk", "abc");
  await press("Install");
  expect(state.install).toHaveBeenCalledTimes(2);
  expect(state.download).toHaveBeenCalledOnce();
  expect(state.openURL).not.toHaveBeenCalled();
});

it("keeps OTA, APK and beta links independent and recovers from a failed check", async () => {
  state.ota = true;
  state.check.mockResolvedValueOnce({ status: "error", code: "offline" });
  await about();
  await press("Check for app updates");
  expect(state.check).not.toHaveBeenCalled();
  await press("Check");
  expect(container.textContent).toContain("You are offline");
  await press("Try again");
  expect(button("Update")).toBeDefined();
  expect(state.checkOta).toHaveBeenCalledOnce();
  expect(state.openURL).not.toHaveBeenCalled();
});

it.each([
  ["ios", true, true],
  ["android", false, true],
  ["android", true, false],
] as const)("hides both controls on %s with flag %s and native %s", async (os, enabled, native) => {
  Object.assign(state, { os, enabled, native });
  await home();
  expect(container.innerHTML).toBe("Threads");
  await about();
  expect(container.textContent).not.toContain("Android Beta update");
  expect(button("Check")).toBeUndefined();
  expect(state.device).not.toHaveBeenCalled();
  expect(state.check).not.toHaveBeenCalled();
});

it("skips empty group projections during populated local and remote Home updates", async () => {
  state.enabled = false;
  state.threads = Array.from({ length: 120 }, (_, i) => makeThreadShellFixture({
    id: ThreadId.make(i % 2 ? encodeRemoteMachineThreadId("peer", "t-" + i) : "t-" + i),
  }));
  state.projects = ["Alpha", "Beta"].map((title, i) => ({
    environmentId: state.threads[0]!.environmentId, id: ProjectId.make(i ? "project-2" : "project-test"),
    title, workspaceRoot: "/projects/" + title, repositoryIdentity: null,
    defaultModelSelection: null, scripts: [], createdAt: "2026-01-01T00:00:00.000Z",
    updatedAt: "2026-01-01T00:00:00.000Z",
  }));
  try {
    await home();
    commits.mockClear();
    state.groups.mockClear();
    for (let i = 0; i < 30; i++) {
      state.threads = state.threads.map((thread, index) => index === i ? {
        ...thread, title: "Title " + i,
        source: { ...thread.source, seq: i + 1, contextUsage: { usedTokens: i + 1 } },
      } : thread);
      await home();
    }
    expect(container.textContent).toContain("Title 0");
    expect(commits).toHaveBeenCalledTimes(30);
    expect.soft(new Set(state.options.mock.calls.map(([options]) => options)).size).toBe(1);
    expect(state.groups).not.toHaveBeenCalled();
    expect(state.options.mock.lastCall?.[0]).toHaveLength(2);
    state.projects = state.projects.map((project) => ({ ...project, title: project.title + " renamed" }));
    await home();
    expect(state.options.mock.lastCall?.[0]).toContainEqual(expect.objectContaining({ label: "Alpha renamed" }));
  } finally {
    state.projects = [];
    state.threads = [];
  }
});

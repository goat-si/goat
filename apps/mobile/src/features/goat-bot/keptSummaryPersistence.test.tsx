import { retireResumeCache } from "../../connection/resumeCacheRetirement";
import { clearClientCaches } from "../../state/client-cache-state";
import * as conversation from "../../connection/conversation-cache";
import * as hotShell from "../../persistence/hot-shell-store";
import { mobilePoolObserver } from "./mobilePoolOwner";
import { installDisplayCache } from "../../installDisplayCache";
import { resetHotShellStoreForTests } from "../../persistence/hot-shell-store";
import { displayStore, onDraftBoundary, installDisplayStore, clearDisplayData } from "../../persistence/pairedDisplayCache";
import { RegistryContext } from "@effect/atom-react";
import {
  BearerConnectionCredential,
  BearerConnectionProfile,
  BearerConnectionTarget,
  type ConnectionCredential,
} from "@goat2/client-runtime/connection";
import { managedRelaySessionAtom } from "@goat2/client-runtime/relay";
import { BotProfile, ChannelListOpenAsksResult, EnvironmentId } from "@goat2/contracts";
import * as Effect from "effect/Effect";
import * as ManagedRuntime from "effect/ManagedRuntime";
import * as Option from "effect/Option";
import * as Schema from "effect/Schema";
import { AtomRegistry } from "effect/reactivity";
import * as NodeCrypto from "node:crypto";
import * as NodeFS from "node:fs";
import * as NodeOS from "node:os";
import * as NodePath from "node:path";
import * as NodeSqlite from "node:sqlite";
import { act, createContext, useLayoutEffect, type ReactNode } from "react";
import { createRoot } from "react-dom/client";
import { expect, it, vi } from "vite-plus/test";

const fixture = vi.hoisted(() => ({
  credentials: new Map<string, ConnectionCredential>(),
  secureItems: new Map<string, string>(),
  runDatabase: vi.fn(),
  open: vi.fn(),
  registry: undefined as unknown as AtomRegistry.AtomRegistry,
  width: 400,
  appState: {
    currentState: "active",
    listeners: new Set<(state: string) => void>(),
    addEventListener: (_event: string, listener: (state: string) => void) => {
      fixture.appState.listeners.add(listener);
      return { remove: () => fixture.appState.listeners.delete(listener) };
    },
  },
}));
vi.mock("../../persistence/mobile-database-migration", () => ({
  openMigratedMobileDatabase: fixture.open,
}));
vi.mock("../../connection/conversation-cache", async (importOriginal) => ({
  ...await importOriginal<typeof conversation>(),
  resolveConversationCacheNative: async () => null,
}));
vi.mock("../../lib/projectFaviconDatabaseCache", () => ({
  projectFaviconDatabaseCache: { clearEnvironment: async () => {} },
}));
vi.mock("../../lib/runtime", async () => ({
  layer: (await import("effect/Layer")).empty,
  runtime: { runPromise: fixture.runDatabase, runPromiseExit: async () => ({ _tag: "Success" }) },
}));
vi.mock("../../connection/runtime", async () => {
  const { CredentialStore } = await import("@goat2/client-runtime/connection");
  const { Atom } = await import("effect/reactivity");
  const Effect = await import("effect/Effect");
  const Layer = await import("effect/Layer");
  const Option = await import("effect/Option");
  return {
    connectionAtomRuntime: Atom.runtime(
      Layer.succeed(CredentialStore.ConnectionCredentialStore, {
        get: (id) => Effect.sync(() => Option.fromNullishOr(fixture.credentials.get(id))),
        put: () => Effect.void,
        remove: () => Effect.void,
      }),
    ),
  };
});
vi.mock("expo-constants", () => ({ default: { expoConfig: { extra: { androidSelfUpdateEnabled: false } } } }));
vi.mock("expo-crypto", () => ({
  CryptoDigestAlgorithm: { SHA256: "sha256" },
  digestStringAsync: async (algorithm: string, value: string) =>
    NodeCrypto.createHash(algorithm).update(value).digest("hex"),
}));
vi.mock("expo-secure-store", () => ({
  getItemAsync: async (key: string) => fixture.secureItems.get(key) ?? null,
  setItemAsync: async (key: string, value: string) => void fixture.secureItems.set(key, value),
  deleteItemAsync: async (key: string) => void fixture.secureItems.delete(key),
}));
vi.mock("expo-haptics", () => ({ impactAsync: async () => {} }));
// The phone's Rust Pen transport (GoatPenRs, the only one since mobile Pen L3-A): each test sets how a dial ends. Its
// open rejects with the error the real adapter builds from the authenticated refusal (penTransportBridge.ts).
const penNative = vi.hoisted(() => ({
  openSocket: vi.fn(),
  cancelOpen: vi.fn(async () => {}),
  sendText: vi.fn(async () => {}),
  closeSocket: vi.fn(async () => {}),
  socketPath: vi.fn(async () => "relay" as const),
  forgetRelayWinners: vi.fn(async () => {}),
  forgetNodeRelayWinner: vi.fn(async () => {}),
  onSocketMessage: vi.fn(() => ({ remove() {} })),
  onSocketClose: vi.fn(() => ({ remove() {} })),
  onTransportActivity: vi.fn(() => ({ remove() {} })),
  compiledRelays: vi.fn(() => ["wss://relay.example"]),
}));
vi.mock("@goat/mobile-pen-native", () => {
  throw new Error("the Go Pen module was loaded");
});
vi.mock("../../connection/penTransportBridge", async (importOriginal) => ({
  ...(await importOriginal<typeof import("../../connection/penTransportBridge")>()),
  resolveRustPenAdapter: async () => penNative,
}));
vi.mock("../../components/ui/SheetHeader", () => ({ SheetHeader: () => null }));
vi.mock("react-native", () => ({
  ActivityIndicator: () => null,
  AppState: fixture.appState,
  Platform: { OS: "android" },
  useWindowDimensions: () => ({ width: fixture.width, height: 800 }),
  ScrollView: ({ children }: { children?: ReactNode }) => <div>{children}</div>,
  View: ({ children }: { children?: ReactNode }) => <div>{children}</div>,
  Text: ({ children }: { children?: ReactNode }) => <span>{children}</span>,
  Pressable: ({ children }: { children?: ReactNode }) => <button>{children}</button>,
}));
vi.mock("react-native-safe-area-context", () => ({
  SafeAreaInsetsContext: createContext(null),
  useSafeAreaInsets: () => ({ bottom: 0 }),
}));
vi.mock("react-native-keyboard-controller", () => ({
  useKeyboardState: () => false,
}));
vi.mock("react-native-reanimated", async () => {
  const { useRef } = await import("react");
  return {
    default: { View: ({ children }: { children?: ReactNode }) => <div>{children}</div> },
    Easing: { inOut: () => undefined, cubic: () => undefined },
    ReduceMotion: { System: "system" },
    runOnJS: () => () => {},
    useSharedValue: (value: unknown) =>
      useRef({
        value,
        set(next: unknown) {
          this.value = next;
        },
      }).current,
    useAnimatedStyle: () => ({}),
    useDerivedValue: () => ({ value: 0 }),
    withTiming: (value: number) => value,
  };
});
vi.mock("@react-navigation/native", () => ({
  useFocusEffect: () => {},
  useNavigation: () => ({}),
  useNavigationState: (select: (state: unknown) => unknown) =>
    select({ index: 0, routes: [{ name: "Home" }] }),
}));
vi.mock("../../state/atom-registry", () => ({
  get appAtomRegistry() {
    return fixture.registry;
  },
}));
vi.mock("../../connection/catalog", async () => {
  const { Atom } = await import("effect/reactivity");
  return {
    environmentCatalog: {
      catalogValueAtom: Atom.make({ entries: new Map(), isReady: true }).pipe(Atom.keepAlive),
    },
  };
});
vi.mock("../../state/presentation", async () => {
  const { Atom } = await import("effect/reactivity");
  return { environmentPresentations: { presentationsAtom: Atom.make(new Map()) } };
});
vi.mock("../../state/session", async () => {
  const { Atom } = await import("effect/reactivity");
  const Option = await import("effect/Option");
  const prepared = Atom.make(Option.none()).pipe(Atom.keepAlive);
  return { environmentSession: { preparedConnectionValueAtom: () => prepared } };
});
vi.mock("../../state/preferences", async () => {
  const { Atom, AsyncResult } = await import("effect/reactivity");
  return {
    mobilePreferencesAtom: Atom.make(AsyncResult.success({ homeMode: "bot" })),
    updateMobilePreferencesAtom: Atom.make(null),
  };
});
vi.mock("../../state/environments", () => ({ useEnvironments: () => ({ environments: [] }) }));
vi.mock("../../state/entities", () => ({ useProjects: () => [] }));
vi.mock("../../state/threads", () => ({ steadyNavigationThreadShellsAtom: null }));
vi.mock("../../state/channels", () => ({ channelEnvironment: {} }));
vi.mock("./openAsksRead", () => ({ openAsks: () => null }));
vi.mock("../../state/workspace", () => ({
  useWorkspaceState: () => ({ environments: [], state: { hasConnections: true } }),
}));
vi.mock("../../state/use-pending-new-tasks", () => ({
  useLaunchingThreads: () => [],
  usePendingNewTasks: () => [],
}));
vi.mock("../../state/use-remote-environment-registry", () => ({
  useSavedRemoteConnections: () => ({ savedConnectionsById: new Map() }),
}));
vi.mock("../../state/use-composer-drafts", () => ({
  getComposerCloudAccountId: async () => null,
  restoreCloudComposerDrafts: async () => {},
}));
vi.mock("../agent-awareness/remoteRegistration", () => ({
  releaseAgentAwarenessRelayTokenProvider: () => {},
  setAgentAwarenessRelayTokenProvider: () => {},
  unregisterAgentAwarenessDeviceForCurrentUser: () => Effect.void,
}));
vi.mock("../cloud/cloud-drafts", async () => {
  const { AsyncResult } = await import("effect/reactivity");
  return { removeCloudEnvironments: { run: async () => AsyncResult.success(undefined) } };
});
vi.mock("../cloud/publicConfig", () => ({ resolveRelayClerkTokenOptions: () => undefined }));
vi.mock("../cloud/connectOnboarding", () => ({
  clearConnectOnboardingRequest: () => {},
  requestConnectOnboarding: () => {},
}));
vi.mock("./GoatBotFace", () => ({ GoatBotFaceAvatar: () => null }));
vi.mock("./MobileBotRosterView", () => ({ MobileHomeSegments: () => null }));
vi.mock("./MobileBotCreationForm", () => ({ RosterNewBotSheet: () => null }));
vi.mock("./MobileBotEditSheet", () => ({ MobileBotEditSheet: () => null }));
vi.mock("./useMobileBotPreview", () => ({ useMobileBotPreview: () => null }));
vi.mock("../../state/execution-machine/useExecutionMachine", () => ({
  useExecutionMachine: () => ({ primary: "env", environmentId: "env" }),
  useExecutionCatalog: () => ({ machines: [] }),
}));
vi.mock("./useMobileBotManage", () => ({ useMobileBotManage: () => ({}) }));
vi.mock("../../state/query", () => ({
  useEnvironmentQuery: () => ({
    data: null, successResult: null, error: null, cause: null,
    isDisabled: true, isPending: false, isSuccess: false, refresh: () => {},
  } satisfies import("../../state/query").EnvironmentQueryView<never>),
}));
vi.mock("../../components/ui/AndroidAnchoredMenu", () => ({ AndroidAnchoredMenu: () => null }));
vi.mock("./useMobileGoatBotModel", () => ({ useMobileGoatBotModelMenu: () => null }));
vi.mock("./GoatBotModelAndroidMenu", () => ({ GoatBotModelAndroidMenu: () => null }));
vi.mock("../home/ThreadUndoNotice", () => ({ ThreadUndoNotice: () => null }));
vi.mock("../home/HomeScreen", () => ({ HomeScreen: () => <div>Threads view</div> }));
vi.mock("../home/HomeHeader", () => ({ HomeHeader: () => null }));
vi.mock("../home/AndroidHomeFab", () => ({
  AndroidHomeFabLayout: ({ children }: { children: ReactNode }) => children,
}));
vi.mock("../home/WorkspaceConnectionTitle", () => ({
  getConnectionAwareBrandHeaderOptions: () => ({}),
}));
vi.mock("../home/home-list-options", () => ({
  HomeListOptionsProvider: ({ children }: { children: ReactNode }) => children,
  useHomeListOptions: () => ({
    options: { selectedEnvironmentId: null, selectedProjectKey: null },
    setSelectedProjectKey: () => {},
  }),
}));
vi.mock("../home/home-route-visibility", () => ({
  useAtomValueWhileVisible: () => [],
  useHomeRouteVisibility: () => ({ visible: true }),
}));
vi.mock("../home/useThreadListActions", () => ({ useThreadListActions: () => ({}) }));
vi.mock("../home/usePendingTaskListActions", () => ({ usePendingTaskListActions: () => ({}) }));
vi.mock("../workspace/AndroidWorkspaceNavigation", () => ({
  AndroidWorkspaceNavigation: () => null,
  ANDROID_WORKSPACE_RAIL_WIDTH: 72,
}));
vi.mock("../workspace/WorkspaceMuseDock", () => ({ WorkspaceMuseDock: () => null }));
vi.mock("../workspace/AndroidWorkspaceSidebar", () => ({
  AndroidWorkspaceSidebar: ({ children }: { children: ReactNode }) => children,
}));
vi.mock("../workspace/AndroidWorkspaceTabsProvider", () => ({
  useAndroidWorkspaceRoot: () => null,
}));
vi.mock("../../native/AndroidHingeObserver", () => ({ AndroidHingeObserver: () => null }));
vi.mock("../threads/ThreadNavigationSidebar", () => ({
  ThreadNavigationSidebar: () => <div>Threads sidebar</div>,
}));
vi.mock("../threads/use-open-thread-pull-requests", () => ({
  useOpenThreadPullRequests: () => () => {},
}));
vi.mock("../../state/use-thread-pr", () => ({ withKnownPullRequestSummary: () => null }));
vi.mock("../keyboard/hardwareKeyboardCommands", () => ({
  useHardwareKeyboardCommand: () => {},
  parseActiveThreadPath: () => null,
}));
vi.mock("../layout/workspace-inspector-pane", () => ({ WorkspaceInspectorPane: () => null }));
vi.mock("../layout/WorkspaceEmptyDetail", () => ({ WorkspaceEmptyDetail: () => null }));
vi.mock("../updates/app-updates", () => ({
  checkForAppUpdateOnLaunch: async () => {},
  startAppUpdateForegroundRecheck: () => {},
}));
vi.mock("../workspace/WorkspaceTabsContext", () => ({ useWorkspaceTabs: () => null }));
vi.mock("../workspace/workspace-selection-store", () => ({
  currentWorkspaceSelections: () => ({}),
  workspaceSelectionCheck: {},
}));
vi.mock("../workspace/useSelectWorkspaceTab", () => ({ useSelectWorkspaceTab: () => () => {} }));
vi.mock("../workspace/useSelectWorkspaceDetail", () => ({
  startOpeningDetail: () => {},
  useSelectWorkspaceDetail: () => () => {},
}));
vi.mock("../settings/settings-navigation", () => ({ openSettings: () => {} }));
vi.mock("../../components/ui/Toolbar", () => ({ Toolbar: () => null }));
vi.mock("../../lib/copyTextWithHaptic", () => ({ copyTextWithHaptic: async () => {} }));
vi.mock("../../components/ui/AppText", () => ({ AppText: () => null }));
vi.mock("../../components/ui/AppSymbol", () => ({ SymbolView: () => null }));
vi.mock("../../components/ui/Button", () => ({ Button: () => null }));
vi.mock("../../components/ui/AndroidScreenHeader", () => ({ AndroidScreenHeader: () => null }));
vi.mock("../../native/StackHeader", () => ({ NativeStackScreenOptions: () => null }));
vi.mock("../../native/native-layout-metrics", () => ({
  useDeviceType: () => "phone",
  useNativeLayoutMetrics: () => null,
  useNativeColumnLayoutMetrics: () => null,
}));

import { environmentCatalog } from "../../connection/catalog";
import { environmentSession } from "../../state/session";
import { penMachineRecords, penMachineTarget } from "../../connection/penMachines";
import { nativeSecretStore, secureStore } from "../../persistence/namespaced-secure-store";
import {
  botSummaryCloudAccountKey,
  botSummaryGlobalPurgeKey,
  layer,
  MobileDatabase,
} from "../../persistence/mobile-database";
import { createMobileCloudSessionController, MOBILE_CLOUD_NOISE_KEY, mobileCloudSession } from "../cloud/mobileCloudSession";
import { cloudAccountService } from "../cloud/cloudAccountService";
import { HomeRouteScreen } from "../home/HomeRouteScreen";
import { AdaptiveWorkspaceLayout } from "../layout/AdaptiveWorkspaceLayout";
import {
  connectionRefusedAtom,
  keptAtom,
  installKeptSummaryPersistence,
  refuseConnection,
  setReadRefresher,
} from "./keptPerComputerStore";
import { followKeptPerComputerCatalog } from "./useKeptPerComputer";
import { Goat2PenConnectionTarget } from "@goat2/client-runtime/connection";
import * as ConnectionDriver from "@goat2/client-runtime/connection/driver";
import * as ConnectionResolver from "@goat2/client-runtime/connection/resolver";
import { ClientCapabilities } from "@goat2/client-runtime/platform";
import * as RpcSession from "@goat2/client-runtime/rpc/session";
import * as HttpClient from "effect/http/HttpClient";
import { PenSocket } from "../../connection/penSocket";
import { environmentPresentations } from "../../state/presentation";
import { useKeptBotSummary } from "./useOfflineBotSummary";
import { createMobileKeptSummaryPersistence } from "./keptSummaryPersistence";

const env = EnvironmentId.make("studio");
const now = Date.parse("2026-11-22T10:42:00.000Z");
const day = 24 * 60 * 60 * 1000;
const bot = Schema.decodeUnknownSync(BotProfile)({
  botId: "scout",
  role: "member",
  name: "Scout",
  avatar: "🦉",
  purpose: "Private instructions",
  defaultProjectId: null,
  defaultModelSelection: null,
  environmentId: env,
  sessionThreadId: "private-thread",
  createdAt: new Date(now).toISOString(),
  updatedAt: new Date(now).toISOString(),
});

const asks = Schema.decodeUnknownSync(ChannelListOpenAsksResult)({
  asks: [
    {
      botId: "scout",
      kind: "approval",
      taskId: "task",
      text: "Private question",
      requestId: "private-request",
      askedAt: new Date(now).toISOString(),
    },
  ],
  total: 1,
  truncated: false,
});

function phone() {
  const directory = NodeFS.mkdtempSync(NodePath.join(NodeOS.tmpdir(), "goat-bot-cache-"));
  const filename = NodePath.join(directory, "client.sqlite");
  fixture.credentials.clear();
  fixture.secureItems.clear();
  fixture.appState.currentState = "active";
  fixture.width = 400;
  let failDeletes = false;
  let failMarkers = false;
  let failAccountRead = false;
  let failReceipt = false;
  let beforeInsert: (() => Promise<void>) | undefined;
  let didFailDelete = Promise.withResolvers<void>();
  let nextSweep: PromiseWithResolvers<void> | undefined;
  let readTime = now;
  const clock = vi.spyOn(Date, "now").mockImplementation(() => readTime);
  const run = <A, E>(effect: Effect.Effect<A, E, MobileDatabase>) =>
    fixture.runDatabase(effect) as Promise<A>;

  function inspect() {
    using sqlite = new NodeSqlite.DatabaseSync(filename);
    return sqlite.prepare("SELECT cache_key, payload FROM client_cache ORDER BY cache_key").all();
  }

  function open(session = mobileCloudSession) {
    fixture.open.mockImplementation(async () => {
      const sqlite = new NodeSqlite.DatabaseSync(filename);
      if (!sqlite.prepare("PRAGMA user_version").get()?.user_version)
        sqlite.exec("PRAGMA user_version = 1");
      const native = {
        execAsync: async (sql: string) => sqlite.exec(sql),
        runAsync: async (sql: string, ...args: (string | number)[]) => {
          if (beforeInsert && /INSERT INTO client_cache/.test(sql) && String(args[2]).startsWith("goat-bot-summary:bots:"))
            await beforeInsert();
          if (failReceipt && args[3] === 3 && /INSERT INTO client_cache/.test(sql))
            throw new Error("receipt failed");
          if (
            failMarkers &&
            (args[2] === "goat-bot-summary-purge" || args[2] === botSummaryGlobalPurgeKey) &&
            /INSERT INTO client_cache/.test(sql)
          )
            throw new Error("SQLite purge marker write failed");
          if (failDeletes && /DELETE FROM client_cache/.test(sql)) {
            didFailDelete.resolve();
            throw new Error("SQLite delete failed");
          }
          const result = sqlite.prepare(sql).run(...args);
          if (sql.includes("WITH pending_purges")) {
            nextSweep?.resolve();
            nextSweep = undefined;
          }
          return result;
        },
        getFirstAsync: async (sql: string, ...args: (string | number)[]) => {
          if (failAccountRead && args.includes(botSummaryCloudAccountKey))
            throw new Error("SQLite account read failed");
          return sqlite.prepare(sql).get(...args) ?? null;
        },
        getAllAsync: async (sql: string, ...args: (string | number)[]) =>
          sqlite.prepare(sql).all(...args),
        withExclusiveTransactionAsync: async (op: (db: unknown) => Promise<void>) => {
          await op(native);
        },
        closeAsync: async () => sqlite.close(),
      };
      return native;
    });
    // oxlint-disable-next-line goat/no-manual-effect-runtime-in-tests -- React calls the Promise bridge and each simulated launch owns its SQLite scope.
    const database = ManagedRuntime.make(layer);
    fixture.runDatabase.mockImplementation(database.runPromise);
    const registry = AtomRegistry.make();
    fixture.registry = registry;
    const persistence = createMobileKeptSummaryPersistence();
    const uninstall = installKeptSummaryPersistence(registry, persistence, { session, phoneKeyRef: MOBILE_CLOUD_NOISE_KEY });
    const profile = new BearerConnectionProfile({
      environmentId: env,
      connectionId: "lan",
      label: "Studio",
      httpBaseUrl: "http://studio.test:3773/",
      wsBaseUrl: "ws://studio.test:3773/",
    });
    registry.set(
      environmentCatalog.catalogValueAtom as never,
      {
        isReady: true,
        entries: new Map([
          [
            env,
            {
              enabled: true,
              target: new BearerConnectionTarget({
                environmentId: env,
                connectionId: "lan",
                label: "Studio",
              }),
              profile: Option.some(profile),
            },
          ],
        ]),
      } as never,
    );
    function pair(token: string) {
      fixture.credentials.set("lan", new BearerConnectionCredential({ token }));
      registry.set(
        environmentSession.preparedConnectionValueAtom(env) as never,
        Option.some({ httpAuthorization: { _tag: "Bearer", token } }) as never,
      );
    }
    async function save(name: string, readAt = now, photo: Pick<BotProfile, "avatarImageUrl" | "avatarCrop"> = {}) {
      const [scope] = await persistence.scopes(registry, env, true);
      if (scope === undefined) throw new Error("Expected an authorized pairing.");
      await persistence.store.keep(persistence.store.lease(env), "bots", scope, readAt, {
        bots: [{ ...bot, name, ...photo }],
      });
    }
    async function saveAsk() {
      const [scope] = await persistence.scopes(registry, env, true);
      if (scope === undefined) throw new Error("Expected an authorized pairing.");
      await persistence.store.keep(persistence.store.lease(env), "asks", scope, now, asks);
    }
    async function restore() {
      const lease = persistence.store.lease(env);
      const scopes = await persistence.scopes(registry, env, false);
      return persistence.store.restore(lease, "bots", scopes, readTime);
    }
    return {
      registry,
      persistence,
      pair,
      save,
      saveAsk,
      restore,
      activeScope: () => registry.get(persistence.pairingAtom(env)),
      liveScopes: () => persistence.scopes(registry, env, true),
      purge: persistence.store.purge,
      async [Symbol.asyncDispose]() {
        uninstall();
        registry.dispose();
        await database.dispose();
      },
    };
  }
  return {
    open,
    inspect,
    run,
    advance: (time: number) => {
      readTime = time;
    },
    failDelete() {
      failDeletes = true;
      didFailDelete = Promise.withResolvers<void>();
      return didFailDelete.promise;
    },
    allowDelete: () => {
      failDeletes = false;
    },
    holdInsert: (before: () => Promise<void>) => { beforeInsert = before; },
    failReceipt: () => { failReceipt = true; },
    failMarkers: () => {
      failMarkers = true;
    },
    failAccountRead: (fail: boolean) => {
      failAccountRead = fail;
    },
    onNextSweep: () => {
      nextSweep = Promise.withResolvers<void>();
      return nextSweep.promise;
    },
    [Symbol.dispose]() {
      clock.mockRestore();
      NodeFS.rmSync(directory, { recursive: true, force: true });
    },
  };
}

type ClerkListener = Parameters<Parameters<typeof cloudAccountService.attach>[0]["addListener"]>[0];
function observeClerk(accountId: string | null) {
  const attach = cloudAccountService.attach({
    addListener: (listener: ClerkListener) => {
      // Clerk includes the client its API returned; an id-less one means it was unreachable.
      const client = { id: "client_test" };
      listener(
        (accountId === null
          ? { client, user: null, session: null }
          : {
              client,
              user: { id: accountId },
              session: { status: "active" },
            }) as Parameters<ClerkListener>[0],
      );
      return () => {};
    },
    session: null,
  } as Parameters<typeof cloudAccountService.attach>[0]);
  return { [Symbol.dispose]: attach };
}

function waitForOfflineRoster(container: HTMLElement) {
  const rendered = Promise.withResolvers<void>();
  const check = () => {
    if (container.textContent?.includes("Scout") && container.textContent.includes("Needs you · 1"))
      rendered.resolve();
  };
  const observer = new MutationObserver(check);
  observer.observe(container, { childList: true, subtree: true, characterData: true });
  check();
  return { rendered: rendered.promise, [Symbol.dispose]: () => observer.disconnect() };
}

it.each([
  ["compact Home", 400],
  ["the split sidebar", 1200],
] as const)(
  "opens the offline roster in %s with Bots saved and no saved bot ref or server config",
  async (_surface, width) => {
    using device = phone();
    {
      await using app = device.open();
      app.pair("token-a");
      await app.save("Scout");
      await app.saveAsk();
      expect(JSON.stringify(device.inspect())).not.toMatch(/Private question|private-request/);
    }
    await using app = device.open();
    fixture.width = width;
    vi.stubGlobal("IS_REACT_ACT_ENVIRONMENT", true);
    const container = document.createElement("div");
    const root = createRoot(container);
    using roster = waitForOfflineRoster(container);
    try {
      await act(async () =>
        root.render(
          <RegistryContext value={app.registry}>
            <AdaptiveWorkspaceLayout pathname="/" workspaceRouteKey={undefined}>
              <HomeRouteScreen />
            </AdaptiveWorkspaceLayout>
          </RegistryContext>,
        ),
      );
      await roster.rendered;
      expect(container.textContent).toContain("As of");
      expect(container.textContent).not.toContain("Threads view");
      expect(container.textContent).not.toContain("Threads sidebar");
    } finally {
      await act(async () => root.unmount());
      vi.unstubAllGlobals();
    }
  },
);

it("keeps independently authorized pairings and refuses a different or missing credential", async () => {
  using device = phone();
  {
    await using app = device.open();
    app.pair("token-a");
    await app.save("Scout A");
    app.pair("token-b");
    await app.save("Scout B", now + 1);
  }
  await using app = device.open();
  app.pair("token-c");
  expect(await app.restore()).toBeNull();
  fixture.credentials.clear();
  expect(await app.restore()).toBeNull();
  app.pair("token-a");
  expect((await app.restore())?.data[0]?.name).toBe("Scout A");
  app.pair("token-b");
  expect((await app.restore())?.data[0]?.name).toBe("Scout B");
  expect(JSON.stringify(device.inspect())).not.toMatch(
    /token-[abc]|Private instructions|private-thread/,
  );
});

it("finishes only the original draft proof after a Pen refusal without admitting display reads", async () => {
  using device = phone();
  await using app = device.open();
  const { registry, persistence } = app;
  const machine = {
    nodeId: "a".repeat(26), noisePub: "fixture-public", phoneKeyRef: "goat.pen.key.fixture",
    environmentId: env, label: "Studio", relays: [], pairedAt: now,
  };
  const target = penMachineTarget(machine, env, machine.label);
  await penMachineRecords(secureStore).set(machine.nodeId, JSON.stringify(machine));
  fixture.secureItems.set(machine.phoneKeyRef, "fixture-private");
  registry.set(environmentCatalog.catalogValueAtom as never, {
    isReady: true, entries: new Map([[env, { enabled: true, target, profile: Option.none() }]]),
  } as never);
  const prepared = environmentSession.preparedConnectionValueAtom(env);
  const connect = () => registry.set(prepared as never, Option.some({ target, httpAuthorization: null }) as never);
  connect();
  resetHotShellStoreForTests();
  const stop = installDisplayCache(registry, persistence, connectionRefusedAtom);
  const gate = Promise.withResolvers<string | null>();
  const read = vi.spyOn(nativeSecretStore, "getItemAsync");
  try {
    const store = displayStore!;
    const original = await store.scopes(env, true);
    expect(original).toHaveLength(1);
    read.mockClear().mockReturnValueOnce(gate.promise);
    const pending = store.initialDraftIdentity!(env);
    expect(read).toHaveBeenCalledExactlyOnceWith(machine.phoneKeyRef);
    const display = store.scopes(env, true);
    refuseConnection(registry, env, "temporary");
    registry.set(prepared as never, Option.none() as never);
    gate.resolve("fixture-private");
    expect(await pending).toBe(original[0]);
    expect(await display).toEqual([]);
    expect(await store.scopes(env, true)).toEqual([]);
    expect(await store.initialDraftIdentity!(env)).toBeNull();
    registry.set(connectionRefusedAtom(env), false);
    expect(await store.initialDraftIdentity!(env)).toBeNull();
    connect();
    expect(await store.scopes(env, true)).toEqual(original);
    const rotation = Promise.withResolvers<string | null>();
    read.mockReturnValueOnce(rotation.promise);
    const beforeRotation = store.initialDraftIdentity!(env);
    refuseConnection(registry, env, "temporary");
    await nativeSecretStore.setItemAsync(machine.phoneKeyRef, "replacement");
    registry.set(connectionRefusedAtom(env), false);
    rotation.resolve("fixture-private");
    const replacement = await store.scopes(env, true);
    expect(replacement).toHaveLength(1);
    expect(await beforeRotation).not.toBe(replacement[0]);
    expect(replacement).not.toEqual(original);
    const switchAccount = Promise.withResolvers<string | null>();
    read.mockReturnValueOnce(switchAccount.promise);
    const beforeSwitch = store.initialDraftIdentity!(env);
    await persistence.observeAccount("next-account");
    switchAccount.resolve("replacement");
    expect(await beforeSwitch).toBeNull();
  } finally {
    gate.resolve(null);
    read.mockRestore();
    stop();
    resetHotShellStoreForTests();
  }
});

it("persists a Pen roster without HTTP auth and fences key rotation, refusal and removal", async () => {
  using device = phone();
  const records = penMachineRecords(secureStore);
  const machine = {
    nodeId: "a".repeat(26), noisePub: "fixture-public", phoneKeyRef: "goat.pen.key.fixture",
    environmentId: env, label: "Studio", relays: [], pairedAt: now,
  };
  const target = penMachineTarget(machine, env, machine.label);
  const catalog = { isReady: true, entries: new Map([[env, { enabled: true, target, profile: Option.none() }]]) };
  await records.set(machine.nodeId, JSON.stringify(machine));
  fixture.secureItems.set(machine.phoneKeyRef, "fixture-private");
  {
    await using app = device.open();
    app.registry.set(environmentCatalog.catalogValueAtom as never, catalog as never);
    app.registry.set(environmentSession.preparedConnectionValueAtom(env) as never,
      Option.some({ target, httpAuthorization: null }) as never);
    await app.save("Pen Scout");
    await app.saveAsk();
    expect(keptRows(device)).toHaveLength(2);
    expect(JSON.stringify(keptRows(device))).not.toMatch(/fixture|Private|private-thread/);
  }
  await using app = device.open();
  app.registry.set(environmentCatalog.catalogValueAtom as never, catalog as never);
  expect((await app.restore())?.data[0]?.name).toBe("Pen Scout");
  // The cold reader and the live route use the same verified Pen scope through serverConfig.
  const screen = document.createElement("div");
  const root = createRoot(screen);
  function Roster() {
    const summary = useKeptBotSummary(env, true, true);
    return <span>{summary?.bots?.data[0]?.name} {summary?.asks?.data.total}</span>;
  }
  try {
    await act(async () => root.render(
      <RegistryContext value={app.registry}><Roster /></RegistryContext>,
    ));
    await vi.waitFor(() => expect(screen.textContent).toBe("Pen Scout 1"));
    await act(async () => {
      app.registry.set(environmentSession.preparedConnectionValueAtom(env) as never,
        Option.some({ target, httpAuthorization: null }) as never);
      app.registry.set(environmentPresentations.presentationsAtom as never,
        new Map([[env, { connection: { phase: "connected" }, serverConfig: null }]]) as never);
    });
    expect(screen.textContent).toBe("Pen Scout 1");
    expect(await app.liveScopes()).toEqual([(await app.restore())?.scope]);
  } finally {
    await act(async () => root.unmount());
  }
  fixture.secureItems.delete(machine.phoneKeyRef);
  expect(await app.restore()).toBeNull();
  fixture.secureItems.set(machine.phoneKeyRef, "rotated");
  expect(await app.restore()).toBeNull();
  fixture.secureItems.set(machine.phoneKeyRef, "fixture-private");
  await records.set(machine.nodeId, JSON.stringify({ ...machine, refusedAt: now }));
  expect(await app.restore()).toBeNull();
  await records.remove(machine.nodeId);
  expect(await app.restore()).toBeNull();
});

it("keeps a verified account Pen alternative across a direct-address refresh and hides a changed peer", async () => {
  using device = phone();
  await using app = device.open();
  const machine = {
    nodeId: "a".repeat(26), noisePub: "fixture-public", phoneKeyRef: MOBILE_CLOUD_NOISE_KEY,
    environmentId: env, label: "Studio", relays: [], pairedAt: now,
  };
  await penMachineRecords(secureStore).set(machine.nodeId, JSON.stringify(machine));
  fixture.secureItems.set(machine.phoneKeyRef, "fixture-private");
  const primary = app.registry.get(environmentCatalog.catalogValueAtom).entries.get(env);
  const update = (peer: typeof machine & { direct?: string[] }) => {
    const target = penMachineTarget(peer, env, peer.label);
    const entry = { ...primary, alternateRoutes: [{ target, profile: Option.none() }] };
    app.registry.set(environmentCatalog.catalogValueAtom as never, {
      isReady: true, entries: new Map([[env, entry]]),
    } as never);
    app.registry.set(environmentSession.preparedConnectionValueAtom(env) as never,
      Option.some({ target, httpAuthorization: null }) as never);
  };
  update(machine);
  await app.save("Cloud Scout");
  const root = createRoot(document.createElement("div"));
  const commits: Array<string | undefined> = [];
  const painted = Promise.withResolvers<void>();
  function Probe() {
    const name = useKeptBotSummary(env, true, true)?.bots?.data[0]?.name;
    useLayoutEffect(() => {
      commits.push(name);
      if (name) painted.resolve();
    });
    return null;
  }
  try {
    await act(async () => root.render(<RegistryContext value={app.registry}><Probe /></RegistryContext>));
    await painted.promise;
    const first = commits.length;
    await act(async () => update({ ...machine, label: "Office", direct: ["192.0.2.5:3773"] }));
    expect(commits.slice(first)).toContain("Cloud Scout");
    expect(commits.slice(first)).not.toContain(undefined);
    await act(async () => update({ ...machine, noisePub: "changed" }));
    expect(commits.at(-1)).toBeUndefined();
  } finally {
    await act(async () => root.unmount());
  }
});

it.each(
  ["sign-out", "revoked", "switched", "alternate", "rotation", "deletion", "refusal", "removed"]
    .flatMap(change => [false, true].map(alreadyRefused => ({ change, alreadyRefused }))),
)("clears account-approved Pen rows on $change (already refused $alreadyRefused)", async ({ change, alreadyRefused }) => {
  using device = phone();
  const session = createMobileCloudSessionController();
  const nodeId = "a".repeat(26);
  const machine = {
    nodeId, noisePub: "fixture-public", phoneKeyRef: MOBILE_CLOUD_NOISE_KEY,
    environmentId: env, label: "Studio", relays: [], pairedAt: now,
  };
  const target = penMachineTarget(machine, env, machine.label);
  const account = {
    accountId: "first", email: "fixture@example.invalid", provider: "google" as const,
    members: [{ nodeId, name: machine.label, noisePub: machine.noisePub, relays: [] }],
  };
  await session.applySignedInPayload(account);
  await using app = device.open(session);
  setReadRefresher(app.registry, () => {});
  await penMachineRecords(secureStore).set(nodeId, JSON.stringify(machine));
  fixture.secureItems.set(machine.phoneKeyRef, "fixture-private");
  const pen = { target, profile: Option.none() };
  const primary = app.registry.get(environmentCatalog.catalogValueAtom).entries.get(env);
  const entry = change === "alternate" ? { ...primary, alternateRoutes: [pen] } : { enabled: true, ...pen };
  app.registry.set(environmentCatalog.catalogValueAtom as never, {
    entries: new Map([[env, entry]]), isReady: true,
  } as never);
  app.registry.set(environmentSession.preparedConnectionValueAtom(env) as never,
    Option.some({ target, httpAuthorization: null }) as never);
  await app.save("Account Scout");
  expect(keptRows(device)).toHaveLength(1);
  app.registry.set(keptAtom("bots", env), { bots: [bot] });
  expect(app.registry.get(connectionRefusedAtom(env))).toBe(false);
  // The refusal flag can already be true when the key or account is removed.
  // A second true write will not notify its subscribers.
  if (alreadyRefused) refuseConnection(app.registry, env, "temporary");
  const retired: string[] = [];
  const stopDraft = onDraftBoundary((id, temporary) => {
    if (!temporary && id === env) retired.push(id);
  });
  if (change === "rotation") await nativeSecretStore.setItemAsync(machine.phoneKeyRef, "replacement");
  else if (change === "deletion") await nativeSecretStore.deleteItemAsync(machine.phoneKeyRef);
  else if (change === "refusal")
    await penMachineRecords(secureStore).set(nodeId, JSON.stringify({ ...machine, refusedAt: now }));
  else if (change === "removed") await penMachineRecords(secureStore).remove(nodeId);
  else if (change === "sign-out") await session.signOut();
  else if (change === "revoked" || change === "alternate") await session.markMachineRevoked(nodeId, now);
  else await session.applySignedInPayload({ ...account, accountId: "second" });
  stopDraft();
  expect(retired).toContain(env);
  expect(app.registry.get(connectionRefusedAtom(env))).toBe(true);
  expect(app.registry.get(keptAtom("bots", env))).toBeNull();
  await vi.waitFor(() => expect(keptRows(device)).toHaveLength(0));
});

it("rejects an in-flight live scope when the same computer changes its prepared pairing", async () => {
  using device = phone();
  await using app = device.open();
  app.pair("token-a");
  await app.save("Scout");
  expect(app.activeScope()).toBe((await app.restore())?.scope);
  const pending = app.liveScopes();
  app.pair("token-b");
  expect(await pending).toEqual([]);
  expect(await app.liveScopes()).toEqual([app.activeScope()]);
  expect(await app.restore()).toBeNull();
});

it("does not restore the refused pairing on relaunch after SQLite failed to delete its summary", async () => {
  using device = phone();
  using _warning = vi.spyOn(console, "warn").mockImplementation(() => {});
  {
    await using app = device.open();
    app.pair("token-a");
    await app.save("Scout");
    const failed = device.failDelete();
    refuseConnection(app.registry, env);
    await failed;
  }
  await using app = device.open();
  await expect(app.restore()).rejects.toThrow("sweep-bot-summary-cache");
  device.allowDelete();
  expect(await app.restore()).toBeNull();
  expect(
    device.inspect().some((row) => String(row.cache_key).startsWith("goat-bot-summary:")),
  ).toBe(false);
});

it("deletes the refused environment's summaries when SQLite cannot write a purge marker", async () => {
  using device = phone();
  const other = EnvironmentId.make("other");
  let invalidated: boolean;
  {
    await using app = device.open();
    app.pair("token-a");
    await app.save("Scout");
    await app.saveAsk();
    const unrelated = device.inspect()[0];
    if (unrelated === undefined) throw new Error("Expected a saved summary.");
    await device.run(
      Effect.flatMap(MobileDatabase, (db) =>
        Effect.all([
          db.saveCache(other, "shell", String(unrelated.cache_key), 2, String(unrelated.payload)),
          db.saveCache(env, "shell", "meta", 1, "shell"),
        ]),
      ),
    );
    device.failMarkers();
    invalidated = await app.purge(env).then(
      () => true,
      () => false,
    );
  }
  await using app = device.open();
  expect(await app.restore()).toBeNull();
  expect(invalidated).toBe(true);
  expect(device.inspect()).toEqual([
    expect.objectContaining({ cache_key: expect.stringMatching(/^goat-bot-summary:/) }),
    { cache_key: "meta", payload: "shell" },
  ]);
});

it("fences restores across relaunch while both SQLite invalidation writes fail", async () => {
  using device = phone();
  using _warning = vi.spyOn(console, "warn").mockImplementation(() => {});
  {
    await using app = device.open();
    app.pair("token-a");
    await app.save("Scout");
    device.failMarkers();
    void device.failDelete();
    await expect(app.purge(env)).rejects.toThrow("delete-bot-summary-cache");
    await expect(app.restore()).rejects.toThrow("delete-bot-summary-cache");
  }
  {
    await using app = device.open();
    await expect(app.restore()).rejects.toThrow("sweep-bot-summary-cache");
    device.allowDelete();
    expect(await app.restore()).toBeNull();
    app.pair("token-a");
    await app.save("Scout after a fresh read");
  }
  await using app = device.open();
  expect((await app.restore())?.data[0]?.name).toBe("Scout after a fresh read");
});

it("purges kept summaries on the first signed-out Clerk observation after relaunch", async () => {
  using device = phone();
  {
    await using app = device.open();
    const active = Promise.withResolvers<void>();
    using _subscription = {
      [Symbol.dispose]: app.registry.subscribe(managedRelaySessionAtom, (session) => {
        if (session?.accountId === "account-a") active.resolve();
      }),
    };
    using _clerk = observeClerk("account-a");
    await active.promise;
    await device.run(Effect.flatMap(MobileDatabase, (db) => db.clearAllCaches));
    app.pair("token-a");
    await app.save("Scout");
  }
  await using app = device.open();
  expect(await app.restore()).toBeNull();
  using _clerk = observeClerk(null);
  expect(await app.restore()).toBeNull();
  expect(
    device.inspect().some((row) => String(row.cache_key).startsWith("goat-bot-summary:")),
  ).toBe(false);
});

it("discards the previous summary on same-account sign-in after a cold sign-out with failed SQLite reads and writes", async () => {
  using device = phone();
  using _warning = vi.spyOn(console, "warn").mockImplementation(() => {});
  {
    await using app = device.open();
    const active = Promise.withResolvers<void>();
    using _subscription = {
      [Symbol.dispose]: app.registry.subscribe(managedRelaySessionAtom, (session) => {
        if (session?.accountId === "account-a") active.resolve();
      }),
    };
    using _clerk = observeClerk("account-a");
    await active.promise;
    app.pair("token-a");
    await app.save("Scout");
  }
  {
    const swept = device.onNextSweep();
    await using app = device.open();
    await swept;
    device.failAccountRead(true);
    device.failMarkers();
    void device.failDelete();
    using _clerk = observeClerk(null);
    await expect(app.restore()).rejects.toThrow();
    expect(device.inspect().some((row) => String(row.payload).includes("Scout"))).toBe(true);
  }
  device.failAccountRead(false);
  device.allowDelete();
  await using app = device.open();
  const active = Promise.withResolvers<void>();
  using _subscription = {
    [Symbol.dispose]: app.registry.subscribe(managedRelaySessionAtom, (session) => {
      if (session?.accountId === "account-a") active.resolve();
    }),
  };
  using _clerk = observeClerk("account-a");
  await active.promise;
  expect(await app.restore()).toBeNull();
  app.pair("token-a");
  await app.save("Fresh Scout");
  expect((await app.restore())?.data[0]?.name).toBe("Fresh Scout");
});

it("sweeps expired rows at startup and foreground without an eligible pairing or roster, preserving older shell caches", async () => {
  using device = phone();
  const shell = JSON.stringify({ snapshotSequence: 3, capturedAt: new Date(now).toISOString() });
  {
    await using app = device.open();
    app.pair("token-a");
    await app.save("Fresh Scout");
    await device.run(
      Effect.flatMap(MobileDatabase, (db) =>
        Effect.all([
          db.saveCache(env, "shell", "meta", 1, shell),
          db.saveCache(
            env,
            "shell",
            "goat-bot-summary:asks",
            1,
            JSON.stringify({
              kind: "asks",
              scope: "unscoped-draft",
              readAt: now,
              data: { asks: [], total: 0, truncated: false },
            }),
          ),
          db.saveCache(
            env,
            "shell",
            "goat-bot-summary:bots:legacy-scope",
            1,
            JSON.stringify({
              kind: "bots",
              scope: "legacy-scope",
              readAt: now - 7 * day,
              data: [],
            }),
          ),
        ]),
      ),
    );
  }
  fixture.credentials.clear();
  const startupSweep = device.onNextSweep();
  await using _app = device.open();
  await startupSweep;
  expect(device.inspect().map((row) => row.cache_key)).not.toContain(
    "goat-bot-summary:bots:legacy-scope",
  );
  expect(device.inspect()).toHaveLength(2);
  device.advance(now + 7 * day);
  const foregroundSweep = device.onNextSweep();
  for (const state of ["background", "active"]) {
    fixture.appState.currentState = state;
    for (const listener of fixture.appState.listeners) listener(state);
  }
  await foregroundSweep;
  expect(device.inspect()).toEqual([{ cache_key: "meta", payload: shell }]);
  expect(
    await device.run(Effect.flatMap(MobileDatabase, (db) => db.loadCache(env, "shell", "meta"))),
  ).toEqual(Option.some(shell));
});

/**
 * Studio's connection after one Pen dial the bridge refuses with message, as the app makes it: the phone's PenSocket over
 * the native bridge, the client runtime's driver and GOAT 2 session, then the failure as the presentation carries it
 * (client-runtime connection/presentation.ts projectConnectionState: a blocked failure is phase "error").
 */
async function studioRefusedAtDial(message: string) {
  penNative.openSocket
    .mockReset()
    .mockRejectedValue(Object.assign(new Error(message), { code: "ERR_PEN_REFUSED" }));
  const target = new Goat2PenConnectionTarget({
    environmentId: env,
    label: "Studio",
    connectionId: "pen",
    nodeId: "node",
    noisePub: "pub",
    relays: ["wss://relay.example"],
    phoneKeyRef: "ref",
  });
  const failure = await Effect.runPromise(
    Effect.flatMap(ConnectionDriver.make, (driver) =>
      Effect.flip(
        Effect.scoped(
          driver.connect(
            { enabled: true, target, profile: Option.none() } as never,
            () => Effect.void,
          ),
        ),
      ),
    ).pipe(
      // A Pen dial resolves, checks and authorizes nothing of these.
      Effect.provideService(ConnectionResolver.ConnectionResolver, {} as never),
      Effect.provideService(RpcSession.RpcSessionFactory, {} as never),
      Effect.provideService(HttpClient.HttpClient, {} as never),
      Effect.provideService(ClientCapabilities.PrimaryEnvironmentAuth, {} as never),
      Effect.provideService(ClientCapabilities.Goat2PenSocket, {
        open: (dialed) =>
          new PenSocket({ ...dialed, relays: [...dialed.relays], loadNoiseKey: async () => "key" }),
      }),
    ),
  );
  return failure._tag === "ConnectionBlockedError"
    ? {
        phase: "error",
        failure: { kind: "blocked", reason: failure.reason, detail: failure.detail },
      }
    : {
        phase: "reconnecting",
        failure: { kind: "retrying", reason: failure.reason, detail: failure.detail },
      };
}

/** Home with its offline roster, drawn from what this phone kept, in a registry that follows refusals as the app does. */
async function home(app: { registry: AtomRegistry.AtomRegistry }) {
  vi.stubGlobal("IS_REACT_ACT_ENVIRONMENT", true);
  const stop = followKeptPerComputerCatalog(app.registry);
  // This harness stubs the bot-list and asks reads, so a refusal has none to refresh.
  setReadRefresher(app.registry, () => {});
  const container = document.createElement("div");
  const root = createRoot(container);
  await act(async () =>
    root.render(
      <RegistryContext value={app.registry}>
        <AdaptiveWorkspaceLayout pathname="/" workspaceRouteKey={undefined}>
          <HomeRouteScreen />
        </AdaptiveWorkspaceLayout>
      </RegistryContext>,
    ),
  );
  return {
    container,
    connect: (connection: object) =>
      act(async () =>
        app.registry.set(
          environmentPresentations.presentationsAtom as never,
          new Map([[env, { connection, serverConfig: null }]]) as never,
        ),
      ),
    async [Symbol.asyncDispose]() {
      await act(async () => root.unmount());
      stop();
      vi.unstubAllGlobals();
    },
  };
}

const keptRows = (device: ReturnType<typeof phone>) =>
  device.inspect().filter((row) => String(row.cache_key).startsWith("goat-bot-summary:"));

// GOAT 1 #3472/#3473 (P1-01.5): a Pen node of contract v1.8 tells the phone that GOAT on Studio no longer lists it.
// That is GOAT 1's refusal: Home stops showing the Bots and open asks the phone kept from Studio at once, and they stay
// gone after a relaunch with no connection, until Studio accepts the phone again.
it("a machine whose GOAT no longer lists this phone drops its kept Bots at once and after a relaunch offline", async () => {
  using device = phone();
  {
    await using app = device.open();
    app.pair("token-a");
    await app.save("Scout");
    await app.saveAsk();
  }
  {
    await using app = device.open();
    await using screen = await home(app);
    using roster = waitForOfflineRoster(screen.container);
    await roster.rendered;
    await screen.connect(
      await studioRefusedAtDial(
        "ERR_PEN_REFUSED: ERR_PEN_UNLISTED: the node refused this phone (4401): GOAT there no longer lists this phone (it was removed or replaced there)",
      ),
    );
    expect(screen.container.textContent).not.toContain("Scout");
    expect(screen.container.textContent).not.toContain("Needs you · 1");
    await vi.waitFor(() => expect(keptRows(device)).toEqual([]));
  }
  await using app = device.open();
  expect(await app.restore()).toBeNull();
  await using screen = await home(app);
  expect(screen.container.textContent).not.toContain("Scout");
});

// GOAT 1 #3584 (P1-03.4): a plain 4401 (GOAT on Studio not registered with Pen right now, or a node older than v1.8)
// is not a refusal: the phone rechecks, and Home keeps showing what it kept, also after a relaunch.
it("a plain 4401 keeps the Bots Home kept from that machine, also after a relaunch offline", async () => {
  using device = phone();
  {
    await using app = device.open();
    app.pair("token-a");
    await app.save("Scout");
    await app.saveAsk();
  }
  {
    await using app = device.open();
    await using screen = await home(app);
    using roster = waitForOfflineRoster(screen.container);
    await roster.rendered;
    await screen.connect(
      await studioRefusedAtDial(
        "ERR_PEN_REFUSED: the node refused this phone (4401): this phone is not listed",
      ),
    );
    expect(screen.container.textContent).toContain("Scout");
  }
  expect(keptRows(device)).not.toEqual([]);
  await using app = device.open();
  await using screen = await home(app);
  using roster = waitForOfflineRoster(screen.container);
  await roster.rendered;
});

it("verifies a Pen pairing's keychain records in one parallel wave rather than three serial reads", async () => {
  const SecureStore = await import("expo-secure-store");
  using device = phone();
  const records = penMachineRecords(secureStore);
  const machine = {
    nodeId: "a".repeat(26),
    noisePub: "fixture-public",
    phoneKeyRef: "goat.pen.key.parallel",
    label: "Studio Parallel",
    relays: ["wss://relay.example"],
    pairedAt: now,
    environmentId: env,
  };
  const target = penMachineTarget(machine, env, machine.label);
  const catalog = { isReady: true, entries: new Map([[env, { enabled: true, target, profile: Option.none() }]]) };
  await records.set(machine.nodeId, JSON.stringify(machine));
  fixture.secureItems.set(machine.phoneKeyRef, "fixture-private-key");
  await using app = device.open();
  app.registry.set(environmentCatalog.catalogValueAtom as never, catalog as never);

  let inFlight = 0;
  let maxConcurrent = 0;
  const spy = vi.spyOn(SecureStore, "getItemAsync").mockImplementation(async (key: string) => {
    inFlight += 1;
    maxConcurrent = Math.max(maxConcurrent, inFlight);
    await Promise.resolve();
    inFlight -= 1;
    return fixture.secureItems.get(key) ?? null;
  });
  try {
    const scopes = await app.persistence.scopes(app.registry, env, false);
    expect(scopes).toHaveLength(1);
    expect(maxConcurrent).toBeGreaterThanOrEqual(3);
  } finally {
    spy.mockRestore();
  }
});

it("restores the latest safe profile after an edit, never a stale photo or private fields", async () => {
  using device = phone();
  const path = "/api/bots/avatars/av_0123456789abcdef0123456789abcdef.png";
  {
    await using app = device.open();
    app.pair("token-a");
    await app.save("Before");
    expect((await app.restore())?.data[0]?.name).toBe("Before");
    await app.save("After", now + 2, { avatarImageUrl: path, avatarCrop: "square" });
    await app.save("Late", now + 1);
  }
  await using app = device.open();
  app.pair("token-a");
  expect((await app.restore())?.data[0]).toMatchObject({
    name: "After", avatarImageUrl: path, avatarCrop: "square",
  });
  expect(JSON.stringify(device.inspect())).not.toMatch(/Private instructions|private-thread/);
  await app.save("Removed", now + 3, { avatarImageUrl: null });
  expect((await app.restore())?.data[0]).not.toHaveProperty("avatarImageUrl");
  for (const unsafe of ["file:///private/test", "data:image/png;base64,AAAA", path + "?token=secret"]) {
    await app.save("Unsafe", now + 4, { avatarImageUrl: unsafe, avatarCrop: "square" });
    expect(JSON.stringify(device.inspect())).not.toContain(unsafe);
    expect((await app.restore())?.data[0]).not.toHaveProperty("avatarCrop");
  }
});


function linkedRoster() {
  const rows = new Map<string, { seq: number; payload: string }>();
  const native: conversation.ConversationCacheNative = {
    start: async () => undefined,
    saveBaseline: vi.fn(async (key: string, seq: number, payload: string) => {
      rows.set(key, { seq, payload });
      return { status: "saved" as const };
    }),
    loadBaseline: vi.fn(async (key: string) => rows.get(key) ?? null),
    listScopes: vi.fn(async () => [...rows.keys()]),
    removeScopes: vi.fn(async (keys: readonly string[]) => { for (const key of keys) rows.delete(key); }),
    clear: async () => rows.clear(),
  };
  const resolve = vi.spyOn(conversation, "resolveConversationCacheNative").mockResolvedValue(native);
  const durable = vi.spyOn(hotShell, "isDurableHotShellStorageAvailable").mockReturnValue(true);
  const key = NodeCrypto.randomBytes(32);
  const seal = vi.fn(async (value: string) => {
    const iv = NodeCrypto.randomBytes(12);
    const cipher = NodeCrypto.createCipheriv("aes-256-gcm", key, iv);
    const body = Buffer.concat([cipher.update(value, "utf8"), cipher.final()]);
    return Buffer.concat([iv, cipher.getAuthTag(), body]).toString("base64");
  });
  const open = vi.fn(async (raw: string) => {
    const bytes = Buffer.from(raw, "base64");
    const cipher = NodeCrypto.createDecipheriv("aes-256-gcm", key, bytes.subarray(0, 12));
    cipher.setAuthTag(bytes.subarray(12, 28));
    return Buffer.concat([cipher.update(bytes.subarray(28)), cipher.final()]).toString();
  });
  const stop = installDisplayStore({
    kv: hotShell.createMemoryKvBackend(), now: () => Date.now(), seal, open,
    scopes: async () => { throw new Error("Unexpected second credential wave"); },
  });
  return { native, rows, seal, open, durable, resolve, [Symbol.dispose]() {
    stop();
    durable.mockRestore();
    resolve.mockRestore();
  } };
}

it("publishes one sealed roster through Rust and never restores an orphan", async () => {
  using device = phone();
  using linked = linkedRoster();
  const path = "/api/bots/avatars/av_0123456789abcdef0123456789abcdef.png";
  {
    await using app = device.open();
    app.pair("first");
    await app.save("Atlas", now, { avatarImageUrl: path, avatarCrop: "square" });
    expect(linked.rows.size).toBe(1);
    expect(JSON.stringify([...linked.rows])).not.toMatch(/Atlas|avatars|private-thread|first/);
    expect(JSON.stringify(device.inspect())).not.toMatch(/Atlas|avatars|private-thread|first/);
    expect(linked.seal.mock.calls[0]?.[0]).not.toMatch(/Private instructions|private-thread/);
  }
  await using app = device.open();
  app.pair("first");
  expect((await app.restore())?.data[0]).toMatchObject({ name: "Atlas", avatarImageUrl: path, avatarCrop: "square" });
  expect(linked.native.loadBaseline).toHaveBeenCalledTimes(1);
  await device.run(Effect.flatMap(MobileDatabase, db => db.deleteBotSummaryCache(env)));
  expect(await app.restore()).toBeNull();
});

it("keeps a scoped purge marker through LRU when the secure marker is missing", async () => {
  using device = phone();
  {
    await using app = device.open();
    app.pair("first");
    await app.save("Before");
    await device.run(Effect.flatMap(MobileDatabase, db =>
      db.saveCache(env, "shell", "goat-bot-summary-purge", 1, "null").pipe(
        Effect.andThen(db.pruneLruCache!({ maxBytes: 0, maxThreads: 0 })),
      )));
  }
  await using app = device.open();
  app.pair("first");
  expect(await app.restore()).toBeNull();
});

it("retires a same-key Pen pairing on a new pairedAt, preserving label changes", async () => {
  using device = phone();
  await using app = device.open();
  const records = penMachineRecords(secureStore);
  const machine = {
    nodeId: "a".repeat(26), noisePub: "fixture", phoneKeyRef: "goat.pen.key.same",
    label: "Studio", relays: [], pairedAt: now, environmentId: env,
  };
  await records.set(machine.nodeId, JSON.stringify(machine));
  fixture.secureItems.set(machine.phoneKeyRef, "fixture");
  const target = penMachineTarget(machine, env, machine.label);
  app.registry.set(environmentCatalog.catalogValueAtom as never, {
    isReady: true, entries: new Map([[env, { enabled: true, target, profile: Option.none() }]]),
  } as never);
  app.registry.set(environmentSession.preparedConnectionValueAtom(env) as never,
    Option.some({ target, httpAuthorization: null }) as never);
  await app.save("Old");
  const lease = app.persistence.store.lease(env);
  await records.set(machine.nodeId, JSON.stringify({ ...machine, label: "Office" }));
  expect(app.persistence.store.isCurrent(lease)).toBe(true);
  await records.set(machine.nodeId, JSON.stringify({ ...machine, pairedAt: now + 1 }));
  expect(app.persistence.store.isCurrent(lease)).toBe(false);
  await app.persistence.store.maintain(now);
  expect(keptRows(device)).toEqual([]);
});

it.each(["seal", "receipt", "deferred"] as const)("retires the old photo on %s failure across restart", async (failure) => {
  using device = phone();
  using linked = linkedRoster();
  {
    await using app = device.open();
    app.pair("first");
    await app.save("Old photo", now, { avatarImageUrl: "/api/bots/avatars/av_0123456789abcdef0123456789abcdef.png" });
    if (failure === "seal") linked.seal.mockRejectedValueOnce(new Error("locked"));
    if (failure === "receipt") device.failReceipt();
    if (failure === "deferred")
      vi.mocked(linked.native.saveBaseline).mockResolvedValueOnce({ status: "deferred", reason: "paused" });
    await expect(app.save("Removed", now, { avatarImageUrl: null })).rejects.toThrow();
  }
  await using app = device.open();
  app.pair("first");
  expect(await app.restore()).toBeNull();
  expect(linked.rows.size).toBe(0);
});

it("preserves old SQLite rows until live replacement and honors an older client's later answer", async () => {
  using device = phone();
  using linked = linkedRoster();
  linked.resolve.mockResolvedValueOnce(null);
  {
    await using old = device.open();
    old.pair("first");
    await old.save("Legacy");
    expect(linked.rows.size).toBe(0);
  }
  {
    await using app = device.open();
    app.pair("first");
    expect((await app.restore())?.data[0]?.name).toBe("Legacy");
    await app.save("Current");
    expect(linked.rows.size).toBe(1);
  }
  linked.resolve.mockResolvedValueOnce({ ...linked.native, listScopes: undefined } as unknown as conversation.ConversationCacheNative);
  {
    await using old = device.open();
    old.pair("first");
    expect(await old.restore()).toBeNull();
    await old.save("Replacement");
  }
  await using app = device.open();
  app.pair("first");
  expect((await app.restore())?.data[0]?.name).toBe("Replacement");
  await app.persistence.store.pruneRosters();
  expect(linked.rows.size).toBe(0);
});

it("denies missing, substituted or expired native rows and an unavailable durable fence", async () => {
  using device = phone();
  using linked = linkedRoster();
  await using app = device.open();
  app.pair("first");
  await app.save("First");
  const original = [...linked.rows.values()][0]!;
  app.pair("second");
  await app.save("Second");
  const [key, row] = [...linked.rows.entries()][1]!;
  linked.rows.delete(key);
  expect(await app.restore()).toBeNull();
  linked.rows.set(key, original);
  expect(await app.restore()).toBeNull();
  linked.rows.set(key, row);
  linked.durable.mockReturnValue(false);
  expect(await app.restore()).toBeNull();
  linked.durable.mockReturnValue(true);
  linked.open.mockRejectedValueOnce(new Error("key unavailable"));
  await expect(app.restore()).rejects.toThrow("key unavailable");
  expect((await app.restore())?.data[0]?.name).toBe("Second");
  device.advance(now - 1);
  expect(await app.restore()).toBeNull();
  device.advance(now + 7 * day);
  expect(await app.restore()).toBeNull();
  await app.persistence.store.maintain(now + 7 * day);
  await app.persistence.store.pruneRosters();
  expect(linked.rows.size).toBe(0);
});

it("invalidates held proof and racing save on a hard wipe, including after restart", async () => {
  using device = phone();
  using linked = linkedRoster();
  {
    await using app = device.open();
    app.pair("first");
    const lease = app.persistence.store.lease(env);
    const [scope] = await app.liveScopes();
    clearDisplayData(env);
    await app.persistence.store.keep(lease, "bots", scope!, now, { bots: [bot] });
    expect(linked.rows.size).toBe(0);
    expect(keptRows(device)).toEqual([]);
    const started = Promise.withResolvers<void>();
    const release = Promise.withResolvers<void>();
    vi.mocked(linked.native.saveBaseline).mockImplementationOnce(async (key, seq, payload) => {
      started.resolve();
      await release.promise;
      linked.rows.set(key, { seq, payload });
      return { status: "saved" };
    });
    const saving = app.save("Racing");
    await started.promise;
    const purging = app.purge(env);
    release.resolve();
    await Promise.all([saving, purging]);
    expect(linked.rows.size).toBe(0);
  }
  await using app = device.open();
  app.pair("first");
  expect(await app.restore()).toBeNull();
});

it("reads one sealed roster alongside marker probes and waits for both grants before opening", async () => {
  using device = phone();
  using linked = linkedRoster();
  await using app = device.open();
  app.pair("first");
  await app.save("Atlas");
  const scopes = await app.liveScopes();
  const started = Promise.withResolvers<void>();
  const grant = Promise.withResolvers<string | null>();
  using markers = vi.spyOn(secureStore, "getItem").mockImplementation(() => grant.promise);
  vi.mocked(linked.native.loadBaseline).mockImplementationOnce(async key => {
    started.resolve();
    return linked.rows.get(key) ?? null;
  });
  const store = app.persistence.store;
  const restore = store.restorePair(store.lease(env), scopes, now);
  await started.promise;
  expect(markers).toHaveBeenCalledTimes(2);
  expect(linked.open).not.toHaveBeenCalled();
  grant.resolve("1");
  expect(await restore).toEqual({ bots: null, asks: null });
  expect(linked.open).not.toHaveBeenCalled();
  expect(linked.rows.size).toBe(0);
});

it("a mounted pair of readers shares one native load and loses display on a waiting Pool owner", async () => {
  using device = phone();
  using linked = linkedRoster();
  await using app = device.open();
  app.pair("first");
  await app.save("Atlas");
  const pool = mobilePoolObserver(env);
  vi.stubGlobal("IS_REACT_ACT_ENVIRONMENT", true);
  const screen = document.createElement("div");
  const root = createRoot(screen);
  const ready = Promise.withResolvers<void>();
  function Reader() {
    const name = useKeptBotSummary(env, true, true)?.bots?.data[0]?.name;
    useLayoutEffect(() => { if (name) ready.resolve(); }, [name]);
    return <span>{name}</span>;
  }
  try {
    await act(async () => root.render(<RegistryContext value={app.registry}><Reader /><Reader /></RegistryContext>));
    await ready.promise;
    expect(screen.textContent).toBe("AtlasAtlas");
    expect(linked.native.loadBaseline).toHaveBeenCalledTimes(1);
    await act(async () => { pool.hello(env); pool.apply(); });
    expect(screen.textContent).toBe("");
    expect(await app.restore()).toBeNull();
  } finally {
    await act(async () => root.unmount());
    vi.unstubAllGlobals();
    pool.close();
    const standalone = mobilePoolObserver(env);
    standalone.hello(env);
    standalone.status({} as Parameters<typeof standalone.status>[0]);
    standalone.apply();
    standalone.close();
  }
});

it("a verified SQL receipt cannot cross a signed-out launch or a fresh key", async () => {
  using device = phone();
  using linked = linkedRoster();
  {
    await using app = device.open();
    const active = Promise.withResolvers<void>();
    using _subscription = {
      [Symbol.dispose]: app.registry.subscribe(managedRelaySessionAtom, (session) => {
        if (session?.accountId === "account-a") active.resolve();
      }),
    };
    using _clerk = observeClerk("account-a");
    await active.promise;
    app.pair("first");
    await app.save("Signed in");
    expect((await app.restore())?.data[0]?.name).toBe("Signed in");
    app.pair("replacement");
    expect(await app.restore()).toBeNull();
  }
  await using app = device.open();
  app.pair("first");
  expect(await app.restore()).toBeNull();
  await app.persistence.observeAccount(null);
  expect(linked.rows.size).toBe(0);
  expect(await app.restore()).toBeNull();
});

it("compares SQL transfer sizes and first verified roster delivery with the linked adapter", async () => {
  using device = phone();
  using linked = linkedRoster();
  const profiles = Array.from({ length: 32 }, (_, index) => ({
    ...bot, name: "Member " + index, botId: BotProfile.fields.botId.make("bot-" + index),
  }));
  async function measure() {
    await using app = device.open();
    app.pair("one");
    const [scope] = await app.liveScopes();
    const store = app.persistence.store;
    await store.keep(store.lease(env), "bots", scope!, now, { bots: profiles });
    const bytes = Buffer.byteLength(String(keptRows(device)[0]?.payload));
    const timings: number[] = [];
    for (let i = 0; i < 23; i++) {
      const start = performance.now();
      const scopes = await app.persistence.scopes(app.registry, env, false);
      let delivered = 0;
      await store.restorePair(store.lease(env), scopes, now, {
        onBots: restored => {
          if (i >= 3) timings.push(performance.now() - start);
          delivered = restored.data.length;
        },
      });
      expect(delivered).toBe(profiles.length);
    }
    return { bytes, medianMs: timings.sort((a, b) => a - b)[10] };
  }
  linked.resolve.mockResolvedValueOnce(null);
  const legacy = await measure();
  const sealed = await measure();
  expect(sealed.bytes).toBeLessThan(legacy.bytes / 10);
  expect(linked.native.loadBaseline).toHaveBeenCalledTimes(23);
  expect(linked.open).toHaveBeenCalledTimes(23);
  console.info("Roster fixture (SQLite, synthetic native bridge)", { legacy, sealed });
});

it("retires the previous roster when a marker probe fails during an empty replacement", async () => {
  using device = phone();
  using linked = linkedRoster();
  {
    await using app = device.open();
    app.pair("first");
    await app.save("Retired");
    const [scope] = await app.liveScopes();
    using _marker = vi.spyOn(secureStore, "getItem").mockRejectedValueOnce(new Error("locked"));
    const store = app.persistence.store;
    await expect(store.keep(store.lease(env), "bots", scope!, now, { bots: [] })).rejects.toThrow("locked");
  }
  await using app = device.open();
  app.pair("first");
  expect(await app.restore()).toBeNull();
  expect(linked.rows.size).toBe(0);
});

it("still deletes the native publication if both marks and SQL deletion fail", async () => {
  using device = phone();
  using linked = linkedRoster();
  {
    await using app = device.open();
    app.pair("first");
    await app.save("Revoked");
    device.failMarkers();
    void device.failDelete();
    using _mark = vi.spyOn(secureStore, "setItem").mockRejectedValue(new Error("locked"));
    await expect(app.purge(env)).rejects.toThrow("delete-bot-summary-cache");
    expect(keptRows(device)).toHaveLength(1);
    expect(linked.rows.size).toBe(0);
    device.allowDelete();
  }
  await using app = device.open();
  app.pair("first");
  expect(await app.restore()).toBeNull();
});

it("drains an admitted legacy write before Settings finishes retiring that environment", async () => {
  using device = phone();
  {
    await using app = device.open();
    app.pair("first");
    let retirement: Promise<void> | undefined;
    const stop = installDisplayCache(app.registry, app.persistence, connectionRefusedAtom, id => {
      retirement = retireResumeCache(id, () =>
        device.run(Effect.flatMap(MobileDatabase, db => db.clearEnvironmentCache(id))));
    });
    using _native = vi.spyOn(conversation, "clearConversationCache").mockResolvedValue(undefined);
    const started = Promise.withResolvers<void>();
    const release = Promise.withResolvers<void>();
    device.holdInsert(async () => { started.resolve(); await release.promise; });
    const saving = app.save("Old");
    try {
      await started.promise;
      await device.run(clearClientCaches({ type: "environment", environmentId: env }));
      expect(retirement).toBeDefined();
    } finally {
      release.resolve();
      await Promise.all([saving, retirement]);
      stop();
    }
  }
  await using app = device.open();
  app.pair("first");
  expect(await app.restore()).toBeNull();
});

it("rejects a delayed older v2 answer after the native module becomes unavailable", async () => {
  using device = phone();
  using linked = linkedRoster();
  {
    await using app = device.open();
    app.pair("first");
    await app.save("New");
  }
  linked.resolve.mockResolvedValueOnce(null);
  {
    await using old = device.open();
    old.pair("first");
    await old.save("Stale", now - 1);
  }
  await using app = device.open();
  app.pair("first");
  expect((await app.restore())?.data[0]?.name).toBe("New");
});

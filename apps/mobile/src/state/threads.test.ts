import {
  EnvironmentRegistry,
  EnvironmentSupervisor,
  AVAILABLE_CONNECTION_STATE,
  PrimaryConnectionTarget,
  type ConnectionCatalogEntry,
  type NetworkStatus,
  type PreparedConnection,
} from "@goat2/client-runtime/connection";
import {
  encodeStoredThreadSnapshot,
  Persistence,
} from "@goat2/client-runtime/platform";
import type { EnvironmentCatalogState } from "@goat2/client-runtime/state/connections";
import {
  ThreadSnapshotLoader,
  type EnvironmentThreadState,
} from "@goat2/client-runtime/state/threads";
import {
  CommandId,
  EnvironmentId,
  MessageId,
  ProjectId,
  ProviderInstanceId,
  ThreadId,
  ORCHESTRATION_V2_WS_METHODS,
  type OrchestrationV2ShellSnapshot,
  type OrchestrationV2ThreadDetailSnapshot,
} from "@goat2/contracts";
import { describe, expect, it } from "@effect/vitest";
import * as Deferred from "effect/Deferred";
import * as Effect from "effect/Effect";
import * as Layer from "effect/Layer";
import * as Option from "effect/Option";
import * as Stream from "effect/Stream";
import * as SubscriptionRef from "effect/SubscriptionRef";
import { AsyncResult, Atom, AtomRegistry } from "effect/reactivity";
import { vi } from "vite-plus/test";

import {
  v2Projection,
  v2ShellSnapshot,
} from "../../../../packages/client-runtime/src/state/orchestrationV2TestFixtures";
import type { WsRpcProtocolClient } from "../../../../packages/client-runtime/src/rpc/protocol";
import type { RpcSession } from "@goat2/client-runtime/rpc/session";
import { threadRouteIsHydrating } from "../features/threads/thread-route-hydration";
import {
  defaultHotShellKvStore,
  HOT_SHELL_SCHEMA_VERSION,
  resetHotShellStoreForTests,
  type HotShellSnapshot,
} from "../persistence/hot-shell-store";
import * as MobileDatabase from "../persistence/mobile-database";
import type { QueuedThreadMessage } from "./thread-outbox-model";

const testRuntime = vi.hoisted(() => ({
  layer: undefined as
    | Layer.Layer<
        | EnvironmentRegistry.EnvironmentRegistry
        | Persistence.EnvironmentCacheStore
        | ThreadSnapshotLoader
      >
    | Layer.Layer<
        | EnvironmentRegistry.EnvironmentRegistry
        | Persistence.EnvironmentCacheStore
        | ThreadSnapshotLoader
        | MobileDatabase.MobileDatabase
      >
    | undefined,
  catalogAtom: undefined as Atom.Writable<EnvironmentCatalogState> | undefined,
  hotShellAtom: undefined as Atom.Writable<HotShellSnapshot | null> | undefined,
}));

vi.mock("../connection/runtime", async () => {
  const { Atom } = await import("effect/reactivity");
  const Layer = await import("effect/Layer");
  return {
    connectionAtomRuntime: Atom.runtime(
      Layer.suspend(() => {
        if (!testRuntime.layer) throw new Error("Test connection layer missing");
        return testRuntime.layer;
      }),
    ),
  };
});
vi.mock("../connection/catalog", async () => {
  const { AsyncResult, Atom } = await import("effect/reactivity");
  return {
    environmentCatalog: {
      get catalogValueAtom() {
        if (!testRuntime.catalogAtom) {
          testRuntime.catalogAtom = Atom.make<EnvironmentCatalogState>({
            isReady: false,
            entries: new Map(),
          });
        }
        return testRuntime.catalogAtom;
      },
      stateAtom: () => Atom.make(AsyncResult.success(AVAILABLE_CONNECTION_STATE)),
    },
  };
});
vi.mock("./shell", async () => {
  const { Atom } = await import("effect/reactivity");
  const DateTime = await import("effect/DateTime");
  const { presentThreadShell } = await import("@goat2/client-runtime/state/models");
  const {
    EnvironmentId,
    MessageId,
    ProjectId,
    ProviderInstanceId,
    ThreadId,
  } = await import("@goat2/contracts");
  const ensureHotShellAtom = () => {
    if (!testRuntime.hotShellAtom) {
      testRuntime.hotShellAtom = Atom.make<HotShellSnapshot | null>(null);
    }
    return testRuntime.hotShellAtom;
  };
  const hotShellThreadShellsAtom = Atom.make((get) => {
    const snapshot = get(ensureHotShellAtom());
    if (snapshot === null || snapshot.cards.length === 0) return [];
    const provider = ProviderInstanceId.make("cached");
    return [...snapshot.cards]
      .sort((left, right) => right.updatedAtMs - left.updatedAtMs)
      .map((card) => {
        const updatedAt = DateTime.makeUnsafe(card.updatedAtMs);
        const status =
          card.status === "waiting" ? "waiting" : card.status === "active" ? "running" : "idle";
        return presentThreadShell(EnvironmentId.make(card.environmentId), {
          id: ThreadId.make(card.threadId),
          projectId: ProjectId.make(card.projectId),
          title: card.title,
          providerInstanceId: provider,
          modelSelection: { instanceId: provider, model: "cached" },
          runtimeMode: "full-access",
          interactionMode: "default",
          branch: null,
          worktreePath: null,
          activeProviderThreadId: null,
          lineage: {
            rootThreadId: ThreadId.make(card.threadId),
            parentThreadId: null,
            relationshipToParent: null,
          },
          forkedFrom: null,
          createdBy: "user",
          creationSource: "mobile",
          latestRunId: null,
          activeRunId: null,
          status,
          activityRunStatus: status === "idle" ? null : status,
          pendingRuntimeRequest: null,
          latestVisibleMessage:
            card.preview !== undefined && card.preview.length > 0
              ? {
                  id: MessageId.make(`hot-shell:${card.threadId}`),
                  role: "assistant",
                  text: card.preview,
                  updatedAt,
                }
              : null,
          latestUserMessageAt: updatedAt,
          hasActionableProposedPlan: card.status === "waiting",
          itemCount: 0,
          visibleItemCount: 0,
          createdAt: updatedAt,
          updatedAt,
          archivedAt: null,
          settledOverride: null,
          settledAt: null,
          pinnedAt: card.status === "pinned" ? updatedAt : null,
          lastVisitedAt: null,
          deletedAt: null,
        });
      });
  });
  return {
    environmentShell: {},
    get hotShellSnapshotAtom() {
      return ensureHotShellAtom();
    },
    hotShellThreadShellsAtom,
  };
});
vi.mock("./presentation", () => ({ environmentPresentations: {} }));
// Home's part of the hide set reads the saved bot; goatBotHomeThreadHiding.test.tsx covers it.
vi.mock("./goatBotHomeEnvironment", () => ({ mobileGoatBotHomeEnvironmentIdAtom: null }));

const environmentId = EnvironmentId.make("environment-1");
const threadId = v2Projection.thread.id;
const threadKey = `${environmentId}:${threadId}`;
const creation: QueuedThreadMessage = {
  environmentId,
  threadId,
  messageId: MessageId.make("message-1"),
  commandId: CommandId.make("command-1"),
  text: "Fix the flaky login test",
  attachments: [],
  modelSelection: { instanceId: ProviderInstanceId.make("codex"), model: "gpt-5.6-sol" },
  creation: {
    projectId: ProjectId.make("project-1"),
    workspaceMode: "local",
    branch: "main",
    worktreePath: null,
  },
  createdAt: "2026-08-24T12:00:00.000Z",
};
const snapshot: OrchestrationV2ThreadDetailSnapshot = {
  snapshotSequence: 7,
  projection: v2Projection,
};

const setup = Effect.fn("MobileThreadTest.setup")(function* (options?: {
  readonly cacheRead?: Effect.Effect<Option.Option<OrchestrationV2ThreadDetailSnapshot>>;
  readonly shellCacheRead?: (
    id: EnvironmentId,
  ) => Effect.Effect<Option.Option<OrchestrationV2ShellSnapshot>>;
  readonly database?: MobileDatabase.MobileDatabase["Service"];
}) {
  vi.resetModules();
  testRuntime.catalogAtom = Atom.make<EnvironmentCatalogState>({
    isReady: false,
    entries: new Map(),
  });
  testRuntime.hotShellAtom = Atom.make<HotShellSnapshot | null>(null);
  const target = new PrimaryConnectionTarget({
    environmentId,
    label: "Test environment",
    httpBaseUrl: "https://environment.example.test",
    wsBaseUrl: "wss://environment.example.test",
  });
  const client = {
    [ORCHESTRATION_V2_WS_METHODS.subscribeThread]: () => Stream.never,
  } as unknown as WsRpcProtocolClient;
  const session: RpcSession = {
    client,
    initialConfig: Effect.succeed({} as never),
    subscribeServerConfig: (input) => client.subscribeServerConfig(input ?? {}),
    ready: Effect.void,
    probe: Effect.void,
    inboundFrames: Effect.succeed(0),
    closed: Effect.never,
  };
  const supervisor = EnvironmentSupervisor.EnvironmentSupervisor.of({
    target,
    state: yield* SubscriptionRef.make(AVAILABLE_CONNECTION_STATE),
    session: yield* SubscriptionRef.make(Option.some(session)),
    prepared: yield* SubscriptionRef.make<Option.Option<PreparedConnection>>(
      Option.some({
        environmentId,
        label: target.label,
        httpBaseUrl: target.httpBaseUrl,
        socketUrl: target.wsBaseUrl,
        httpAuthorization: null,
        target,
      }),
    ),
    connect: Effect.void,
    disconnect: Effect.void,
    retryNow: Effect.void,
  });
  const registryService = EnvironmentRegistry.EnvironmentRegistry.of({
    entries: yield* SubscriptionRef.make<ReadonlyMap<EnvironmentId, ConnectionCatalogEntry>>(
      new Map(),
    ),
    networkStatus: yield* SubscriptionRef.make<NetworkStatus>("online"),
    start: Effect.void,
    register: () => Effect.die("Unexpected registration"),
    assertKnownAddress: () => Effect.die("Unexpected address check"),
    registerPlatform: () => Effect.die("Unexpected registration"),
    reconcilePlatform: () => Effect.die("Unexpected reconciliation"),
    remove: () => Effect.die("Unexpected removal"),
    removeRoute: () => Effect.die("Unexpected removal"),
    reorderRoutes: () => Effect.die("Unexpected reorder"),
    removeRelayEnvironments: () => Effect.die("Unexpected removal"),
    retryNow: () => Effect.void,
    reconnect: () => Effect.void,
    setEnabled: () => Effect.die("Unexpected toggle"),
    setCompatibility: () => Effect.die("Unexpected compatibility update"),
    state: () => SubscriptionRef.get(supervisor.state),
    stateChanges: () => SubscriptionRef.changes(supervisor.state),
    run: (_id, effect) =>
      Effect.provideService(effect, EnvironmentSupervisor.EnvironmentSupervisor, supervisor),
    runStream: (_id, stream) =>
      Stream.provideService(stream, EnvironmentSupervisor.EnvironmentSupervisor, supervisor),
    followStream: (_id, stream) =>
      Stream.provideService(stream, EnvironmentSupervisor.EnvironmentSupervisor, supervisor),
  });
  const availableThreads = new Set<ThreadId>();
  const baseLayer = Layer.mergeAll(
    Layer.succeed(EnvironmentRegistry.EnvironmentRegistry, registryService),
    Layer.succeed(
      Persistence.EnvironmentCacheStore,
      Persistence.EnvironmentCacheStore.of({
        loadShellMeta: () => Effect.succeedNone,
        saveShellMeta: () => Effect.void,
        loadShell: (id) => options?.shellCacheRead?.(id) ?? Effect.succeedNone,
        saveShell: () => Effect.void,
        loadThread: () => options?.cacheRead ?? Effect.succeedNone,
        saveThread: () => Effect.void,
        removeThread: () => Effect.void,
        loadServerConfig: () => Effect.succeedNone,
        saveServerConfig: () => Effect.void,
        loadVcsRefs: () => Effect.succeedNone,
        saveVcsRefs: () => Effect.void,
        removeVcsRefs: () => Effect.void,
        clearVcsRefs: () => Effect.void,
        clear: () => Effect.void,
      }),
    ),
    Layer.succeed(
      ThreadSnapshotLoader,
      ThreadSnapshotLoader.of({
        load: (_prepared, id) =>
          Effect.sync(() =>
            availableThreads.has(id)
              ? { _tag: "present" as const, snapshot }
              : { _tag: "missing" as const },
          ),
      }),
    ),
  );
  testRuntime.layer =
    options?.database !== undefined
      ? Layer.mergeAll(baseLayer, Layer.succeed(MobileDatabase.MobileDatabase, options.database))
      : baseLayer;
  const [registryModule, threads, outbox, pending, sharedThreads] = yield* Effect.promise(() =>
    Promise.all([
      import("./atom-registry"),
      import("./threads"),
      import("./thread-outbox"),
      import("./pending-thread-creation"),
      import("@goat2/client-runtime/state/threads"),
    ]),
  );
  const registry = registryModule.appAtomRegistry;
  yield* Effect.addFinalizer(() => Effect.sync(() => registry.dispose()));
  // Finalizers run last-added first: release held conversations while the registry still exists.
  yield* Effect.addFinalizer(() => Effect.sync(() => threads.cancelPreparedConversations()));
  const stateAtom = threads.environmentThreadDetails.stateAtom({ environmentId, threadId });
  const observe = (predicate: (state: EnvironmentThreadState) => boolean) =>
    AtomRegistry.toStream(registry, stateAtom).pipe(
      Stream.filter(predicate),
      Stream.runHead,
      Effect.map(Option.getOrThrow),
    );
  return {
    registry,
    threads,
    outbox,
    pending,
    availableThreads,
    stateAtom,
    observe,
    emptyState: sharedThreads.EMPTY_ENVIRONMENT_THREAD_STATE,
  };
});

describe("startOpeningEnvironmentThread", () => {
  it.effect.each(["queued", "failed"] as const)(
    "opens the delivered thread after %s creation without retaining an early miss (#1952)",
    (outcome) =>
      Effect.gen(function* () {
        const h = yield* setup();
        // Effect's atom scheduler needs real setImmediate calls while state streams settle.
        vi.useFakeTimers({ toFake: ["setTimeout", "clearTimeout", "Date"] });
        yield* Effect.addFinalizer(() =>
          Effect.sync(() => {
            vi.clearAllTimers();
            vi.useRealTimers();
          }),
        );
        if (outcome === "queued") {
          h.registry.set(h.outbox.threadOutboxManager.queuedMessagesByThreadKeyAtom, {
            [threadKey]: [creation],
          });
        } else {
          h.registry.set(h.pending.pendingThreadCreationOutcomesAtom, {
            [threadKey]: { kind: "failed", message: creation, reason: "Checkout failed" },
          });
        }
        h.threads.startOpeningEnvironmentThread(environmentId, threadId);
        // Drain scheduled atom work while the server still answers missing.
        yield* Effect.promise(() => vi.advanceTimersByTimeAsync(0));
        h.availableThreads.add(threadId);
        h.registry.set(h.outbox.threadOutboxManager.queuedMessagesByThreadKeyAtom, {});
        h.registry.set(h.pending.pendingThreadCreationOutcomesAtom, {
          [threadKey]: { kind: "delivered", message: creation },
        });
        h.threads.startOpeningEnvironmentThread(environmentId, threadId);
        const state = yield* h.observe(
          (value) => value.status === "live" || value.status === "deleted",
        );
        expect(state.status).toBe("live");
        expect(Option.getOrThrow(state.data).thread).toEqual(v2Projection.thread);
      }),
  );

  it.effect("opens an existing thread with a queued follow-up message", () =>
    Effect.gen(function* () {
      const h = yield* setup();
      vi.useFakeTimers({ toFake: ["setTimeout", "clearTimeout", "Date"] });
      yield* Effect.addFinalizer(() =>
        Effect.sync(() => {
          vi.clearAllTimers();
          vi.useRealTimers();
        }),
      );
      h.availableThreads.add(threadId);
      const { creation: _creation, ...followUp } = creation;
      h.registry.set(h.outbox.threadOutboxManager.queuedMessagesByThreadKeyAtom, {
        [threadKey]: [followUp],
      });
      h.threads.startOpeningEnvironmentThread(environmentId, threadId);
      const state = yield* h.observe((value) => value.status === "live");
      expect(Option.getOrThrow(state.data).thread.id).toBe(threadId);
    }),
  );

  it.effect(
    "keeps waiting after shell failure until the deferred original detail cache arrives (#1952)",
    () =>
      Effect.gen(function* () {
        const cached = yield* Deferred.make<Option.Option<OrchestrationV2ThreadDetailSnapshot>>();
        const reading = yield* Deferred.make<void>();
        const h = yield* setup({
          cacheRead: Deferred.succeed(reading, undefined).pipe(
            Effect.andThen(Deferred.await(cached)),
          ),
        });
        const unmount = h.registry.mount(h.stateAtom);
        yield* Effect.addFinalizer(() => Effect.sync(unmount));
        yield* Deferred.await(reading);
        const pending = h.registry.get(h.stateAtom);
        expect(pending).toBe(h.emptyState);
        const hydrating = (detail: EnvironmentThreadState) =>
          threadRouteIsHydrating({
            isLoadingConnections: false,
            environmentRegistered: true,
            localCacheRead: detail !== h.emptyState,
            connectionState: "connected",
            shellStatus: "empty",
            shellHasError: true,
            detailStatus: detail.status,
            detailHasError: Option.isSome(detail.error),
          });
        expect(hydrating(pending)).toBe(true);
        yield* Deferred.succeed(cached, Option.some(snapshot));
        const loaded = yield* h.observe((value) => Option.isSome(value.data));
        expect(Option.getOrThrow(loaded.data).thread.id).toBe(threadId);
        expect(hydrating(loaded)).toBe(false);
      }),
  );
  it.effect("loads a GOAT Bot conversation through the same lease and holds at most two", () =>
    Effect.gen(function* () {
      const h = yield* setup();
      vi.useFakeTimers({ toFake: ["setTimeout", "clearTimeout", "Date"] });
      yield* Effect.addFinalizer(() =>
        Effect.sync(() => {
          vi.clearAllTimers();
          vi.useRealTimers();
        }),
      );
      h.availableThreads.add(threadId);
      // Prewarming the bot's chat loads it without anything else subscribing.
      const lease = h.threads.prepareConversation({
        destination: "bot",
        environmentId,
        chatThreadId: threadId,
      });
      expect(lease?.held).toBe(true);
      const state = yield* h.observe((value) => value.status === "live");
      expect(Option.getOrThrow(state.data).thread.id).toBe(threadId);
      // A tap on the thread itself shares the bot's lease.
      h.threads.startOpeningEnvironmentThread(environmentId, threadId);
      expect(h.threads.preparedConversations()).toEqual([lease]);
      const older = h.threads.nextConversationGeneration();
      h.threads.startOpeningEnvironmentThread(environmentId, ThreadId.make("thread-b"));
      h.threads.startOpeningEnvironmentThread(environmentId, ThreadId.make("thread-c"));
      expect(h.threads.preparedConversations().map((held) => held.target.threadId)).toEqual([
        "thread-b",
        "thread-c",
      ]);
      expect(lease?.held).toBe(false);
      // A target that resolved after newer taps prepares nothing.
      expect(
        h.threads.prepareConversation({
          destination: "thread",
          environmentId,
          threadId,
          generation: older,
        }),
      ).toBeNull();
      vi.advanceTimersByTime(10_000);
      expect(h.threads.preparedConversations()).toEqual([]);
    }),
  );

  it.effect("prepares a named member's own conversation and never the main bot's for an unknown one", () =>
    Effect.gen(function* () {
      const h = yield* setup();
      vi.useFakeTimers({ toFake: ["setTimeout", "clearTimeout", "Date"] });
      yield* Effect.addFinalizer(() =>
        Effect.sync(() => {
          vi.clearAllTimers();
          vi.useRealTimers();
        }),
      );
      h.availableThreads.add(threadId);
      const mainThread = ThreadId.make("main-bot-thread");
      const reads = {
        mainBotRef: () => ({ environmentId, threadId: mainThread }) as never,
        homeEnvironmentId: () => environmentId,
        membersSupported: () => true,
        keptBots: () =>
          [{ botId: "researcher", role: "member", environmentId, sessionThreadId: threadId }] as never,
      };
      expect(h.threads.prepareGoatBotConversation({ botId: "ghost" }, reads)).toBeNull();
      expect(h.threads.preparedConversations()).toEqual([]);
      const lease = h.threads.prepareGoatBotConversation({ botId: "researcher" }, reads);
      expect(lease?.target).toEqual({ environmentId, threadId });
      const state = yield* h.observe((value) => value.status === "live");
      expect(Option.getOrThrow(state.data).thread.id).toBe(threadId);
    }),
  );
});

// The atom registry runs stream work on microtasks, so one macrotask turn settles every load.
// oxlint-disable-next-line goat/no-real-time-wait-in-tests -- a zero-delay macrotask boundary, not a wait for time
const settle = Effect.promise(() => new Promise<void>((resolve) => setImmediate(resolve)));

describe("environmentThreadDetails", () => {
  it.effect("goes live when a creation read while still queued is delivered", () =>
    Effect.gen(function* () {
      const h = yield* setup();
      h.registry.set(h.outbox.threadOutboxManager.queuedMessagesByThreadKeyAtom, {
        [threadKey]: [creation],
      });
      const unmount = h.registry.mount(h.stateAtom);
      yield* Effect.addFinalizer(() => Effect.sync(unmount));
      yield* settle;
      // The server does not have the thread yet; an early load would park it as deleted.
      expect(h.registry.get(h.stateAtom).status).toBe("empty");

      h.availableThreads.add(threadId);
      h.registry.set(h.outbox.threadOutboxManager.queuedMessagesByThreadKeyAtom, {});
      h.registry.set(h.pending.pendingThreadCreationOutcomesAtom, {
        [threadKey]: { kind: "delivered", message: creation },
      });
      const state = yield* h.observe(
        (value) => value.status === "live" || value.status === "deleted",
      );
      expect(state.status).toBe("live");
      expect(Option.getOrThrow(state.data).thread).toEqual(v2Projection.thread);
    }),
  );

  it.effect(
    "synthesizes Frame-0 steadyNavigationThreadShellsAtom rows from hotShellSnapshotAtom.cards sorted newest-first",
    () =>
      Effect.gen(function* () {
        const h = yield* setup();
        h.registry.set(testRuntime.hotShellAtom!, {
          schemaVersion: HOT_SHELL_SCHEMA_VERSION,
          savedAt: 1_700_000_000_000,
          lastRoute: "Home",
          activeMachineId: String(environmentId),
          machines: [],
          cards: [
            {
              environmentId: String(environmentId),
              threadId: "cached-older",
              projectId: "project-1",
              title: "Older cached thread",
              status: "idle",
              updatedAtMs: 1_700_000_000_100,
            },
            {
              environmentId: String(environmentId),
              threadId: "cached-newer",
              projectId: "project-1",
              title: "Newer waiting thread",
              status: "waiting",
              updatedAtMs: 1_700_000_000_900,
              preview: "Waiting on user",
            },
          ],
          pinnedBots: [],
          inboxCounts: { needsYou: 1, unread: 0, pendingApprovals: 0 },
          cursors: {},
          composerDrafts: {},
          outboxCount: 0,
        });

        const shells = h.registry.get(h.threads.steadyNavigationThreadShellsAtom);
        expect(shells.map((row) => row.id)).toEqual([
          ThreadId.make("cached-newer"),
          ThreadId.make("cached-older"),
        ]);
        expect(shells[0]?.title).toBe("Newer waiting thread");
        expect(shells[0]?.hasActionableProposedPlan).toBe(true);
        expect(shells[0]?.source.latestVisibleMessage?.text).toBe("Waiting on user");
        h.registry.set(testRuntime.catalogAtom!, { isReady: true, entries: new Map() });
        expect(h.registry.get(h.threads.steadyNavigationThreadShellsAtom)).toEqual([]);
      }),
  );

  it.effect(
    "dedupes bounded L2 tail-page hydration on startOpeningEnvironmentThread and exposes bootstrap cursor + snapshot",
    () =>
      Effect.gen(function* () {
        resetHotShellStoreForTests();
        const encoded = yield* encodeStoredThreadSnapshot({
          environmentId,
          threadId,
          snapshot,
        });
        let tailQueries = 0;
        const database = MobileDatabase.MobileDatabase.of({
          loadNoteOutbox: Effect.succeed([]),
          saveNoteOutbox: () => Effect.void,
          removeNoteOutbox: () => Effect.void,
          loadCache: () => Effect.succeed(Option.none()),
          loadTailCachePage: (input) =>
            Effect.sync(() => {
              tailQueries += 1;
              return [
                {
                  environmentId: input.environmentId ?? environmentId,
                  cacheKey: String(threadId),
                  payload: encoded,
                  updatedAt: 1_700_000_000_555,
                },
              ];
            }),
          listCache: () => Effect.succeed([]),
          saveCache: () => Effect.void,
          removeCache: () => Effect.void,
          sweepBotSummaryCache: () => Effect.void,
          deleteBotSummaryCache: () => Effect.void,
          clearCacheKind: () => Effect.void,
          clearEnvironmentCache: () => Effect.void,
          clearAllCaches: Effect.void,
          inspectCaches: Effect.succeed([]),
          loadPreferencesJson: Effect.succeed(Option.none()),
          savePreferencesJson: () => Effect.void,
        });

        const h = yield* setup({ database });
        h.threads.resetCachedThreadTailHydrationForTests(h.registry);
        defaultHotShellKvStore.setStringSync(
          `goat2:thread-cursor:${environmentId}:${threadId}`,
          JSON.stringify({ epoch: "epoch-t1", seq: 21 }),
        );

        h.availableThreads.add(threadId);
        // Bot screens read the chosen conversation. Only a Thread tap needs the broader page.
        const prepared = h.threads.prepareConversation({
          destination: "bot", environmentId, chatThreadId: threadId,
        });
        yield* h.observe((value) => value.status === "live");
        yield* settle;
        expect(prepared?.target.threadId).toBe(threadId);
        expect(tailQueries).toBe(0);
        // Calling twice for the same environment must run only one bounded SQLite tail query.
        h.threads.startOpeningEnvironmentThread(environmentId, threadId);
        h.threads.startOpeningEnvironmentThread(environmentId, threadId);
        yield* Effect.promise(() =>
          h.threads.hydrateEnvironmentThreadTailCache(environmentId, { registry: h.registry }),
        );
        yield* settle;

        expect(tailQueries).toBe(1);
        const bootstrap = h.threads.getCachedThreadBootstrapState(environmentId, threadId, {
          registry: h.registry,
          kv: defaultHotShellKvStore,
        });
        expect(bootstrap.tailHydrated).toBe(true);
        expect(bootstrap.persistedCursor).toEqual({ epoch: "epoch-t1", seq: 21 });
        expect(bootstrap.cachedUpdatedAt).toBe(1_700_000_000_555);
        expect(bootstrap.cachedSnapshot?.projection.thread.id).toBe(threadId);
        h.threads.clearMobileThreadCache(environmentId, h.registry);
        const cleared = h.threads.getCachedThreadBootstrapState(environmentId, threadId, { registry: h.registry });
        expect(cleared.tailHydrated).toBe(false);
        expect(cleared.cachedSnapshot).toBeNull();
      }),
  );

  it.effect(
    "cachedShellSnapshotAtom loads sleeping machine L2 shell snapshots once and retains them across unsubscribe/resubscribe without flashing null",
    () =>
      Effect.gen(function* () {
        const sleepingEnv = EnvironmentId.make("sleeping-peer-17");
        const loadedIds: EnvironmentId[] = [];
        const h = yield* setup({
          shellCacheRead: (id) =>
            Effect.sync(() => {
              loadedIds.push(id);
              return id === sleepingEnv ? Option.some(v2ShellSnapshot) : Option.none();
            }),
        });
        const atom = h.threads.cachedShellSnapshotAtom(sleepingEnv);
        const unmount = h.registry.mount(atom);
        yield* settle;
        expect(loadedIds).toEqual([sleepingEnv]);
        expect(h.registry.get(atom)).toEqual(v2ShellSnapshot);

        // Simulate leaving Home/Bots (useAtomValueWhileVisible drops the last subscriber) and
        // letting AtomRegistry's idle removal task run.
        unmount();
        yield* settle;
        yield* settle;

        // Returning to Home/Bots must immediately read the retained snapshot (never null) with no
        // redundant SQLite re-read.
        const remount = h.registry.mount(atom);
        yield* Effect.addFinalizer(() => Effect.sync(remount));
        expect(h.registry.get(atom)).toEqual(v2ShellSnapshot);
        yield* settle;
        expect(loadedIds).toEqual([sleepingEnv]);
      }),
  );
});

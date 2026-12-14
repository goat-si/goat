import {
  AVAILABLE_CONNECTION_STATE,
  EnvironmentRegistry,
  EnvironmentSupervisor,
  Goat2PenConnectionTarget,
  PrimaryConnectionTarget,
  type ConnectionCatalogEntry,
  type ConnectionTarget,
  type NetworkStatus,
  type PreparedConnection,
} from "@goat2/client-runtime/connection";
import { Persistence } from "@goat2/client-runtime/platform";
import type { RpcSession } from "@goat2/client-runtime/rpc/session";
import {
  ThreadHistoryController,
  ThreadSnapshotLoader,
  type ThreadHistoryLoadEarlierResult,
} from "@goat2/client-runtime/state/threads";
import { EnvironmentId, RunId, ThreadId } from "@goat2/contracts";
import { describe, expect, it } from "@effect/vitest";
import * as Effect from "effect/Effect";
import * as Layer from "effect/Layer";
import * as Option from "effect/Option";
import * as Stream from "effect/Stream";
import * as SubscriptionRef from "effect/SubscriptionRef";
import { vi } from "vite-plus/test";

import type { WsRpcProtocolClient } from "../../../../packages/client-runtime/src/rpc/protocol";

const testRuntime = vi.hoisted(() => ({
  layer: undefined as
    | Layer.Layer<
        | EnvironmentRegistry.EnvironmentRegistry
        | Persistence.EnvironmentCacheStore
        | ThreadSnapshotLoader
        | ThreadHistoryController.ThreadHistoryController
      >
    | undefined,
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
vi.mock("../connection/catalog", () => ({ environmentCatalog: {} }));
vi.mock("./shell", () => ({ environmentShell: {} }));
vi.mock("./presentation", () => ({ environmentPresentations: {} }));
vi.mock("./goatBotHomeEnvironment", () => ({ mobileGoatBotHomeEnvironmentIdAtom: null }));

const environmentId = EnvironmentId.make("env-goat2-pagination");
const threadId = ThreadId.make("thread-pagination-1");

const setup = Effect.fn("MobileGoat2PaginationTest.setup")(function* (options: {
  readonly target: ConnectionTarget;
  readonly connected?: boolean;
  readonly control?: (input: unknown) => Effect.Effect<void, Error>;
  readonly goat2LoadEarlier?: (
    input: unknown,
  ) => Effect.Effect<ThreadHistoryLoadEarlierResult, unknown>;
  readonly v1LoadEarlier?: (
    envId: EnvironmentId,
    tid: ThreadId,
    throughEntryId?: string,
    workAnchorId?: string,
  ) => Effect.Effect<ThreadHistoryLoadEarlierResult>;
}) {
  vi.resetModules();
  const goat2Calls: Array<unknown> = [];
  const v1Calls: Array<{
    readonly environmentId: EnvironmentId;
    readonly threadId: ThreadId;
    readonly throughEntryId?: string;
    readonly workAnchorId?: string;
  }> = [];

  const client = {
    "goat2.persistenceControl": options.control,
    ...(options.goat2LoadEarlier
      ? {
          "goat2.loadEarlierThreadHistory": (input: unknown) => {
            goat2Calls.push(input);
            return options.goat2LoadEarlier!(input);
          },
        }
      : {}),
  } as unknown as WsRpcProtocolClient;

  const session: RpcSession = {
    client,
    initialConfig: Effect.succeed({} as never),
    subscribeServerConfig: () => Stream.never,
    ready: Effect.void,
    probe: Effect.void,
    inboundFrames: Effect.succeed(0),
    closed: Effect.never,
  };

  const supervisor = EnvironmentSupervisor.EnvironmentSupervisor.of({
    target: options.target,
    state: yield* SubscriptionRef.make(AVAILABLE_CONNECTION_STATE),
    session: yield* SubscriptionRef.make(
      options.connected === false ? Option.none<RpcSession>() : Option.some(session),
    ),
    prepared: yield* SubscriptionRef.make<Option.Option<PreparedConnection>>(Option.none()),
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

  const historyController = ThreadHistoryController.ThreadHistoryController.of({
    register: (envId, tid, handler) =>
      Effect.succeed({ environmentId: envId, threadId: tid, handler }),
    unregister: () => Effect.void,
    loadEarlier: (envId, tid, throughEntryId, workAnchorId) => {
      v1Calls.push({ environmentId: envId, threadId: tid, throughEntryId, workAnchorId });
      return (
        options.v1LoadEarlier?.(envId, tid, throughEntryId, workAnchorId) ??
        Effect.succeed({ _tag: "loaded" as const })
      );
    },
    reconcilePendingWork: () => Effect.void,
  });

  testRuntime.layer = Layer.mergeAll(
    Layer.succeed(EnvironmentRegistry.EnvironmentRegistry, registryService),
    Layer.succeed(ThreadHistoryController.ThreadHistoryController, historyController),
    Layer.succeed(
      Persistence.EnvironmentCacheStore,
      Persistence.EnvironmentCacheStore.of({
        loadShellMeta: () => Effect.succeedNone,
        saveShellMeta: () => Effect.void,
        loadShell: () => Effect.succeedNone,
        saveShell: () => Effect.void,
        loadThread: () => Effect.succeedNone,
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
        load: () => Effect.die("Unexpected HTTP thread snapshot load"),
      }),
    ),
  );

  const [registryModule, threads] = yield* Effect.promise(() =>
    Promise.all([import("./atom-registry"), import("./threads")]),
  );
  const registry = registryModule.appAtomRegistry;
  yield* Effect.addFinalizer(() => Effect.sync(() => registry.dispose()));
  return { registry, threads, goat2Calls, v1Calls };
});

const goat2Target = new Goat2PenConnectionTarget({
  environmentId,
  label: "GOAT 2 Mac Studio",
  connectionId: "pen-1",
  nodeId: "node-1",
  noisePub: "pub-1",
  relays: ["https://relay.example.test"],
  phoneKeyRef: "key-1",
});

const primaryTarget = new PrimaryConnectionTarget({
  environmentId,
  label: "V1 Environment",
  httpBaseUrl: "https://environment.example.test",
  wsBaseUrl: "wss://environment.example.test",
});

describe("threadEnvironment.persistenceControl", () => {
  const input = { threadId, action: "resume" as const, expectedRunId: RunId.make("observed") };

  it.effect("routes exactly the observed run to the connected environment", () =>
    Effect.gen(function* () {
      const control = vi.fn(() => Effect.void);
      const h = yield* setup({ target: goat2Target, control });
      const result = yield* Effect.promise(() =>
        h.threads.threadEnvironment.persistenceControl.run(h.registry, { environmentId, input }),
      );
      expect(result._tag).toBe("Success");
      expect(control).toHaveBeenCalledExactlyOnceWith(input);
    }),
  );

  for (const reason of ["offline", "unsupported", "refused"] as const) {
    it.effect(`fails closed when ${reason}`, () =>
      Effect.gen(function* () {
        const control = vi.fn(() => Effect.fail(new Error("stale run")));
        const h = yield* setup({
          target: goat2Target,
          connected: reason !== "offline",
          ...(reason === "unsupported" ? {} : { control }),
        });
        const result = yield* Effect.promise(() =>
          h.threads.threadEnvironment.persistenceControl.run(h.registry, { environmentId, input }),
        );
        expect(result._tag).toBe("Failure");
        expect(control).toHaveBeenCalledTimes(reason === "refused" ? 1 : 0);
      }),
    );
  }
});

describe("threadEnvironment.loadEarlierHistory GOAT 2 pagination", () => {
  it.effect("routes Goat2PenConnectionTarget to goat2.loadEarlierThreadHistory without touching v1 history controller", () =>
    Effect.gen(function* () {
      const h = yield* setup({
        target: goat2Target,
        goat2LoadEarlier: () => Effect.succeed({ _tag: "loaded" }),
      });

      const result = yield* Effect.promise(() =>
        h.threads.threadEnvironment.loadEarlierHistory.run(h.registry, {
          environmentId,
          input: { threadId, throughEntryId: "entry-42" },
        }),
      );

      expect(result._tag).toBe("Success");
      if (result._tag === "Success") {
        expect(result.value).toEqual({ _tag: "loaded" });
      }
      expect(h.goat2Calls).toEqual([{ threadId, throughEntryId: "entry-42" }]);
      expect(h.v1Calls).toEqual([]);
    }),
  );

  it.effect("omits throughEntryId when not provided on Goat2PenConnectionTarget", () =>
    Effect.gen(function* () {
      const h = yield* setup({
        target: goat2Target,
        goat2LoadEarlier: () => Effect.succeed({ _tag: "busy" }),
      });

      const result = yield* Effect.promise(() =>
        h.threads.threadEnvironment.loadEarlierHistory.run(h.registry, {
          environmentId,
          input: { threadId },
        }),
      );

      expect(result._tag).toBe("Success");
      if (result._tag === "Success") {
        expect(result.value).toEqual({ _tag: "busy" });
      }
      expect(h.goat2Calls).toEqual([{ threadId }]);
      expect(h.v1Calls).toEqual([]);
    }),
  );

  it.effect("returns a disconnected error for Goat2PenConnectionTarget when session is None", () =>
    Effect.gen(function* () {
      const h = yield* setup({
        target: goat2Target,
        connected: false,
      });

      const result = yield* Effect.promise(() =>
        h.threads.threadEnvironment.loadEarlierHistory.run(h.registry, {
          environmentId,
          input: { threadId },
        }),
      );

      expect(result._tag).toBe("Success");
      if (result._tag === "Success") {
        expect(result.value).toEqual({
          _tag: "error",
          message: "Environment is not connected.",
        });
      }
      expect(h.goat2Calls).toEqual([]);
      expect(h.v1Calls).toEqual([]);
    }),
  );

  it.effect("surfaces goat2.loadEarlierThreadHistory effect failure as an error result", () =>
    Effect.gen(function* () {
      const h = yield* setup({
        target: goat2Target,
        goat2LoadEarlier: () => Effect.fail(new Error("read_page timed out")),
      });

      const result = yield* Effect.promise(() =>
        h.threads.threadEnvironment.loadEarlierHistory.run(h.registry, {
          environmentId,
          input: { threadId },
        }),
      );

      expect(result._tag).toBe("Success");
      if (result._tag === "Success") {
        expect(result.value).toEqual({
          _tag: "error",
          message: "read_page timed out",
        });
      }
      expect(h.v1Calls).toEqual([]);
    }),
  );

  it.effect("delegates non-GOAT 2 PrimaryConnectionTarget directly to v1 ThreadHistoryController", () =>
    Effect.gen(function* () {
      const h = yield* setup({
        target: primaryTarget,
        goat2LoadEarlier: () => Effect.die("Should not invoke GOAT 2 method on v1 target"),
        v1LoadEarlier: () => Effect.succeed({ _tag: "loaded" }),
      });

      const result = yield* Effect.promise(() =>
        h.threads.threadEnvironment.loadEarlierHistory.run(h.registry, {
          environmentId,
          input: { threadId, throughEntryId: "entry-9", workAnchorId: "work-1" },
        }),
      );

      expect(result._tag).toBe("Success");
      if (result._tag === "Success") {
        expect(result.value).toEqual({ _tag: "loaded" });
      }
      expect(h.goat2Calls).toEqual([]);
      expect(h.v1Calls).toEqual([
        {
          environmentId,
          threadId,
          throughEntryId: "entry-9",
          workAnchorId: "work-1",
        },
      ]);
    }),
  );
});

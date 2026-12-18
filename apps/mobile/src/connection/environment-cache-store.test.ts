import {
  ORCHESTRATION_CACHE_SCHEMA_VERSION,
  ORCHESTRATION_THREAD_CACHE_SCHEMA_VERSION,
  COMPACT_THREAD_CACHE_SCHEMA_VERSION,
  StoredOrchestrationThreadSnapshot,
  THREAD_CACHE_MAX_PAYLOAD_BYTES,
} from "@goat2/client-runtime/platform";
import {
  CommandId,
  DEFAULT_SERVER_SETTINGS,
  ProviderDriverKind,
  type ServerConfig,
  type ServerProvider,
  EnvironmentId,
  MessageId,
  ProjectId,
  ProviderInstanceId,
  RunId,
  ThreadId,
  TurnItemId,
  type OrchestrationV2ShellSnapshot,
  type OrchestrationV2ThreadDetailSnapshot,
  type ThreadPullRequestLink,
} from "@goat2/contracts";
import { Persistence } from "@goat2/client-runtime/platform";
import { describe, expect, it } from "@effect/vitest";
import * as DateTime from "effect/DateTime";
import * as Effect from "effect/Effect";
import * as Fiber from "effect/Fiber";
import * as Layer from "effect/Layer";
import * as Logger from "effect/Logger";
import * as Option from "effect/Option";
import * as Schema from "effect/Schema";
import * as TestClock from "effect/testing/TestClock";

import {
  HOT_SHELL_SCHEMA_VERSION,
  resetHotShellStoreForTests,
  writeHotShellSnapshotSync,
} from "../persistence/hot-shell-store";
import * as MobileDatabase from "../persistence/mobile-database";
import { appAtomRegistry } from "../state/atom-registry";
import { threadOutboxManager } from "../state/thread-outbox";
import { flushGoat2CursorPersistenceSync } from "./cursor-persistence";
import {
  BACKGROUND_TRIM_FOLLOW_UP_MS,
  BACKGROUND_TRIM_MIN_INTERVAL_MS,
  HOT_SHELL_TRIM_AFTER_PRUNE_MIN_INTERVAL_MS,
  collectDefaultProtectedThreadKeys,
  DEFAULT_PRUNE_EVERY_WRITES,
  hydrateCachedThreadTailPage,
  installCacheStorageMaintenance,
  layer,
  make,
  makeCacheStorageMaintenance,
  trimMobileCacheStorage,
} from "./environment-cache-store";

const ENVIRONMENT_ID = EnvironmentId.make("environment-1");
const PROJECT_ID = ProjectId.make("project-1");
const THREAD_ID = ThreadId.make("thread-1");
const PROVIDER_INSTANCE_ID = ProviderInstanceId.make("codex");
const NOW = DateTime.makeUnsafe("2026-07-29T12:00:00.000Z");
const encodeLegacyThreadSnapshot = Schema.encodeEffect(
  Schema.fromJsonString(StoredOrchestrationThreadSnapshot),
);
const SHELL_SNAPSHOT: OrchestrationV2ShellSnapshot = {
  schemaVersion: 1,
  snapshotSequence: 3,
  projects: [
    {
      id: PROJECT_ID,
      title: "Project",
      workspaceRoot: "/repo",
      repositoryIdentity: null,
      defaultModelSelection: null,
      scripts: [],
      createdAt: "2026-07-29T12:00:00.000Z",
      updatedAt: "2026-07-29T12:00:00.000Z",
    },
  ],
  threads: [
    {
      id: THREAD_ID,
      projectId: PROJECT_ID,
      title: "Thread",
      providerInstanceId: PROVIDER_INSTANCE_ID,
      modelSelection: {
        instanceId: PROVIDER_INSTANCE_ID,
        model: "gpt-5.4",
      },
      runtimeMode: "full-access",
      interactionMode: "default",
      branch: null,
      worktreePath: null,
      activeProviderThreadId: null,
      lineage: {
        rootThreadId: THREAD_ID,
        parentThreadId: null,
        relationshipToParent: null,
      },
      forkedFrom: null,
      createdBy: "user",
      creationSource: "mobile",
      latestRunId: null,
      activeRunId: null,
      status: "idle",
      pendingRuntimeRequest: null,
      latestVisibleMessage: null,
      latestUserMessageAt: NOW,
      activityRunStartedAt: NOW,
      activityRunStatus: "running",
      hasActionableProposedPlan: false,
      itemCount: 0,
      visibleItemCount: 0,
      createdAt: NOW,
      updatedAt: NOW,
      archivedAt: null,
      settledOverride: null,
      settledAt: NOW,
      unsettledAt: NOW,
      lastVisitedAt: null,
      titleRegeneration: {
        requestId: CommandId.make("title-regeneration-1"),
        startedAt: NOW,
      },
      deletedAt: null,
    },
  ],
  archivedThreads: [],
};
const THREAD_SNAPSHOT: OrchestrationV2ThreadDetailSnapshot = {
  snapshotSequence: 4,
  projection: {
    thread: {
      id: THREAD_ID,
      projectId: PROJECT_ID,
      title: "Thread",
      providerInstanceId: PROVIDER_INSTANCE_ID,
      modelSelection: {
        instanceId: PROVIDER_INSTANCE_ID,
        model: "gpt-5.4",
      },
      runtimeMode: "full-access",
      interactionMode: "default",
      branch: null,
      worktreePath: null,
      activeProviderThreadId: null,
      lineage: {
        rootThreadId: THREAD_ID,
        parentThreadId: null,
        relationshipToParent: null,
      },
      forkedFrom: null,
      createdBy: "user",
      creationSource: "mobile",
      createdAt: NOW,
      updatedAt: NOW,
      archivedAt: null,
      settledOverride: null,
      settledAt: NOW,
      lastVisitedAt: null,
      deletedAt: null,
    },
    runs: [],
    attempts: [],
    nodes: [],
    subagents: [],
    providerSessions: [],
    providerThreads: [],
    providerTurns: [],
    runtimeRequests: [],
    messages: [],
    plans: [],
    turnItems: [],
    checkpointScopes: [],
    checkpoints: [],
    contextHandoffs: [],
    contextTransfers: [],
    visibleTurnItems: [],
    updatedAt: NOW,
  },
};

function cacheId(
  environmentId: EnvironmentId,
  kind: MobileDatabase.ClientCacheKind,
  cacheKey: string,
) {
  return `${environmentId}:${kind}:${cacheKey}`;
}

function threadSnapshotWithItems(): OrchestrationV2ThreadDetailSnapshot {
  const local = {
    id: TurnItemId.make("local-notice"),
    threadId: THREAD_ID,
    runId: null,
    nodeId: null,
    providerThreadId: null,
    providerTurnId: null,
    nativeItemRef: null,
    parentItemId: null,
    ordinal: 10,
    status: "completed" as const,
    title: null,
    startedAt: NOW,
    completedAt: NOW,
    updatedAt: NOW,
    type: "system_notice" as const,
    message: "A settled local notice.",
  };
  const hidden = { ...local, id: TurnItemId.make("hidden-notice"), ordinal: 11 };
  const inherited = {
    ...local,
    id: TurnItemId.make("inherited-notice"),
    threadId: ThreadId.make("parent-thread"),
  };
  return {
    ...THREAD_SNAPSHOT,
    historyCursor: "older-page",
    hasMoreHistory: true,
    latestLocalTurnOrdinal: 11,
    projection: {
      ...THREAD_SNAPSHOT.projection,
      turnItems: [local, hidden],
      visibleTurnItems: [
        {
          position: 0,
          visibility: "inherited",
          sourceThreadId: inherited.threadId,
          sourceItemId: inherited.id,
          item: inherited,
        },
        {
          position: 1,
          visibility: "local",
          sourceThreadId: THREAD_ID,
          sourceItemId: local.id,
          item: local,
        },
      ],
    },
  };
}

function makeDatabase() {
  const values = new Map<string, string>();
  const schemaVersions = new Map<string, number>();
  const removed: Array<string> = [];
  const database = MobileDatabase.MobileDatabase.of({
    loadNoteOutbox: Effect.succeed([]),
    saveNoteOutbox: () => Effect.void,
    removeNoteOutbox: () => Effect.void,
    loadCache: (environmentId, kind, cacheKey) =>
      Effect.succeed(Option.fromUndefinedOr(values.get(cacheId(environmentId, kind, cacheKey)))),
    listCache: (kind) =>
      Effect.sync(() =>
        [...values.entries()]
          .filter(([key]) => key.split(":")[1] === kind)
          .map(([, payload]) => payload),
      ),
    saveCache: (environmentId, kind, cacheKey, schemaVersion, payload) =>
      Effect.sync(() => {
        const id = cacheId(environmentId, kind, cacheKey);
        values.set(id, payload);
        schemaVersions.set(id, schemaVersion);
      }),
    removeCache: (environmentId, kind, cacheKey) =>
      Effect.sync(() => {
        const id = cacheId(environmentId, kind, cacheKey);
        removed.push(id);
        values.delete(id);
      }),
    sweepBotSummaryCache: () => Effect.void,
    deleteBotSummaryCache: () => Effect.void,
    clearCacheKind: (environmentId, kind) =>
      Effect.sync(() => {
        for (const key of values.keys()) {
          if (key.startsWith(`${environmentId}:${kind}:`)) values.delete(key);
        }
      }),
    clearEnvironmentCache: (environmentId) =>
      Effect.sync(() => {
        for (const key of values.keys()) {
          if (key.startsWith(`${environmentId}:`)) values.delete(key);
        }
      }),
    clearAllCaches: Effect.sync(() => values.clear()),
    inspectCaches: Effect.succeed([]),
    loadPreferencesJson: Effect.succeed(Option.none()),
    savePreferencesJson: () => Effect.void,
  });
  return { database, removed, schemaVersions, values };
}

describe("mobile SQLite environment cache store", () => {
  it.effect("retires after an in-flight database write and before a suspended save can start", () =>
    Effect.gen(function* () {
      const { retireResumeCache } = yield* Effect.promise(() => import("./resumeCacheRetirement"));
      const memory = makeDatabase();
      const gate = Promise.withResolvers<void>();
      const sent = Promise.withResolvers<void>();
      const db = MobileDatabase.MobileDatabase.of({
        ...memory.database,
        saveCache: (...args) => Effect.promise(() => { sent.resolve(); return gate.promise; }).pipe(
          Effect.andThen(memory.database.saveCache(...args)),
        ),
      });
      const store = yield* make().pipe(Effect.provideService(MobileDatabase.MobileDatabase, db));
      const saving = yield* Effect.forkChild(store.saveThread(ENVIRONMENT_ID, THREAD_SNAPSHOT));
      yield* Effect.promise(() => sent.promise);
      let cleared = false;
      const retire = retireResumeCache(ENVIRONMENT_ID, async () => { memory.values.clear(); cleared = true; });
      yield* Effect.promise(async () => { await Promise.resolve(); await Promise.resolve(); });
      const premature = cleared;
      gate.resolve();
      yield* Fiber.join(saving);
      yield* Effect.promise(() => retire);
      expect(premature).toBe(false);
      expect(memory.values.size).toBe(0);
    }),
  );

  it.effect("blocks SQLite hydration while a previous pairing is being cleared", () =>
    Effect.gen(function* () {
      const { retireResumeCache } = yield* Effect.promise(() => import("./resumeCacheRetirement"));
      const memory = makeDatabase();
      const store = yield* make().pipe(Effect.provideService(MobileDatabase.MobileDatabase, memory.database));
      yield* store.saveThread(ENVIRONMENT_ID, threadSnapshotWithItems());
      expect(Option.isSome(yield* store.loadThread(ENVIRONMENT_ID, THREAD_ID))).toBe(true);
      const gate = Promise.withResolvers<void>();
      const clearing = retireResumeCache(ENVIRONMENT_ID, () => gate.promise);
      expect(yield* store.loadThread(ENVIRONMENT_ID, THREAD_ID)).toEqual(Option.none());
      yield* store.clear(ENVIRONMENT_ID);
      gate.resolve();
      yield* Effect.promise(() => clearing);
      expect(yield* store.loadThread(ENVIRONMENT_ID, THREAD_ID)).toEqual(Option.none());
    }),
  );

  it.effect("persists shell age metadata independently and clears it with the environment", () =>
    Effect.gen(function* () {
      const memory = makeDatabase();
      const store = yield* make().pipe(
        Effect.provideService(MobileDatabase.MobileDatabase, memory.database),
      );
      const meta = { snapshotSequence: 3, capturedAt: "2026-10-19T12:00:00.000Z" };
      expect(yield* store.loadShellMeta(ENVIRONMENT_ID)).toEqual(Option.none());
      yield* store.saveShellMeta(ENVIRONMENT_ID, meta);
      expect(yield* store.loadShellMeta(ENVIRONMENT_ID)).toEqual(Option.some(meta));
      yield* store.clear(ENVIRONMENT_ID);
      expect(yield* store.loadShellMeta(ENVIRONMENT_ID)).toEqual(Option.none());
    }),
  );

  it.effect("loads a V5 record and migrates to V6 on the next save without losing items", () =>
    Effect.gen(function* () {
      const memory = makeDatabase();
      const store = yield* make().pipe(
        Effect.provideService(MobileDatabase.MobileDatabase, memory.database),
      );
      const snapshot = threadSnapshotWithItems();
      const id = cacheId(ENVIRONMENT_ID, "thread", THREAD_ID);
      const raw = yield* encodeLegacyThreadSnapshot({
        schemaVersion: ORCHESTRATION_THREAD_CACHE_SCHEMA_VERSION,
        environmentId: ENVIRONMENT_ID,
        threadId: THREAD_ID,
        snapshot,
      });
      memory.values.set(id, raw);
      const loaded = Option.getOrThrow(yield* store.loadThread(ENVIRONMENT_ID, THREAD_ID));
      expect(loaded).toEqual(snapshot);
      expect(memory.values.get(id)).toBe(raw);
      yield* store.saveThread(ENVIRONMENT_ID, loaded);
      expect(memory.schemaVersions.get(id)).toBe(COMPACT_THREAD_CACHE_SCHEMA_VERSION);
      expect(Option.getOrThrow(yield* store.loadThread(ENVIRONMENT_ID, THREAD_ID))).toEqual(
        snapshot,
      );
      expect(memory.removed).toEqual([]);
    }),
  );

  it.effect("discards corrupt or partial thread records so they can be refetched", () =>
    Effect.gen(function* () {
      const memory = makeDatabase();
      const store = yield* make().pipe(
        Effect.provideService(MobileDatabase.MobileDatabase, memory.database),
      );
      const id = cacheId(ENVIRONMENT_ID, "thread", THREAD_ID);
      yield* store.saveThread(ENVIRONMENT_ID, threadSnapshotWithItems());
      const raw = memory.values.get(id)!;
      const partial = JSON.parse(raw);
      delete partial.snapshot.projection.visibleTurnItems;
      const invalidItem = JSON.parse(raw);
      delete invalidItem.snapshot.projection.visibleTurnItems[1].item.message;
      const corruptions = [
        partial,
        invalidItem,
        ...[
          (value: typeof partial) => {
            delete value.snapshot.turnItemCount;
          },
          (value: typeof partial) => {
            delete value.snapshot.turnItemsOmitLocalVisible;
          },
          (value: typeof partial) => {
            value.snapshot.turnItemsOmitLocalVisible = false;
          },
          (value: typeof partial) => {
            value.snapshot.projection.visibleTurnItems.pop();
          },
          (value: typeof partial) => {
            value.snapshot.projection.visibleTurnItems.shift();
          },
          (value: typeof partial) => {
            value.snapshot.projection.turnItems.pop();
          },
          (value: typeof partial) => {
            value.snapshot.turnItemCount = 0;
          },
          (value: typeof partial) => {
            value.snapshot.projection.visibleTurnItems[1].sourceItemId = "wrong-item";
          },
          (value: typeof partial) => {
            value.snapshot.projection.visibleTurnItems[1].visibility = "inherited";
          },
          (value: typeof partial) => {
            value.snapshot.projection.visibleTurnItems[1].item.threadId = "wrong-thread";
          },
          (value: typeof partial) => {
            value.snapshot.projection.thread.id = "wrong-thread";
          },
          (value: typeof partial) => {
            value.snapshot.projection.turnItems.push(
              value.snapshot.projection.visibleTurnItems[1].item,
            );
          },
          (value: typeof partial) => {
            value.snapshot.projection.visibleTurnItems.push(
              value.snapshot.projection.visibleTurnItems[1],
            );
          },
        ].map((corrupt) => {
          const value = JSON.parse(raw);
          corrupt(value);
          return value;
        }),
      ];
      const invalidRecords = ["{broken", ...corruptions.map((value) => JSON.stringify(value))];
      for (const invalid of invalidRecords) {
        memory.values.set(id, invalid);
        expect(yield* store.loadThread(ENVIRONMENT_ID, THREAD_ID)).toEqual(Option.none());
        expect(memory.values.has(id)).toBe(false);
      }
      expect(memory.removed).toEqual(invalidRecords.map(() => id));
      yield* store.saveThread(ENVIRONMENT_ID, threadSnapshotWithItems());
      expect(Option.getOrThrow(yield* store.loadThread(ENVIRONMENT_ID, THREAD_ID))).toEqual(
        threadSnapshotWithItems(),
      );
    }),
  );

  it.effect("round-trips V5 exactly and restores shared items before returning to a consumer", () =>
    Effect.gen(function* () {
      const memory = makeDatabase();
      const store = yield* make().pipe(
        Effect.provideService(MobileDatabase.MobileDatabase, memory.database),
      );
      const original = threadSnapshotWithItems();
      const local = original.projection.visibleTurnItems[1]!;
      const inherited = original.projection.visibleTurnItems[0]!;
      const synthetic = { ...local.item, id: TurnItemId.make("synthetic-notice"), ordinal: 12 };
      const fork = {
        id: TurnItemId.make("fork-marker"),
        threadId: THREAD_ID,
        runId: null,
        nodeId: null,
        providerTurnId: null,
        nativeItemRef: null,
        parentItemId: null,
        ordinal: 0,
        status: "completed" as const,
        title: null,
        startedAt: null,
        completedAt: NOW,
        updatedAt: NOW,
        type: "fork" as const,
        source: {
          type: "run" as const,
          threadId: ThreadId.make("parent-thread"),
          runId: RunId.make("parent-run"),
        },
        targetThreadId: THREAD_ID,
      };
      const snapshot = {
        ...original,
        projection: {
          ...original.projection,
          turnItems: [local.item, synthetic, original.projection.turnItems[1]!],
          visibleTurnItems: [
            { ...local, position: 0 },
            {
              ...inherited,
              position: 1,
              sourceItemId: local.sourceItemId,
              item: { ...inherited.item, id: local.item.id },
            },
            {
              ...local,
              position: 2,
              visibility: "synthetic" as const,
              sourceItemId: synthetic.id,
              item: synthetic,
            },
            {
              position: 3,
              visibility: "synthetic" as const,
              sourceThreadId: fork.source.threadId,
              sourceItemId: fork.id,
              item: fork,
            },
          ],
        },
      };
      yield* store.saveThread(ENVIRONMENT_ID, snapshot);
      const id = cacheId(ENVIRONMENT_ID, "thread", THREAD_ID);
      const encoded = JSON.parse(memory.values.get(id)!);
      expect(encoded.schemaVersion).toBe(6);
      expect(memory.schemaVersions.get(id)).toBe(6);
      expect(encoded.snapshot.turnItemsOmitLocalVisible).toBe(true);
      expect(encoded.snapshot.turnItemCount).toBe(3);
      expect(encoded.snapshot.visibleTurnItemCount).toBe(4);
      expect(encoded.snapshot.projection.turnItems.map((item: { id: string }) => item.id)).toEqual([
        "hidden-notice",
      ]);

      const duplicate = JSON.parse(memory.values.get(id)!);
      duplicate.snapshot.projection.visibleTurnItems.push({
        ...duplicate.snapshot.projection.visibleTurnItems[1],
        position: 4,
      });
      duplicate.snapshot.visibleTurnItemCount += 1;
      memory.values.set(id, JSON.stringify(duplicate));
      expect(yield* store.loadThread(ENVIRONMENT_ID, THREAD_ID)).toEqual(Option.none());
      expect(memory.values.has(id)).toBe(false);
      expect(memory.removed).toEqual([id]);
      yield* store.saveThread(ENVIRONMENT_ID, snapshot);

      const loaded = Option.getOrThrow(yield* store.loadThread(ENVIRONMENT_ID, THREAD_ID));
      expect(loaded).toEqual(snapshot);
      expect(loaded).not.toHaveProperty("turnItemsOmitLocalVisible");
      expect(loaded).not.toHaveProperty("turnItemCount");
      expect(loaded).not.toHaveProperty("visibleTurnItemCount");
      expect(loaded.projection.turnItems[0]).toBe(loaded.projection.visibleTurnItems[0]!.item);
      expect(loaded.projection.turnItems[1]).toBe(loaded.projection.visibleTurnItems[2]!.item);
      expect(snapshot.projection.turnItems).toHaveLength(3);
    }),
  );

  it.effect("keeps a full projection when visible rows cannot reproduce the original items", () =>
    Effect.gen(function* () {
      const memory = makeDatabase();
      const store = yield* make().pipe(
        Effect.provideService(MobileDatabase.MobileDatabase, memory.database),
      );
      const original = threadSnapshotWithItems();
      const local = original.projection.turnItems[0]!;
      for (const turnItems of [
        [{ ...local }, original.projection.turnItems[1]!],
        [{ ...local, message: "Newer than the visible row." }, original.projection.turnItems[1]!],
        original.projection.turnItems.toReversed(),
      ]) {
        const snapshot = { ...original, projection: { ...original.projection, turnItems } };
        yield* store.saveThread(ENVIRONMENT_ID, snapshot);
        const raw = memory.values.get(cacheId(ENVIRONMENT_ID, "thread", THREAD_ID))!;
        const encoded = JSON.parse(raw);
        expect(encoded.schemaVersion).toBe(6);
        expect(encoded.snapshot.turnItemsOmitLocalVisible).toBe(false);
        expect(encoded.snapshot.turnItemCount).toBe(2);
        expect(encoded.snapshot.projection.turnItems).toHaveLength(2);
        expect(Option.getOrThrow(yield* store.loadThread(ENVIRONMENT_ID, THREAD_ID))).toEqual(
          snapshot,
        );
      }
    }),
  );

  it.effect("round-trips V2 shell and thread DateTime fields with the shared cache schema", () =>
    Effect.gen(function* () {
      const memory = makeDatabase();
      const store = yield* make().pipe(
        Effect.provideService(MobileDatabase.MobileDatabase, memory.database),
      );

      yield* store.saveShell(ENVIRONMENT_ID, SHELL_SNAPSHOT);
      yield* store.saveThread(ENVIRONMENT_ID, THREAD_SNAPSHOT);

      const shell = Option.getOrThrow(yield* store.loadShell(ENVIRONMENT_ID));
      const thread = Option.getOrThrow(yield* store.loadThread(ENVIRONMENT_ID, THREAD_ID));

      expect(DateTime.formatIso(shell.threads[0]!.updatedAt)).toBe("2026-07-29T12:00:00.000Z");
      expect(DateTime.formatIso(shell.threads[0]!.latestUserMessageAt!)).toBe(
        "2026-07-29T12:00:00.000Z",
      );
      expect(DateTime.formatIso(shell.threads[0]!.titleRegeneration!.startedAt)).toBe(
        "2026-07-29T12:00:00.000Z",
      );
      expect(DateTime.formatIso(shell.threads[0]!.activityRunStartedAt!)).toBe(
        "2026-07-29T12:00:00.000Z",
      );
      expect(DateTime.formatIso(shell.threads[0]!.unsettledAt!)).toBe("2026-07-29T12:00:00.000Z");
      expect(DateTime.formatIso(thread.projection.thread.updatedAt)).toBe(
        "2026-07-29T12:00:00.000Z",
      );
      expect(memory.schemaVersions.get(cacheId(ENVIRONMENT_ID, "shell", "snapshot"))).toBe(
        ORCHESTRATION_CACHE_SCHEMA_VERSION,
      );
      expect(memory.schemaVersions.get(cacheId(ENVIRONMENT_ID, "thread", THREAD_ID))).toBe(
        COMPACT_THREAD_CACHE_SCHEMA_VERSION,
      );
    }),
  );

  it.effect("stores the shell resume origin with its rows and discards an old schema", () =>
    Effect.gen(function* () {
      const memory = makeDatabase();
      const store = yield* make().pipe(
        Effect.provideService(MobileDatabase.MobileDatabase, memory.database),
      );
      const origin = {
        instanceId: "running-environment",
        serverVersion: "1.0.0",
        databaseMigration: 89,
        omitIdleSubagents: false,
        omitOlderSettled: false,
        snapshotAt: 0,
      };
      yield* store.saveShell(ENVIRONMENT_ID, SHELL_SNAPSHOT, origin);
      const snapshot = Option.getOrThrow(yield* store.loadShell(ENVIRONMENT_ID));
      expect(snapshot.origin).toEqual(origin);
      expect(snapshot.snapshotSequence).toBe(SHELL_SNAPSHOT.snapshotSequence);

      const key = cacheId(ENVIRONMENT_ID, "shell", "snapshot");
      const encoded = JSON.parse(memory.values.get(key)!);
      memory.values.set(key, JSON.stringify({ ...encoded, schemaVersion: 3 }));
      expect(yield* store.loadShell(ENVIRONMENT_ID)).toEqual(Option.none());
      expect(memory.values.has(key)).toBe(false);
    }),
  );

  it.effect("returns cached threads before their pull request links, which load after", () =>
    Effect.gen(function* () {
      const memory = makeDatabase();
      const store = yield* make().pipe(
        Effect.provideService(MobileDatabase.MobileDatabase, memory.database),
      );
      const link: ThreadPullRequestLink = {
        host: "github.com",
        repository: "goat-si/goat",
        number: 42,
        url: "https://github.com/goat-si/goat/pull/42",
        source: "agent",
        linkedAt: "2026-07-29T12:00:00.000Z",
        snapshot: null,
        stack: null,
      };
      const linked = { ...SHELL_SNAPSHOT.threads[0]!, pullRequests: [link] };
      const unlinked = { ...SHELL_SNAPSHOT.threads[0]!, id: ThreadId.make("thread-2") };
      yield* store.saveShell(ENVIRONMENT_ID, {
        ...SHELL_SNAPSHOT,
        threads: [linked, unlinked],
      });

      const shell = Option.getOrThrow(yield* store.loadShell(ENVIRONMENT_ID));
      expect(shell.threads.map((thread) => thread.pullRequests)).toEqual([undefined, undefined]);
      const links = yield* Effect.forkChild(shell.loadPullRequests!);
      yield* TestClock.adjust("1 millis");
      expect([...(yield* Fiber.join(links))]).toEqual([[THREAD_ID, [link]]]);
    }),
  );

  it.effect("keeps cached threads when their pull request links cannot be read", () => {
    const messages: Array<unknown> = [];
    const logger = Logger.make(({ message }) => {
      messages.push(message);
    });
    return Effect.gen(function* () {
      const memory = makeDatabase();
      const store = yield* make().pipe(
        Effect.provideService(MobileDatabase.MobileDatabase, memory.database),
      );
      const link: ThreadPullRequestLink = {
        host: "github.com",
        repository: "goat-si/goat",
        number: 5,
        url: "https://github.com/goat-si/goat/pull/5",
        source: "agent",
        linkedAt: "2026-07-29T12:00:00.000Z",
        snapshot: null,
        stack: null,
      };
      const readable = {
        ...SHELL_SNAPSHOT.threads[0]!,
        id: ThreadId.make("thread-2"),
        pullRequests: [link],
      };
      yield* store.saveShell(ENVIRONMENT_ID, {
        ...SHELL_SNAPSHOT,
        threads: [SHELL_SNAPSHOT.threads[0]!, readable],
      });
      const id = cacheId(ENVIRONMENT_ID, "shell", "snapshot");
      const payload = JSON.parse(memory.values.get(id)!);
      payload.snapshot.threads[0].pullRequests = [{ number: -1 }];
      memory.values.set(id, JSON.stringify(payload));

      const shell = Option.getOrThrow(yield* store.loadShell(ENVIRONMENT_ID));
      expect(shell.threads.map((thread) => thread.id)).toEqual([THREAD_ID, readable.id]);
      const links = yield* Effect.forkChild(shell.loadPullRequests!);
      yield* TestClock.adjust("1 millis");
      expect([...(yield* Fiber.join(links))]).toEqual([[readable.id, [link]]]);
      expect(messages).toHaveLength(1);
      expect(memory.removed).toEqual([]);
    }).pipe(Effect.provide(Logger.layer([logger], { mergeWithExisting: false })));
  });

  it.effect("deletes a corrupt cache record and treats it as a miss", () =>
    Effect.gen(function* () {
      const memory = makeDatabase();
      const store = yield* make().pipe(
        Effect.provideService(MobileDatabase.MobileDatabase, memory.database),
      );
      const id = cacheId(ENVIRONMENT_ID, "vcs-refs", "/repo");
      memory.values.set(id, "{not-json");

      expect(yield* store.loadVcsRefs(ENVIRONMENT_ID, "/repo")).toEqual(Option.none());
      expect(memory.removed).toEqual([id]);
    }),
  );

  it.effect(
    "runs throttled LRU pruning on saveShell/saveThread protecting pinned, needs_you, and outbox keys without failing saves on prune error",
    () =>
      Effect.gen(function* () {
        const pruneCalls: Array<MobileDatabase.PruneLruCacheOptions | undefined> = [];
        let failNextPrune = false;
        const base = makeDatabase();
        const database = MobileDatabase.MobileDatabase.of({
          ...base.database,
          pruneLruCache: (options) =>
            Effect.suspend(() => {
              pruneCalls.push(options);
              if (failNextPrune) {
                return Effect.fail(
                  new MobileDatabase.MobileDatabaseError({
                    operation: "prune-lru-cache",
                    cause: new Error("simulated prune failure"),
                  }),
                );
              }
              return Effect.succeed({
                evictedThreads: 0,
                evictedOtherRows: 0,
                remainingThreads: 1,
                remainingBytes: 128,
              });
            }),
        });

        const store = yield* make({
          pruneEveryWrites: 2,
          pruneIntervalMs: 60_000,
          getProtectedThreadKeys: () => ({
            pinnedBotThreadKeys: [`${ENVIRONMENT_ID}:bot-pinned`],
            queuedOutboxThreadKeys: [`${ENVIRONMENT_ID}:outbox-thread`],
          }),
        }).pipe(Effect.provideService(MobileDatabase.MobileDatabase, database));

        const needsYouThread = {
          ...SHELL_SNAPSHOT.threads[0]!,
          id: ThreadId.make("needs-you-thread"),
          hasActionableProposedPlan: true,
        };
        const pinnedThread = {
          ...SHELL_SNAPSHOT.threads[0]!,
          id: ThreadId.make("pinned-thread"),
          pinnedAt: NOW,
        };

        // Write #1 (saveShell): below throttle threshold -> no prune yet.
        yield* store.saveShell(ENVIRONMENT_ID, {
          ...SHELL_SNAPSHOT,
          threads: [needsYouThread, pinnedThread],
        });
        expect(pruneCalls).toHaveLength(0);

        // Write #2 (saveThread): hits pruneEveryWrites = 2 -> triggers prune with all protected keys.
        yield* store.saveThread(ENVIRONMENT_ID, THREAD_SNAPSHOT);
        expect(pruneCalls).toHaveLength(1);
        expect(pruneCalls[0]?.maxBytes).toBe(MobileDatabase.SQLITE_LRU_MAX_BYTES);
        expect(pruneCalls[0]?.maxThreads).toBe(MobileDatabase.SQLITE_LRU_MAX_THREADS);
        expect(pruneCalls[0]?.protectedThreadKeys?.has(`${ENVIRONMENT_ID}:bot-pinned`)).toBe(true);
        expect(pruneCalls[0]?.protectedThreadKeys?.has(`${ENVIRONMENT_ID}:outbox-thread`)).toBe(
          true,
        );
        expect(pruneCalls[0]?.protectedThreadKeys?.has(`${ENVIRONMENT_ID}:needs-you-thread`)).toBe(
          true,
        );
        expect(pruneCalls[0]?.protectedThreadKeys?.has(`${ENVIRONMENT_ID}:pinned-thread`)).toBe(
          true,
        );

        // Primary saves must succeed even if a subsequent throttled prune errors.
        failNextPrune = true;
        yield* store.saveThread(ENVIRONMENT_ID, THREAD_SNAPSHOT);
        yield* store.saveThread(ENVIRONMENT_ID, THREAD_SNAPSHOT);
        expect(pruneCalls).toHaveLength(2);
        expect(Option.isSome(yield* store.loadThread(ENVIRONMENT_ID, THREAD_ID))).toBe(true);
      }),
  );

  it.effect(
    "hydrates paginated L2 cached thread tail pages via loadTailCachePage and removes corrupt rows",
    () =>
      Effect.gen(function* () {
        const base = makeDatabase();
        const timestamps = new Map<string, number>();
        let clock = 1_700_000_000_000;
        const database = MobileDatabase.MobileDatabase.of({
          ...base.database,
          saveCache: (environmentId, kind, cacheKey, schemaVersion, payload) =>
            base.database.saveCache(environmentId, kind, cacheKey, schemaVersion, payload).pipe(
              Effect.tap(() =>
                Effect.sync(() => {
                  clock += 100;
                  timestamps.set(cacheId(environmentId, kind, cacheKey), clock);
                }),
              ),
            ),
          loadTailCachePage: (input) =>
            Effect.sync(() => {
              const limit = Math.min(
                MobileDatabase.SQLITE_TAIL_PAGE_LIMIT,
                input.limit ?? MobileDatabase.SQLITE_TAIL_PAGE_LIMIT,
              );
              const rows: Array<MobileDatabase.TailCachePageRow> = [];
              for (const [key, payload] of base.values.entries()) {
                const [envId, kind, ...rest] = key.split(":");
                const cacheKey = rest.join(":");
                if (kind !== input.kind) continue;
                if (input.environmentId !== undefined && envId !== input.environmentId) continue;
                const updatedAt = timestamps.get(key) ?? 0;
                if (input.beforeUpdatedAt !== undefined && updatedAt >= input.beforeUpdatedAt) {
                  continue;
                }
                rows.push({
                  environmentId: envId as EnvironmentId,
                  cacheKey,
                  payload,
                  updatedAt,
                });
              }
              rows.sort(
                (left, right) =>
                  right.updatedAt - left.updatedAt || right.cacheKey.localeCompare(left.cacheKey),
              );
              return rows.slice(0, limit);
            }),
        });

        const store = yield* make().pipe(
          Effect.provideService(MobileDatabase.MobileDatabase, database),
        );

        for (let index = 1; index <= 3; index += 1) {
          const id = ThreadId.make(`tail-thread-${index}`);
          yield* store.saveThread(ENVIRONMENT_ID, {
            ...THREAD_SNAPSHOT,
            projection: {
              ...THREAD_SNAPSHOT.projection,
              thread: { ...THREAD_SNAPSHOT.projection.thread, id, title: `Tail ${index}` },
            },
          });
        }
        // Inject a corrupt newest thread row to verify cleanup during tail hydration.
        const corruptKey = cacheId(ENVIRONMENT_ID, "thread", "corrupt-tail");
        base.values.set(corruptKey, "{corrupt");
        timestamps.set(corruptKey, clock + 1_000);

        const page1 = yield* hydrateCachedThreadTailPage({
          environmentId: ENVIRONMENT_ID,
          limit: 2,
        }).pipe(Effect.provideService(MobileDatabase.MobileDatabase, database));

        // Corrupt row was evicted; valid newest row returned.
        expect(base.values.has(corruptKey)).toBe(false);
        expect(page1.entries.map((entry) => entry.threadId)).toEqual([
          ThreadId.make("tail-thread-3"),
        ]);
        expect(page1.nextBeforeUpdatedAt).not.toBeNull();

        const page2 = yield* hydrateCachedThreadTailPage({
          environmentId: ENVIRONMENT_ID,
          limit: 2,
          beforeUpdatedAt: page1.nextBeforeUpdatedAt!,
        }).pipe(Effect.provideService(MobileDatabase.MobileDatabase, database));

        expect(page2.entries.map((entry) => entry.threadId)).toEqual([
          ThreadId.make("tail-thread-2"),
          ThreadId.make("tail-thread-1"),
        ]);
        expect(page2.hasMore).toBe(true);
      }),
  );

  it.effect(
    "protects queued outbox threads and pinned bots from SQLite LRU eviction in the default layer",
    () =>
      Effect.gen(function* () {
        resetHotShellStoreForTests();
        const outboxThreadId = ThreadId.make("outbox-protected-thread");
        const outboxKey = `${ENVIRONMENT_ID}:${outboxThreadId}`;
        appAtomRegistry.set(threadOutboxManager.queuedMessagesByThreadKeyAtom, {
          [outboxKey]: [
            {
              environmentId: ENVIRONMENT_ID,
              threadId: outboxThreadId,
              messageId: MessageId.make("msg-outbox-1"),
              commandId: CommandId.make("cmd-outbox-1"),
              text: "Offline follow-up",
              attachments: [],
              createdAt: "2026-07-29T12:00:00.000Z",
            },
          ],
          [`${ENVIRONMENT_ID}:empty-queue`]: [],
        });
        writeHotShellSnapshotSync({
          schemaVersion: HOT_SHELL_SCHEMA_VERSION,
          savedAt: 1_700_000_000_000,
          lastRoute: null,
          activeMachineId: String(ENVIRONMENT_ID),
          machines: [],
          cards: [
            {
              environmentId: String(ENVIRONMENT_ID),
              threadId: "pinned-hot-card",
              projectId: String(PROJECT_ID),
              title: "Pinned Card",
              status: "pinned",
              updatedAtMs: 1_700_000_000_000,
            },
          ],
          pinnedBots: [
            {
              environmentId: String(ENVIRONMENT_ID),
              botId: "pinned-bot-1",
              name: "Ops Bot",
              pinned: true,
              unreadCount: 0,
            },
            {
              environmentId: String(ENVIRONMENT_ID),
              botId: "unpinned-bot-2",
              name: "Idle Bot",
              pinned: false,
              unreadCount: 0,
            },
          ],
          inboxCounts: { needsYou: 0, unread: 0, pendingApprovals: 0 },
          cursors: {},
          composerDrafts: {},
          outboxCount: 1,
        });

        try {
          const collected = collectDefaultProtectedThreadKeys();
          expect(new Set(collected.queuedOutboxThreadKeys)).toEqual(new Set([outboxKey]));
          expect(new Set(collected.pinnedBotThreadKeys)).toEqual(
            new Set([`${ENVIRONMENT_ID}:pinned-bot-1`, `${ENVIRONMENT_ID}:pinned-hot-card`]),
          );

          const pruneCalls: Array<MobileDatabase.PruneLruCacheOptions | undefined> = [];
          const base = makeDatabase();
          const database = MobileDatabase.MobileDatabase.of({
            ...base.database,
            pruneLruCache: (options) =>
              Effect.sync(() => {
                pruneCalls.push(options);
                return {
                  evictedThreads: 0,
                  evictedOtherRows: 0,
                  remainingThreads: 1,
                  remainingBytes: 128,
                };
              }),
          });

          const store = yield* Persistence.EnvironmentCacheStore.pipe(
            Effect.provide(
              layer.pipe(Layer.provide(Layer.succeed(MobileDatabase.MobileDatabase, database))),
            ),
          );

          for (let index = 0; index < DEFAULT_PRUNE_EVERY_WRITES; index += 1) {
            yield* store.saveThread(ENVIRONMENT_ID, THREAD_SNAPSHOT);
          }

          expect(pruneCalls).toHaveLength(1);
          expect(pruneCalls[0]?.protectedThreadKeys?.has(outboxKey)).toBe(true);
          expect(
            pruneCalls[0]?.protectedThreadKeys?.has(`${ENVIRONMENT_ID}:pinned-bot-1`),
          ).toBe(true);
          expect(
            pruneCalls[0]?.protectedThreadKeys?.has(`${ENVIRONMENT_ID}:pinned-hot-card`),
          ).toBe(true);
          expect(
            pruneCalls[0]?.protectedThreadKeys?.has(`${ENVIRONMENT_ID}:unpinned-bot-2`),
          ).toBe(false);
          expect(
            pruneCalls[0]?.protectedThreadKeys?.has(`${ENVIRONMENT_ID}:empty-queue`),
          ).toBe(false);
        } finally {
          appAtomRegistry.set(threadOutboxManager.queuedMessagesByThreadKeyAtom, {});
          resetHotShellStoreForTests();
        }
      }),
  );
});

describe("mobile cache write containment", () => {
  const provider: ServerProvider = {
    instanceId: ProviderInstanceId.make("codex"),
    driver: ProviderDriverKind.make("codex"),
    enabled: true,
    installed: true,
    version: "1.0.0",
    status: "ready",
    auth: { status: "authenticated" },
    checkedAt: "2026-01-01T00:00:00.000Z",
    models: [{ slug: "luna", name: "GPT-6-Luna", isCustom: false, isDefault: true, capabilities: null }],
    slashCommands: [],
    skills: [],
  };
  const serverConfig = (providers: ReadonlyArray<ServerProvider>): ServerConfig => ({
    environment: {
      environmentId: ENVIRONMENT_ID,
      label: "Test",
      platform: { os: "darwin", arch: "arm64" },
      serverVersion: "0.0.0-test",
      capabilities: { repositoryIdentity: true, connectionProbe: true },
    },
    auth: {
      policy: "loopback-browser",
      bootstrapMethods: ["one-time-token"],
      sessionMethods: ["browser-session-cookie", "bearer-access-token"],
      sessionCookieName: "goat_session",
    },
    cwd: "/tmp/workspace",
    keybindingsConfigPath: "/tmp/workspace/keybindings.json",
    keybindings: [],
    issues: [],
    providers,
    availableEditors: [],
    observability: {
      logsDirectoryPath: "/tmp/logs",
      localTracingEnabled: false,
      otlpTracesEnabled: false,
      otlpMetricsEnabled: false,
      otlpLogsEnabled: false,
    },
    settings: DEFAULT_SERVER_SETTINGS,
  });

  it.effect("does not cache a thread past 4 MiB and drops its stale copy", () =>
    Effect.gen(function* () {
      const memory = makeDatabase();
      const store = yield* make().pipe(Effect.provideService(MobileDatabase.MobileDatabase, memory.database));
      yield* store.saveThread(ENVIRONMENT_ID, THREAD_SNAPSHOT);
      const id = cacheId(ENVIRONMENT_ID, "thread", THREAD_ID);
      expect(memory.values.has(id)).toBe(true);

      const huge = threadSnapshotWithItems();
      const [inherited, local] = huge.projection.visibleTurnItems;
      const bigLocal = { ...local!, item: { ...local!.item, message: "x".repeat(THREAD_CACHE_MAX_PAYLOAD_BYTES) } };
      const oversized = {
        ...huge,
        projection: {
          ...huge.projection,
          turnItems: [bigLocal.item, ...huge.projection.turnItems.slice(1)],
          visibleTurnItems: [inherited!, bigLocal],
        },
      } as OrchestrationV2ThreadDetailSnapshot;
      yield* store.saveThread(ENVIRONMENT_ID, oversized);
      expect(memory.values.has(id)).toBe(false);
      expect(memory.removed).toContain(id);
    }),
  );

  it.effect("lets the latest write of a thread win and stops the one it overtook", () =>
    Effect.gen(function* () {
      const memory = makeDatabase();
      let writes = 0;
      const database = MobileDatabase.MobileDatabase.of({
        ...memory.database,
        saveCache: (...args) => {
          writes += 1;
          return memory.database.saveCache(...args);
        },
      });
      const gate = Promise.withResolvers<void>();
      let scrolling = true;
      const store = yield* make({
        threadEncoding: {
          // The first save meets a scrolling list and waits; the second one does not.
          isScrolling: () => scrolling,
          waitHost: () => Effect.promise(() => gate.promise),
        },
      }).pipe(Effect.provideService(MobileDatabase.MobileDatabase, database));
      const older = yield* Effect.forkChild(store.saveThread(ENVIRONMENT_ID, THREAD_SNAPSHOT));
      yield* Effect.yieldNow;
      scrolling = false;
      const newer = { ...THREAD_SNAPSHOT, snapshotSequence: 9 };
      yield* store.saveThread(ENVIRONMENT_ID, newer);
      gate.resolve();
      yield* Fiber.join(older);
      expect(writes).toBe(1);
      expect(yield* store.loadThread(ENVIRONMENT_ID, THREAD_ID)).toEqual(Option.some(newer));
    }),
  );

  it.effect("reuses provider encodings of a re-sent server config", () =>
    Effect.gen(function* () {
      const memory = makeDatabase();
      const store = yield* make().pipe(Effect.provideService(MobileDatabase.MobileDatabase, memory.database));
      let reads = 0;
      const watched = new Proxy(provider, {
        get(target, key, receiver) {
          if (key === "models") reads += 1;
          return Reflect.get(target, key, receiver);
        },
      });
      const config = serverConfig([watched]);
      yield* store.saveServerConfig(ENVIRONMENT_ID, config);
      expect(reads).toBeGreaterThan(0);

      reads = 0;
      yield* store.saveServerConfig(ENVIRONMENT_ID, config);
      const changed = { ...config, cwd: "/tmp/other" };
      yield* store.saveServerConfig(ENVIRONMENT_ID, changed);
      expect(reads).toBe(0);
      expect(yield* store.loadServerConfig(ENVIRONMENT_ID)).toEqual(
        Option.some({ ...changed, providers: [provider] }),
      );
    }),
  );

  it.effect("trims storage after a prune, including the one-time auto-vacuum conversion", () =>
    Effect.gen(function* () {
      const memory = makeDatabase();
      const trims: Array<MobileDatabase.TrimStorageOptions | undefined> = [];
      const maintenance = {
        trim: () => Promise.resolve(),
        afterPrune: () => {
          trims.push({ convertAutoVacuum: true });
          return Promise.resolve();
        },
        onBackground: () => Promise.resolve(),
        noteWrite: () => Promise.resolve(),
      };
      const database = MobileDatabase.MobileDatabase.of({
        ...memory.database,
        pruneLruCache: () =>
          Effect.succeed({ evictedThreads: 1, evictedOtherRows: 0, remainingThreads: 0, remainingBytes: 0 }),
      });
      const store = yield* make({ pruneEveryWrites: 1, maintenance }).pipe(
        Effect.provideService(MobileDatabase.MobileDatabase, database),
      );
      yield* store.saveThread(ENVIRONMENT_ID, THREAD_SNAPSHOT);
      expect(trims).toEqual([{ convertAutoVacuum: true }]);
    }),
  );

  function trackedMaintenance() {
    const state = {
      clock: 1_000_000,
      hotShell: [] as Array<boolean>,
      client: [] as Array<boolean>,
      deferred: [] as Array<() => void>,
      gate: null as PromiseWithResolvers<void> | null,
      active: false,
    };
    const memory = makeDatabase();
    const maintenance = makeCacheStorageMaintenance(
      MobileDatabase.MobileDatabase.of({
        ...memory.database,
        trimStorage: (options) =>
          Effect.promise(async () => {
            state.client.push(options?.convertAutoVacuum === true);
            if (state.gate !== null) await state.gate.promise;
            return { checkpointBusy: false, vacuumedPages: 0, convertedAutoVacuum: false };
          }),
      }),
      {
        now: () => state.clock,
        trimHotShell: (options) => void state.hotShell.push(options.convertAutoVacuum),
        defer: (task) => void state.deferred.push(task),
        isAppActive: () => state.active,
      },
    );
    return { state, maintenance };
  }

  it("trims after the background flush, queues the flushed writes' pass, and runs one follow-up", async () => {
    const { state, maintenance } = trackedMaintenance();
    const background = maintenance.onBackground();
    // Inactive then background on iOS: the second is throttled.
    void maintenance.onBackground();
    // Nothing runs until the rest of the flush (the cursor flush) has run.
    expect(state.deferred).toHaveLength(1);
    expect(state.hotShell).toEqual([]);
    state.gate = Promise.withResolvers<void>();
    state.deferred.shift()!();
    // The small hot-shell file may be rebuilt on the way out.
    expect(state.hotShell).toEqual([true]);
    // A write the flush started lands while that pass runs: its pass is queued, not dropped.
    state.clock += 1_000;
    const followUp = maintenance.noteWrite();
    state.gate.resolve();
    state.gate = null;
    await background;
    await followUp;
    expect(state.hotShell).toEqual([true, false]);
    expect(state.client).toEqual([false, false]);
    // One follow-up per background.
    await maintenance.noteWrite();
    expect(state.hotShell).toHaveLength(2);
    // Past the follow-up window a write trims nothing.
    state.clock += BACKGROUND_TRIM_MIN_INTERVAL_MS;
    const again = maintenance.onBackground();
    state.deferred.shift()!();
    await again;
    state.clock += BACKGROUND_TRIM_FOLLOW_UP_MS + 1;
    await maintenance.noteWrite();
    expect(state.hotShell).toHaveLength(3);
  });

  it("runs the synchronous hot-shell trim after a prune at most every 10 minutes", async () => {
    const { state, maintenance } = trackedMaintenance();
    await maintenance.afterPrune();
    expect(state.hotShell).toEqual([false]);
    expect(state.client).toEqual([true]);
    state.clock += 60_000;
    await maintenance.afterPrune();
    expect(state.hotShell).toHaveLength(1);
    expect(state.client).toEqual([true, true]);
    // An explicit trim always includes the hot shell.
    await maintenance.trim();
    expect(state.hotShell).toHaveLength(2);
    state.clock += HOT_SHELL_TRIM_AFTER_PRUNE_MIN_INTERVAL_MS;
    await maintenance.afterPrune();
    expect(state.hotShell).toHaveLength(3);
  });

  it("merges passes asked for while one runs into one trailing pass", async () => {
    const { state, maintenance } = trackedMaintenance();
    state.gate = Promise.withResolvers<void>();
    const first = maintenance.trim();
    const second = maintenance.afterPrune();
    const third = maintenance.trim({ convertAutoVacuum: true });
    state.gate.resolve();
    state.gate = null;
    await Promise.all([first, second, third]);
    expect(state.client).toEqual([false, true]);
    expect(state.hotShell).toEqual([false, true]);
  });

  it.effect("never writes a thread back after a removal or after a newer save overtook it", () =>
    Effect.gen(function* () {
      const memory = makeDatabase();
      const written: Array<number> = [];
      const database = MobileDatabase.MobileDatabase.of({
        ...memory.database,
        saveCache: (environmentId, kind, cacheKey, schemaVersion, payload) => {
          written.push(JSON.parse(payload).snapshot.snapshotSequence);
          return memory.database.saveCache(environmentId, kind, cacheKey, schemaVersion, payload);
        },
      });
      const gates: Array<PromiseWithResolvers<void>> = [];
      let scrollingChecks = 0;
      const store = yield* make({
        threadEncoding: {
          now: () => 0,
          // Each save marked "scrolling" waits once on its own gate.
          isScrolling: () => {
            if (scrollingChecks === 0) return false;
            scrollingChecks -= 1;
            return true;
          },
          waitHost: (ms) => {
            if (ms === 0) return Effect.void;
            const gate = Promise.withResolvers<void>();
            gates.push(gate);
            return Effect.promise(() => gate.promise);
          },
        },
      }).pipe(Effect.provideService(MobileDatabase.MobileDatabase, database));
      const at = (snapshotSequence: number) => ({ ...THREAD_SNAPSHOT, snapshotSequence });

      // A paused, B written, C paused; A then C resume: A never writes.
      scrollingChecks = 1;
      const a = yield* Effect.forkChild(store.saveThread(ENVIRONMENT_ID, at(1)));
      yield* Effect.yieldNow;
      yield* store.saveThread(ENVIRONMENT_ID, at(2));
      scrollingChecks = 1;
      const c = yield* Effect.forkChild(store.saveThread(ENVIRONMENT_ID, at(3)));
      yield* Effect.yieldNow;
      gates[0]!.resolve();
      yield* Fiber.join(a);
      gates[1]!.resolve();
      yield* Fiber.join(c);
      expect(written).toEqual([2, 3]);
      expect(yield* store.loadThread(ENVIRONMENT_ID, THREAD_ID)).toEqual(Option.some(at(3)));

      // A save paused when the thread is removed does not bring it back.
      written.length = 0;
      scrollingChecks = 1;
      const paused = yield* Effect.forkChild(store.saveThread(ENVIRONMENT_ID, at(4)));
      yield* Effect.yieldNow;
      yield* store.removeThread(ENVIRONMENT_ID, THREAD_ID);
      gates[2]!.resolve();
      yield* Fiber.join(paused);
      expect(written).toEqual([]);
      expect(yield* store.loadThread(ENVIRONMENT_ID, THREAD_ID)).toEqual(Option.none());
    }),
  );

  it.effect("registers the trim with the app's background flush for the layer's lifetime", () =>
    Effect.gen(function* () {
      const calls: Array<string> = [];
      const maintenance = {
        trim: () => {
          calls.push("trim");
          return Promise.resolve();
        },
        afterPrune: () => Promise.resolve(),
        onBackground: () => {
          calls.push("background");
          return Promise.resolve();
        },
        noteWrite: () => Promise.resolve(),
      };
      yield* Effect.scoped(
        Effect.gen(function* () {
          yield* installCacheStorageMaintenance(maintenance);
          flushGoat2CursorPersistenceSync();
          yield* Effect.promise(() => trimMobileCacheStorage());
        }),
      );
      flushGoat2CursorPersistenceSync();
      yield* Effect.promise(() => trimMobileCacheStorage());
      expect(calls).toEqual(["background", "trim"]);
    }),
  );


  it("never rebuilds the hot-shell file while the app is in the foreground", async () => {
    const { state, maintenance } = trackedMaintenance();
    // A flush while the app stays active (or a deferred pass that runs after it came back).
    state.active = true;
    const background = maintenance.onBackground();
    state.deferred.shift()!();
    await background;
    expect(state.hotShell).toEqual([false]);
  });

  describe("thread rows ordered through database completion", () => {
    const at = (snapshotSequence: number) => ({ ...THREAD_SNAPSHOT, snapshotSequence });
    function gatedFirstWrite(gate: "saveCache" | "removeCache", heldCall = 1) {
      const memory = makeDatabase();
      const held = Promise.withResolvers<void>();
      const sent = Promise.withResolvers<void>();
      let calls = 0;
      const hold = <A, E>(effect: Effect.Effect<A, E>) => {
        calls += 1;
        if (calls !== heldCall) return effect;
        // The native side took the call but has not run it yet.
        return Effect.promise(() => {
          sent.resolve();
          return held.promise;
        }).pipe(Effect.andThen(effect));
      };
      const database = MobileDatabase.MobileDatabase.of({
        ...memory.database,
        ...(gate === "saveCache"
          ? { saveCache: (...args) => hold(memory.database.saveCache(...args)) }
          : { removeCache: (...args) => hold(memory.database.removeCache(...args)) }),
      });
      return { database, held, sent };
    }

    for (const [name, act, expected] of [
      ["a removal", (store: Persistence.EnvironmentCacheStore["Service"]) => store.removeThread(ENVIRONMENT_ID, THREAD_ID), Option.none()],
      ["an environment clear", (store: Persistence.EnvironmentCacheStore["Service"]) => store.clear(ENVIRONMENT_ID), Option.none()],
      ["a newer save", (store: Persistence.EnvironmentCacheStore["Service"]) => store.saveThread(ENVIRONMENT_ID, at(2)), Option.some(at(2))],
    ] as const) {
      it.effect("an older write still in the database's hands never lands after " + name, () =>
        Effect.gen(function* () {
          const { database, held, sent } = gatedFirstWrite("saveCache");
          const store = yield* make().pipe(Effect.provideService(MobileDatabase.MobileDatabase, database));
          const older = yield* Effect.forkChild(store.saveThread(ENVIRONMENT_ID, at(1)));
          yield* Effect.promise(() => sent.promise);
          const later = yield* Effect.forkChild(act(store));
          for (let turn = 0; turn < 5; turn += 1) yield* Effect.yieldNow;
          held.resolve();
          yield* Fiber.join(older);
          yield* Fiber.join(later);
          expect(yield* store.loadThread(ENVIRONMENT_ID, THREAD_ID)).toEqual(expected);
        }),
      );
    }

    it.effect("a removal interrupted while it waits for an earlier write still removes the row", () =>
      Effect.gen(function* () {
        // The second write is held; the first stores the thread that is then removed.
        const { database, held, sent } = gatedFirstWrite("saveCache", 2);
        const other = ThreadId.make("other-thread");
        const store = yield* make().pipe(Effect.provideService(MobileDatabase.MobileDatabase, database));
        const otherSnapshot = {
          ...THREAD_SNAPSHOT,
          projection: { ...THREAD_SNAPSHOT.projection, thread: { ...THREAD_SNAPSHOT.projection.thread, id: other } },
        };
        yield* store.saveThread(ENVIRONMENT_ID, otherSnapshot);
        expect(Option.isSome(yield* store.loadThread(ENVIRONMENT_ID, other))).toBe(true);
        const holding = yield* Effect.forkChild(store.saveThread(ENVIRONMENT_ID, at(1)));
        yield* Effect.promise(() => sent.promise);
        const removal = yield* Effect.forkChild(store.removeThread(ENVIRONMENT_ID, other));
        for (let turn = 0; turn < 5; turn += 1) yield* Effect.yieldNow;
        const interrupted = yield* Effect.forkChild(Fiber.interrupt(removal));
        held.resolve();
        yield* Fiber.join(holding);
        yield* Fiber.join(interrupted);
        expect(yield* store.loadThread(ENVIRONMENT_ID, other)).toEqual(Option.none());
      }),
    );

    it.effect("an oversized save's delete never lands after a newer save", () =>
      Effect.gen(function* () {
        const { database, held, sent } = gatedFirstWrite("removeCache");
        const store = yield* make().pipe(Effect.provideService(MobileDatabase.MobileDatabase, database));
        const huge = threadSnapshotWithItems();
        const [inherited, local] = huge.projection.visibleTurnItems;
        const bigLocal = { ...local!, item: { ...local!.item, message: "x".repeat(THREAD_CACHE_MAX_PAYLOAD_BYTES) } };
        const oversized = {
          ...huge,
          projection: {
            ...huge.projection,
            turnItems: [bigLocal.item, ...huge.projection.turnItems.slice(1)],
            visibleTurnItems: [inherited!, bigLocal],
          },
        } as OrchestrationV2ThreadDetailSnapshot;
        const older = yield* Effect.forkChild(store.saveThread(ENVIRONMENT_ID, oversized));
        yield* Effect.promise(() => sent.promise);
        const newer = yield* Effect.forkChild(store.saveThread(ENVIRONMENT_ID, at(2)));
        for (let turn = 0; turn < 5; turn += 1) yield* Effect.yieldNow;
        held.resolve();
        yield* Fiber.join(older);
        yield* Fiber.join(newer);
        expect(yield* store.loadThread(ENVIRONMENT_ID, THREAD_ID)).toEqual(Option.some(at(2)));
      }),
    );
  });
});

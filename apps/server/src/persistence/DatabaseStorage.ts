import {
  HostMaintenanceError,
  MEMORY_STORE_BUDGET_BYTES,
  type DatabaseStorageStatus,
  type HostStorageCompactionResult,
  type HostStorageHealth,
} from "@goat/contracts";
import * as Clock from "effect/Clock";
import * as Context from "effect/Context";
import * as DateTime from "effect/DateTime";
import * as Deferred from "effect/Deferred";
import * as Duration from "effect/Duration";
import * as Effect from "effect/Effect";
import * as Equal from "effect/Equal";
import * as FileSystem from "effect/FileSystem";
import * as Layer from "effect/Layer";
import * as Metric from "effect/Metric";
import * as Path from "effect/Path";
import * as Ref from "effect/Ref";
import * as Schedule from "effect/Schedule";
import * as Stream from "effect/Stream";
import * as SubscriptionRef from "effect/SubscriptionRef";
import * as SqlClient from "effect/sql/SqlClient";

import { resolveHostCliCommand } from "../cli/invocation.ts";
import * as ServerConfig from "../config.ts";
import * as Metrics from "../observability/Metrics.ts";
import * as ProjectionMaintenance from "../orchestration-v2/ProjectionMaintenance.ts";
import * as ThreadHistoryArchive from "../orchestration-v2/ThreadHistoryArchive.ts";
import { forkParked } from "../serverActivation.ts";
import * as Settings from "../serverSettings.ts";

// Bound each reclaim pass to one minute of churn.
const RECLAIM_PAGES_PER_PASS = 1024;
const COMPACTION_INTERVAL = Duration.hours(6);
/** The memory store's own sample, so its pages are measured once, by the memory worker. */
const memoryStoreTotal = Metric.withAttributes(Metrics.memoryStoreBytes, { area: "total" });

export class DatabaseStorage extends Context.Service<
  DatabaseStorage,
  {
    /** Return free pages to the filesystem on databases with incremental auto_vacuum. */
    readonly reclaim: Effect.Effect<void>;
    /** Current file accounting, re-published after each maintenance pass. Null until first read. */
    readonly status: Stream.Stream<DatabaseStorageStatus | null>;
    /** Memory versus history, for host status. Null until the first pass. */
    readonly health: Effect.Effect<HostStorageHealth | null>;
    /** Runs the scheduled history compaction now. A call while one runs waits for that run. */
    readonly compactNow: Effect.Effect<HostStorageHealth, HostMaintenanceError>;
  }
>()("goat/persistence/DatabaseStorage") {}

// Deleted events have newer retained replacements; old cursors replay to the same state.
const make = Effect.gen(function* () {
  const sql = yield* SqlClient.SqlClient;
  const maintenance = yield* ProjectionMaintenance.ProjectionMaintenanceV2;
  const archive = yield* ThreadHistoryArchive.ThreadHistoryArchive;
  const settings = yield* Settings.ServerSettingsService;
  const config = yield* ServerConfig.ServerConfig;
  const fs = yield* FileSystem.FileSystem;
  const path = yield* Path.Path;
  const statusRef = yield* SubscriptionRef.make<DatabaseStorageStatus | null>(null);
  const healthRef = yield* Ref.make<HostStorageHealth | null>(null);
  const compaction = yield* Ref.make<{
    readonly since: string | null;
    readonly last: HostStorageCompactionResult | null;
    readonly running: Deferred.Deferred<HostStorageHealth, HostMaintenanceError> | null;
  }>({ since: null, last: null, running: null });

  // The notice shows host-shell quoting verbatim; desktop needs its launcher because goat is absent from PATH.
  const { command: compactCommand } = yield* resolveHostCliCommand("doctor", [
    "--base-dir",
    config.baseDir,
  ]);
  // doctor --base-dir targets userdata, not implicit dev homes; suppress status to avoid touching the live install.
  const doctorTargetsThisDatabase =
    path.resolve(config.dbPath) ===
    path.resolve(config.baseDir, "userdata", path.basename(config.dbPath));
  // Only VACUUM changes these, and doctor refuses to VACUUM while a server has the database open.
  let layout: { readonly pageSize: number; readonly incrementalVacuum: boolean } | undefined;
  const readLayout = Effect.suspend(() =>
    layout !== undefined
      ? Effect.succeed(layout)
      : Effect.gen(function* () {
          const size = yield* sql<{ readonly page_size: number }>`PRAGMA page_size`;
          const mode = yield* sql<{ readonly auto_vacuum: number }>`PRAGMA auto_vacuum`;
          layout = {
            pageSize: size[0]?.page_size ?? 0,
            incrementalVacuum: mode[0]?.auto_vacuum === 2,
          };
          return layout;
        }),
  );
  const nowIso = Effect.map(DateTime.now, DateTime.formatIso);

  const readHealth = Effect.gen(function* () {
    const pages = yield* sql<{ readonly page_count: number }>`PRAGMA page_count`;
    const free = yield* sql<{ readonly freelist_count: number }>`PRAGMA freelist_count`;
    const { pageSize } = yield* readLayout;
    const databaseBytes = (pages[0]?.page_count ?? 0) * pageSize;
    const reclaimableBytes = (free[0]?.freelist_count ?? 0) * pageSize;
    // Every memory btree holds at least one page, so zero means no sample has been taken yet.
    const sampled = (yield* Metric.value(memoryStoreTotal)).value;
    const memoryBytes = sampled > 0 ? sampled : null;
    const { since, last } = yield* Ref.get(compaction);
    // Either failing leaves its fields out; the file accounting still stands.
    const budget = yield* settings.getSettings.pipe(
      Effect.map((current) => current.storageCleanup.historyBudgetBytes),
      Effect.orElseSucceed(() => null),
    );
    const archived = yield* archive.stats.pipe(Effect.orElseSucceed(() => null));
    const health: HostStorageHealth = {
      databaseBytes,
      memoryBytes,
      memoryBudgetBytes: MEMORY_STORE_BUDGET_BYTES,
      historyBytes: Math.max(0, databaseBytes - reclaimableBytes - (memoryBytes ?? 0)),
      ...(budget === null ? {} : { historyBudgetBytes: budget }),
      ...(archived === null
        ? {}
        : { archivedThreads: archived.threads, archiveBytes: archived.fileBytes }),
      reclaimableBytes,
      measuredAt: yield* nowIso,
      ...(since === null ? {} : { compactingSince: since }),
      ...(last === null ? {} : { lastCompaction: last }),
    };
    yield* Ref.set(healthRef, health);
    return health;
  });

  const publishStatus = Effect.gen(function* () {
    yield* readHealth;
    if (!doctorTargetsThisDatabase) return;
    const { pageSize, incrementalVacuum } = yield* readLayout;
    const pages = yield* sql<{ readonly page_count: number }>`PRAGMA page_count`;
    const free = yield* sql<{ readonly freelist_count: number }>`PRAGMA freelist_count`;
    const archived = yield* archive.stats;
    const next: DatabaseStorageStatus = {
      databaseBytes: (pages[0]?.page_count ?? 0) * pageSize,
      reclaimableBytes: (free[0]?.freelist_count ?? 0) * pageSize,
      incrementalVacuumEnabled: incrementalVacuum,
      compactCommand,
      archivedThreads: archived.threads,
      archiveBytes: archived.fileBytes,
    };
    // Every set reaches each open Storage page; most passes change nothing.
    if (!Equal.equals(yield* SubscriptionRef.get(statusRef), next)) {
      yield* SubscriptionRef.set(statusRef, next);
    }
  }).pipe(
    Effect.catch((cause) => Effect.logWarning("Database storage inspection failed", { cause })),
  );

  const reclaim = Effect.suspend(() => {
    let page = 0;
    return Effect.gen(function* () {
      if (!(yield* readLayout).incrementalVacuum) return;
      // The driver steps once per statement; incremental_vacuum frees one page per step. Yield between pages.
      for (; page < RECLAIM_PAGES_PER_PASS; page++) {
        const free = yield* sql<{ readonly freelist_count: number }>`PRAGMA freelist_count`;
        if ((free[0]?.freelist_count ?? 0) === 0) break;
        yield* sql`PRAGMA incremental_vacuum(1)`;
        yield* Effect.yieldNow;
      }
    }).pipe(
      Effect.ensuring(Effect.suspend(() => Effect.annotateCurrentSpan("db.reclaimed_pages", page))),
      Effect.catch((cause) => Effect.logWarning("Database space reclamation failed", { cause })),
      // The pass owns the span; tracing each page's two PRAGMAs floods the server trace.
      Effect.withTracerEnabled(false),
      Effect.withSpan("DatabaseStorage.reclaim"),
    );
  });

  // Even a pass that deletes nothing scans the event store. Persist completion
  // so restarting does not trigger another scan before the six-hour interval.
  const compactedAtPath = path.join(path.dirname(config.dbPath), "compacted-at");
  // Scheduled passes pace themselves; an on-demand pass runs unpaced because someone is waiting.
  const makePacer = Effect.gen(function* () {
    let sliceStarted = yield* Clock.monotonicTimeNanos;
    return Effect.gen(function* () {
      const elapsed = (yield* Clock.monotonicTimeNanos) - sliceStarted;
      if (elapsed < 25_000_000n) return;
      // Keep background maintenance at 10% duty, including pages that exceed the budget.
      yield* Effect.sleep((Number(elapsed) / 1_000_000) * 9);
      sliceStarted = yield* Clock.monotonicTimeNanos;
    });
  });
  const runCompaction = Effect.fn("DatabaseStorage.runCompaction")(
    function* (paced: boolean) {
      const before = yield* readHealth;
      yield* Ref.update(compaction, (state) => ({ ...state, since: before.measuredAt }));
      yield* readHealth;
      const betweenPages = paced ? yield* makePacer : Effect.void;
      const result = yield* maintenance.compactEventStore(betweenPages);
      const { storageCleanup } = yield* settings.getSettings;
      // Archiving whole idle threads first leaves trimming only what is still over budget.
      const archived = yield* archive.runPass({
        archiveAfterDays: storageCleanup.historyArchiveAfterDays,
        deleteAfterDays: storageCleanup.historyArchiveDeleteAfterDays,
        now: yield* Clock.currentTimeMillis,
      });
      if (archived.archivedThreads > 0 || archived.deletedArchives > 0) {
        yield* Effect.logInfo("Archived idle thread history", archived);
      }
      const history = yield* maintenance.boundHistory({
        budgetBytes: storageCleanup.historyBudgetBytes,
        now: yield* Clock.currentTimeMillis,
      });
      const completedAt = yield* Clock.currentTimeMillis;
      yield* fs.writeFileString(compactedAtPath, String(completedAt)).pipe(Effect.ignore);
      if (result.deletedEventCount > 0 || result.deletedReceiptCount > 0) {
        yield* Effect.logInfo("Compacted orchestration history", result);
      }
      if (history.trimmedRows > 0) {
        yield* Effect.logInfo("Bounded orchestration history", {
          ...history,
          budgetBytes: storageCleanup.historyBudgetBytes,
        });
      }
      yield* reclaim;
      const mode = yield* sql<{ readonly auto_vacuum: number }>`PRAGMA auto_vacuum`;
      const after = yield* readHealth;
      const last: HostStorageCompactionResult = {
        finishedAt: after.measuredAt,
        removedEvents: result.deletedEventCount,
        freedBytes: Math.max(0, before.databaseBytes - after.databaseBytes),
        needsOfflineCompaction: mode[0]?.auto_vacuum !== 2 && after.reclaimableBytes > 0,
      };
      yield* Ref.update(compaction, (state) => ({ ...state, last }));
    },
    Effect.ensuring(Ref.update(compaction, (state) => ({ ...state, since: null }))),
    Effect.andThen(publishStatus),
    Effect.andThen(Ref.get(healthRef)),
    Effect.flatMap((health) =>
      health === null
        ? Effect.fail(new HostMaintenanceError({ operation: "compact_storage", message: "" }))
        : Effect.succeed(health),
    ),
    Effect.mapError(
      (cause) =>
        new HostMaintenanceError({
          operation: "compact_storage",
          message:
            "Could not compact this machine's history" +
            (cause instanceof Error && cause.message.length > 0 ? ": " + cause.message : "."),
        }),
    ),
  );

  const runShared = (paced: boolean) =>
    Effect.uninterruptibleMask((restore) =>
      Effect.gen(function* () {
        const fresh = yield* Deferred.make<HostStorageHealth, HostMaintenanceError>();
        const joined = yield* Ref.modify(compaction, (state) =>
          state.running === null ? [null, { ...state, running: fresh }] : [state.running, state],
        );
        if (joined !== null) return yield* restore(Deferred.await(joined));
        const exit = yield* Effect.exit(restore(runCompaction(paced)));
        yield* Ref.update(compaction, (state) => ({ ...state, running: null }));
        yield* Deferred.done(fresh, exit);
        return yield* exit;
      }),
    );
  const compactNow = runShared(false);

  const compact = runShared(true).pipe(
    Effect.catch((cause) =>
      Effect.logWarning("Orchestration history compaction failed", { cause }),
    ),
  );
  const lastCompactedAt = yield* fs.readFileString(compactedAtPath).pipe(
    Effect.map(Number),
    Effect.orElseSucceed(() => Number.NaN),
  );
  const intervalMs = Duration.toMillis(COMPACTION_INTERVAL);
  const untilDueMs = Number.isFinite(lastCompactedAt)
    ? lastCompactedAt + intervalMs - (yield* Clock.currentTimeMillis)
    : 0;
  const firstCompactionDelay = Duration.millis(
    Math.min(intervalMs, Math.max(Duration.toMillis(Duration.minutes(1)), untilDueMs)),
  );

  yield* forkParked(
    Effect.sleep(firstCompactionDelay).pipe(
      Effect.andThen(
        compact.pipe(
          Effect.andThen(publishStatus),
          Effect.repeat(Schedule.spaced(COMPACTION_INTERVAL)),
        ),
      ),
    ),
  );
  yield* forkParked(
    publishStatus.pipe(
      Effect.andThen(Effect.sleep("1 minute")),
      Effect.andThen(
        reclaim.pipe(Effect.andThen(publishStatus), Effect.repeat(Schedule.spaced("1 minute"))),
      ),
    ),
  );

  return DatabaseStorage.of({
    reclaim,
    status: SubscriptionRef.changes(statusRef),
    health: Ref.get(healthRef),
    compactNow,
  });
});

export const layer = Layer.effect(DatabaseStorage, make);

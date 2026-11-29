import * as NodeServices from "@effect/platform-node/NodeServices";
// @effect-diagnostics-next-line nodeBuiltinImport:off -- match the archive file's SHA-256 checksum.
import * as NodeCrypto from "node:crypto";
import * as NodeZlib from "node:zlib";
import { assert, it } from "@effect/vitest";
import { EventId, ThreadId } from "@goat/contracts";
import * as DateTime from "effect/DateTime";
import * as Effect from "effect/Effect";
import * as FileSystem from "effect/FileSystem";
import * as Layer from "effect/Layer";
import * as Path from "effect/Path";
import * as Stream from "effect/Stream";
import * as SqlClient from "effect/sql/SqlClient";
import * as ServerConfig from "./config.ts";
import { idleThreadProjection, liveThreadShell } from "./mcp/McpToolAccess.testkit.ts";
import * as ThreadArchiveGate from "./orchestration-v2/ThreadArchiveGate.ts";
import * as ThreadHistoryArchive from "./orchestration-v2/ThreadHistoryArchive.ts";
import * as ThreadCommandExecutor from "./orchestration-v2/ThreadCommandExecutor.ts";
import * as ProjectionStore from "./orchestration-v2/ProjectionStore.ts";
import * as ThreadManagement from "./orchestration-v2/ThreadManagementService.ts";
import * as OrchestrationEventStore from "./persistence/OrchestrationEventStore.ts";
import * as SqlitePersistence from "./persistence/Sqlite.ts";
import { subscribeOrchestrationV2Thread } from "./ws.ts";

const layer = () =>
  Layer.mergeAll(
    ThreadHistoryArchive.layer,
    OrchestrationEventStore.layer,
    ProjectionStore.layer,
  ).pipe(
    Layer.provideMerge(ThreadCommandExecutor.layer),
    Layer.provide(
      Layer.succeed(
        ThreadArchiveGate.ThreadArchiveGate,
        ThreadArchiveGate.makeThreadArchiveGateSlot(),
      ),
    ),
    Layer.provideMerge(SqlitePersistence.layerMemory),
    Layer.provideMerge(ServerConfig.layerTest(process.cwd(), { prefix: "ws-archive-resume-" })),
    Layer.provideMerge(NodeServices.layer),
  );

const archiveResume = (options: {
  readonly oldArchive?: boolean;
  readonly corrupt?: boolean;
  readonly corruption?: "frames" | "compressed" | "line";
  readonly atWatermark?: boolean;
  readonly initial?: boolean;
  readonly restored?: boolean;
  readonly deleted?: boolean;
  readonly bounded?: boolean;
}) =>
  Effect.gen(function* () {
    const sql = yield* SqlClient.SqlClient;
    const archive = yield* ThreadHistoryArchive.ThreadHistoryArchive;
    const projections = yield* ProjectionStore.ProjectionStoreV2;
    const threadId = ThreadId.make("thread:archive-resume");
    const at = "2026-01-01T00:00:00.000Z";
    const date = DateTime.makeUnsafe(at);
    yield* projections.apply({
      id: EventId.make("event:archive-resume-thread"),
      type: "thread.created",
      threadId,
      occurredAt: date,
      payload: { ...idleThreadProjection(liveThreadShell(threadId)).thread, settledAt: date },
    });
    const item = {
      id: "archived-item",
      threadId,
      runId: null,
      nodeId: "archived-node",
      providerThreadId: null,
      providerTurnId: null,
      nativeItemRef: null,
      parentItemId: null,
      ordinal: 0,
      type: "command_execution",
      status: "completed",
      title: "archived command",
      input: "echo retained",
      output: "archived output",
      exitCode: 0,
      startedAt: at,
      completedAt: at,
      updatedAt: at,
    };
    yield* sql`INSERT INTO orchestration_v2_projection_turn_items
      (turn_item_id, thread_id, node_id, ordinal, type, status, updated_at, payload_json)
      VALUES ('archived-item', ${threadId}, 'archived-node', 0, 'command_execution', 'completed', ${at}, ${JSON.stringify(item)})`;
    const node = {
      id: "archived-node",
      threadId,
      runId: null,
      rootNodeId: "archived-node",
      parentNodeId: null,
      kind: "subagent",
      status: "completed",
      countsForRun: false,
      providerThreadId: null,
      providerTurnId: null,
      nativeItemRef: null,
      runtimeRequestId: null,
      checkpointScopeId: null,
      startedAt: at,
      completedAt: at,
    };
    yield* sql`INSERT INTO orchestration_v2_projection_nodes (node_id, thread_id, root_node_id, kind, status, started_at, completed_at, payload_json)
      VALUES ('archived-node', ${threadId}, 'archived-node', 'subagent', 'completed', ${at}, ${at}, ${JSON.stringify(node)})`;
    yield* sql`INSERT INTO orchestration_events
      (event_id, aggregate_kind, stream_id, stream_version, event_type, occurred_at, actor_kind, payload_json, metadata_json, application_event_version)
      VALUES ('archived-event', 'thread', ${threadId}, 1, 'turn-item.updated', ${at}, 'provider', '{}', '{}', 2)`;
    yield* sql`INSERT INTO orchestration_events
      (event_id, aggregate_kind, stream_id, stream_version, event_type, occurred_at, actor_kind, payload_json, metadata_json, application_event_version)
      VALUES ('archived-node-event', 'thread', ${threadId}, 2, 'node.updated', ${at}, 'provider', ${JSON.stringify(node)}, '{}', 2)`;
    yield* sql`INSERT INTO orchestration_events
      (event_id, aggregate_kind, stream_id, stream_version, event_type, occurred_at, actor_kind, payload_json, metadata_json, application_event_version)
      VALUES ('retained-event', 'thread', ${threadId}, 3, 'provider-session.detached', ${at}, 'server', ${JSON.stringify({ providerSessionId: "session", detachedAt: at })}, '{}', 2)`;
    yield* archive.runPass({
      archiveAfterDays: 30,
      deleteAfterDays: null,
      now: Date.parse("2026-03-01T00:00:00Z"),
    });
    assert.lengthOf(
      yield* sql`SELECT * FROM orchestration_v2_projection_turn_items WHERE thread_id = ${threadId}`,
      0,
    );
    if (options.oldArchive) {
      yield* sql`DELETE FROM orchestration_v2_thread_history_archive_watermarks WHERE thread_id = ${threadId}`;
    }
    if (options.restored) yield* archive.restore(threadId);
    if (options.deleted)
      yield* archive.runPass({
        archiveAfterDays: null,
        deleteAfterDays: 1,
        now: Date.parse("2026-03-03T00:00:00Z"),
      });
    if (options.corrupt || options.corruption) {
      const [row] = yield* sql<{
        readonly file_name: string;
      }>`SELECT file_name FROM orchestration_v2_thread_history_archives WHERE thread_id = ${threadId}`;
      const fs = yield* FileSystem.FileSystem;
      const path = yield* Path.Path;
      const config = yield* ServerConfig.ServerConfig;
      const archivePath = path.join(path.dirname(config.dbPath), "thread-archive", row!.file_name);
      if (options.corruption === "frames") {
        yield* sql`UPDATE orchestration_v2_thread_history_archives SET frames_json = 'invalid' WHERE thread_id = ${threadId}`;
      } else if (options.corruption) {
        const bytes =
          options.corruption === "line"
            ? NodeZlib.zstdCompressSync(Buffer.from("invalid\n"))
            : Buffer.from("broken archive");
        yield* fs.writeFile(archivePath, bytes);
        const hash = NodeCrypto.createHash("sha256").update(bytes).digest("hex");
        yield* sql`UPDATE orchestration_v2_thread_history_archives SET sha256 = ${hash}, frames_json = ${JSON.stringify([bytes.length])} WHERE thread_id = ${threadId}`;
      } else yield* fs.writeFileString(archivePath, "broken archive");
    }

    const subscription = subscribeOrchestrationV2Thread({
      threadId,
      ...(options.initial ? {} : { afterSequence: options.atWatermark ? 2 : 0 }),
      ...(options.bounded ? { acceptBoundedSnapshot: true } : {}),
      requestCompletionMarker: true,
    }).pipe(
      Effect.flatMap((stream) =>
        stream.pipe(
          Stream.takeUntil((item) => item.kind === "synchronized"),
          Stream.runCollect,
        ),
      ),
      Effect.provideService(ThreadManagement.ThreadManagementService, {
        ensureLegacyTranscript: () => Effect.void,
        getThreadSnapshot: () => projections.getThreadSnapshot(threadId),
        getThreadSnapshotWindow: (_threadId: ThreadId, window: { readonly rowLimit: number }) =>
          projections.getThreadSnapshotWindow(threadId, window),
        streamStoredEventsFrom: (input: { readonly onReady?: Effect.Effect<void> }) =>
          Stream.unwrap((input.onReady ?? Effect.void).pipe(Effect.as(Stream.never))),
      } as unknown as ThreadManagement.ThreadManagementService["Service"]),
    );
    if (options.corrupt || options.corruption) {
      const error = yield* Effect.flip(subscription);
      assert.equal(error._tag, "OrchestrationV2GetThreadProjectionError");
      return;
    }
    const items = yield* subscription;
    if (options.atWatermark) {
      assert.deepEqual(
        Array.from(items, (item) => item.kind),
        ["event", "synchronized"],
      );
      assert.lengthOf(
        yield* sql`SELECT * FROM orchestration_v2_thread_history_archives WHERE thread_id = ${threadId}`,
        1,
      );
      return;
    }
    assert.deepEqual(
      Array.from(items, (item) => item.kind),
      ["snapshot", "synchronized"],
    );
    const snapshot = items[0];
    assert.equal(snapshot?.kind, "snapshot");
    if (snapshot?.kind === "snapshot") {
      assert.deepEqual(
        snapshot.projection.nodes.map((value) => value.id),
        ["archived-node"],
      );
      assert.deepInclude(snapshot.projection.nodes[0], { kind: "subagent", status: "completed" });
      assert.deepEqual(
        snapshot.projection.turnItems.map((value) => value.id),
        options.deleted ? [] : ["archived-item"],
      );
      if (!options.deleted)
        assert.deepInclude(snapshot.projection.turnItems[0], {
          type: "command_execution",
          input: "echo retained",
        });
    }
  }).pipe(Effect.provide(layer()));

it.effect("resume before archived history restores it before returning a snapshot", () =>
  archiveResume({}),
);
it.effect("resume restores older archives with no watermark", () =>
  archiveResume({ oldArchive: true }),
);
it.effect("resume fails when an archive cannot be restored", () =>
  archiveResume({ corrupt: true }),
);
it.effect("resume fails with a typed error for malformed archive frame metadata", () =>
  archiveResume({ corruption: "frames" }),
);
it.effect("resume fails with a typed error for corrupt compressed archive data", () =>
  archiveResume({ corruption: "compressed" }),
);
it.effect("resume fails with a typed error for an invalid archived row", () =>
  archiveResume({ corruption: "line" }),
);
it.effect("initial snapshots restore archived history before loading", () =>
  archiveResume({ initial: true }),
);
it.effect("resume at the archive watermark replays without restoring", () =>
  archiveResume({ atWatermark: true }),
);
it.effect("resume below a retained watermark after restoration sends a snapshot", () =>
  archiveResume({ restored: true }),
);
it.effect("resume below a deleted archive watermark sends the remaining snapshot", () =>
  archiveResume({ deleted: true }),
);
it.effect("resume after an older deleted archive with no watermark sends a snapshot", () =>
  archiveResume({ deleted: true, oldArchive: true }),
);
it.effect("bounded snapshots restore archived history before loading", () =>
  archiveResume({ bounded: true }),
);

import { RECOVERY_PARK_MARKER_PREFIX } from "./goat/RecoveryParkMarker.ts";
// @effect-diagnostics nodeBuiltinImport:off - zstd frames, SHA-256 and directory fsync have no Effect API.
import * as NodeCrypto from "node:crypto";
import * as NodeFS from "node:fs";
import * as NodeZlib from "node:zlib";
import { ThreadId } from "@goat/contracts";

import * as Clock from "effect/Clock";
import * as Context from "effect/Context";
import * as DateTime from "effect/DateTime";
import * as Effect from "effect/Effect";
import * as Exit from "effect/Exit";
import * as FileSystem from "effect/FileSystem";
import * as Layer from "effect/Layer";
import * as Path from "effect/Path";
import * as PubSub from "effect/PubSub";
import * as Schema from "effect/Schema";
import * as Semaphore from "effect/Semaphore";
import * as SqlClient from "effect/sql/SqlClient";
import * as Stream from "effect/Stream";
import type { SqlError } from "effect/sql/SqlError";

import * as ServerConfig from "../config.ts";
import { ThreadArchiveGate } from "./ThreadArchiveGate.ts";
import * as ThreadCommandExecutor from "./ThreadCommandExecutor.ts";

/** Raw bytes per zstd frame: large enough to compress like one stream, small enough to stall ~2 ms. */
const FRAME_RAW_BYTES = 1_048_576;
/** Rows one key window holds; rows are then read one statement at a time. */
const PAGE_ROWS = 16;
/** One delete frees at most this many rows or bytes: each row updates about ten indexes. */
const DELETE_ROWS = 4;
const DELETE_BYTES = 262_144;
const ZSTD_LEVEL = 3;
/** Rows one restore transaction inserts, bounded by count and payload size. */
const RESTORE_ROWS = 32;
const RESTORE_BYTES = 262_144;
/** A restore that failed is retried no sooner than this, so reads do not hammer a bad file. */
const RESTORE_RETRY_MS = 60_000;

const TURN_ITEMS = "orchestration_v2_projection_turn_items";
const EVENTS = "orchestration_events";

export class ThreadHistoryArchiveError extends Schema.TaggedError<ThreadHistoryArchiveError>()(
  "ThreadHistoryArchiveError",
  {
    operation: Schema.String,
    threadId: Schema.optional(Schema.String),
    cause: Schema.optional(Schema.Defect()),
  },
) {
  override get message() {
    return `Thread history archive ${this.operation} failed${this.threadId ? ` for ${this.threadId}` : ""}.`;
  }
}

export interface ThreadHistoryArchivePolicy {
  readonly archiveAfterDays: number | null;
  readonly deleteAfterDays: number | null;
  readonly now: number;
}

export interface ThreadHistoryArchivePass {
  readonly archivedThreads: number;
  /** Database payload bytes moved out. Pages return to the freelist. */
  readonly archivedRawBytes: number;
  readonly archiveFileBytes: number;
  readonly deletedArchives: number;
}

/** Where a thread's tool history now lives; null when it is back in the database. */
export interface ThreadHistoryArchiveChange {
  readonly threadId: string;
  readonly state: "archived" | "deleted" | null;
}

export interface ThreadHistoryArchiveStats {
  readonly threads: number;
  readonly fileBytes: number;
}

type ArchivePassObservation = {
  readonly onPage: (kind: "threads" | "items" | "events", processedRows: number) => void;
  readonly onEnd: (succeeded: boolean) => void;
};

/** Optional synchronous, nonthrowing callbacks; each pass owns its observation. */
export class ThreadHistoryArchiveObserver extends Context.Reference<
  { readonly onStart: () => ArchivePassObservation } | undefined
>("goat/orchestration-v2/ThreadHistoryArchiveObserver", { defaultValue: () => undefined }) {}

export class ThreadHistoryArchive extends Context.Service<
  ThreadHistoryArchive,
  {
    /**
     * Finishes interrupted work, archives threads idle past the policy, oldest first, and
     * applies the hard-delete policy. Works in small pages and yields between them.
     */
    readonly runPass: (
      policy: ThreadHistoryArchivePolicy,
    ) => Effect.Effect<ThreadHistoryArchivePass, ThreadHistoryArchiveError>;
    /** Copies an archived thread's turn items back. True when something was restored. */
    readonly restore: (threadId: string) => Effect.Effect<boolean, ThreadHistoryArchiveError>;
    readonly needsRestoreForResume: (
      threadId: string,
      afterSequence: number,
    ) => Effect.Effect<boolean, ThreadHistoryArchiveError>;
    readonly stats: Effect.Effect<ThreadHistoryArchiveStats, ThreadHistoryArchiveError>;
    /**
     * Which needles appear in the archived history of threads that are not deleted. Null when an
     * archive cannot be read or they hold more than maxRawBytes, so callers keep what they guard.
     */
    readonly mentions: (
      needles: ReadonlyArray<string>,
      maxRawBytes: number,
    ) => Effect.Effect<ReadonlySet<string> | null>;
    /**
     * Changes whenever an archive is written, finished, restored or deleted. A check that reads
     * archives and then the database compares it before and after: a thread archived in between
     * would otherwise be in neither. Null when it cannot be read.
     */
    readonly snapshotKey: Effect.Effect<string | null>;
    /** Every archive, restore and hard delete, as it commits. */
    readonly changes: Stream.Stream<ThreadHistoryArchiveChange>;
  }
>()("goat/orchestration-v2/ThreadHistoryArchive") {}

const encodeLine = Schema.encodeSync(
  Schema.fromJsonString(
    Schema.Struct({
      t: Schema.Literals(["item", "event"]),
      r: Schema.Record(Schema.String, Schema.Unknown),
    }),
  ),
);
const decodeLine = Schema.decodeUnknownSync(
  Schema.fromJsonString(
    Schema.Struct({
      t: Schema.Literals(["item", "event"]),
      r: Schema.Record(Schema.String, Schema.Unknown),
    }),
  ),
);
const decodeFrames = Schema.decodeUnknownSync(Schema.fromJsonString(Schema.Array(Schema.Int)));
const encodeFrames = Schema.encodeSync(Schema.fromJsonString(Schema.Array(Schema.Int)));

type ArchiveRow = {
  readonly thread_id: string;
  readonly state: "archived" | "restoring" | "deleted";
  readonly archived_at: string;
  readonly file_name: string;
  readonly sha256: string;
  readonly frames_json: string;
  readonly item_count: number;
  readonly event_count: number;
  readonly rows_deleted: number;
};

type ItemKey = { readonly id: string; readonly updatedAt: string };
type ArchivedItemKey = ItemKey & { readonly payloadHash: string };

const itemPayloadHash = (payload: string) =>
  NodeCrypto.createHash("sha256").update(payload).digest("hex");

/**
 * Work or questions in these states still have someone waiting on them, so their thread stays
 * whole. Other item types can stay `running` on finished threads (a todo list does), so the
 * status alone does not count.
 */
const LIVE_ITEM_STATUSES = new Set(["pending", "running", "waiting"]);
const LIVE_ITEM_TYPES = new Set([
  "command_execution",
  "dynamic_tool",
  "subagent",
  "human_handoff",
  "secret_request",
  "user_input_request",
  "approval_request",
]);

const make = Effect.gen(function* () {
  const sql = yield* SqlClient.SqlClient;
  const fs = yield* FileSystem.FileSystem;
  const path = yield* Path.Path;
  const config = yield* ServerConfig.ServerConfig;
  const gate = yield* ThreadArchiveGate;
  const threadCommands = yield* ThreadCommandExecutor.ThreadCommandExecutor;
  const directory = path.join(path.dirname(config.dbPath), "thread-archive");
  // Only one background pass scans and cleans up files at a time.
  const lock = yield* Semaphore.make(1);
  const fail = (operation: string, threadId?: string) => (cause: unknown) =>
    new ThreadHistoryArchiveError({
      operation,
      ...(threadId === undefined ? {} : { threadId }),
      cause,
    });

  const columnsOf = (table: string) =>
    sql
      .unsafe<{ readonly name: string }>(`PRAGMA table_info(${table})`)
      .pipe(Effect.map((rows) => new Set(rows.map((row) => row.name))));
  const columns = {
    item: yield* columnsOf(TURN_ITEMS).pipe(Effect.orDie),
    event: yield* columnsOf(EVENTS).pipe(Effect.orDie),
  };

  // Threads with archived or restoring rows. Reads of any other thread skip the gate for free.
  const pending = new Set(
    (yield* sql<{ readonly thread_id: string }>`
      SELECT thread_id FROM orchestration_v2_thread_history_archives WHERE state IN ('archived', 'restoring')
    `.pipe(Effect.orElseSucceed(() => []))).map((row) => row.thread_id),
  );
  const restoreFailedUntil = new Map<string, number>();
  const changes = yield* PubSub.unbounded<ThreadHistoryArchiveChange>();
  const announce = (threadId: string, state: ThreadHistoryArchiveChange["state"]) =>
    Effect.sync(() => gate.changed(threadId)).pipe(
      Effect.andThen(PubSub.publish(changes, { threadId, state })),
    );

  const fileNameFor = (threadId: string) =>
    `${NodeCrypto.createHash("sha256").update(threadId).digest("hex").slice(0, 32)}.jsonl.zst`;

  const readArchiveRow = (threadId: string) =>
    sql<ArchiveRow>`
      SELECT thread_id, state, archived_at, file_name, sha256, frames_json, item_count, event_count, rows_deleted
      FROM orchestration_v2_thread_history_archives WHERE thread_id = ${threadId}
    `.pipe(Effect.map((rows) => rows[0]));

  const itemKeys = Effect.fn("ThreadHistoryArchive.itemKeys")(function* (
    threadId: string,
    observation?: ArchivePassObservation,
  ) {
    const keys: ItemKey[] = [];
    let afterOrdinal = Number.MIN_SAFE_INTEGER;
    let afterId = "";
    while (true) {
      const page = yield* sql<{
        readonly turn_item_id: string;
        readonly ordinal: number;
        readonly updated_at: string;
        readonly status: string;
        readonly type: string;
        readonly recovery_parked: number;
      }>`
        SELECT item.turn_item_id, item.ordinal, item.updated_at, item.status, item.type,
          CASE WHEN item.type = 'system_notice' AND item.status = 'waiting' AND substr(item.turn_item_id, 1, length(${RECOVERY_PARK_MARKER_PREFIX})) = ${RECOVERY_PARK_MARKER_PREFIX}
            THEN EXISTS (SELECT 1 FROM orchestration_v2_projection_runs AS run
              WHERE run.thread_id = item.thread_id AND run.run_id = substr(item.turn_item_id, length(${RECOVERY_PARK_MARKER_PREFIX}) + 1)
                AND run.status = 'queued' AND CASE WHEN json_valid(run.payload_json)
                  THEN json_extract(run.payload_json, '$.queueHeld') IS 1 ELSE 0 END)
            ELSE 0 END AS recovery_parked
        FROM orchestration_v2_projection_turn_items AS item
        WHERE item.thread_id = ${threadId} AND (item.ordinal, item.turn_item_id) > (${afterOrdinal}, ${afterId})
        ORDER BY item.ordinal, item.turn_item_id LIMIT ${PAGE_ROWS}
      `;
      observation?.onPage("items", page.length);
      for (const row of page) {
        if (
          row.recovery_parked === 1 ||
          (LIVE_ITEM_STATUSES.has(row.status) && LIVE_ITEM_TYPES.has(row.type))
        )
          return undefined;
        keys.push({ id: row.turn_item_id, updatedAt: row.updated_at });
      }
      yield* Effect.yieldNow;
      if (page.length < PAGE_ROWS) return keys;
      afterOrdinal = page.at(-1)!.ordinal;
      afterId = page.at(-1)!.turn_item_id;
    }
  });

  const eventKeys = Effect.fn("ThreadHistoryArchive.eventKeys")(function* (
    threadId: string,
    observation?: ArchivePassObservation,
  ) {
    const keys: number[] = [];
    let after = 0;
    while (true) {
      const page = yield* sql<{ readonly sequence: number }>`
        SELECT sequence FROM orchestration_events
        WHERE application_event_version = 2 AND aggregate_kind = 'thread'
          AND stream_id = ${threadId} AND sequence > ${after}
        ORDER BY sequence LIMIT ${PAGE_ROWS}
      `;
      observation?.onPage("events", page.length);
      if (page.length === 0) return keys;
      const matching = yield* sql<{ readonly sequence: number }>`
        SELECT sequence FROM orchestration_events
        WHERE sequence IN ${sql.in(page.map((row) => row.sequence))} AND event_type IN ('turn-item.updated', 'node.updated')
      `;
      for (const row of matching) keys.push(row.sequence);
      yield* Effect.yieldNow;
      if (page.length < PAGE_ROWS) return keys;
      after = page.at(-1)!.sequence;
    }
  });

  // Deletes in groups bounded by rows and bytes, yielding between groups. Untraced: it runs
  // per group inside deleteArchivedRows, which already spans the work.
  const deleteBounded = Effect.fnUntraced(function* <K>(
    keys: ReadonlyArray<K>,
    sizeOf: (key: K) => Effect.Effect<number, SqlError>,
    remove: (keys: ReadonlyArray<K>) => Effect.Effect<unknown, SqlError>,
  ) {
    let batch: K[] = [];
    let bytes = 0;
    for (const key of keys) {
      batch.push(key);
      bytes += yield* sizeOf(key);
      if (batch.length < DELETE_ROWS && bytes < DELETE_BYTES) continue;
      yield* remove(batch);
      batch = [];
      bytes = 0;
      yield* Effect.yieldNow;
    }
    if (batch.length > 0) {
      yield* remove(batch);
      yield* Effect.yieldNow;
    }
  });

  // Deletes exactly the archived versions: an item updated after archiving keeps its newer row.
  const deleteArchivedRows = Effect.fn("ThreadHistoryArchive.deleteArchivedRows")(function* (
    threadId: string,
    items: ReadonlyArray<ArchivedItemKey>,
    events: ReadonlyArray<number>,
  ) {
    yield* deleteBounded(
      events,
      (sequence) =>
        sql<{
          readonly bytes: number | null;
        }>`SELECT octet_length(payload_json) AS bytes FROM orchestration_events WHERE sequence = ${sequence}`.pipe(
          Effect.map((rows) => rows[0]?.bytes ?? 0),
        ),
      (sequences) =>
        sql`DELETE FROM orchestration_events WHERE sequence IN ${sql.in(sequences)} AND event_type IN ('turn-item.updated', 'node.updated')`,
    );
    yield* deleteBounded(
      items,
      (key) =>
        sql<{
          readonly bytes: number | null;
        }>`SELECT octet_length(payload_json) AS bytes FROM orchestration_v2_projection_turn_items WHERE turn_item_id = ${key.id}`.pipe(
          Effect.map((rows) => rows[0]?.bytes ?? 0),
        ),
      (keys) =>
        Effect.forEach(
          keys,
          (key) =>
            Effect.gen(function* () {
              const [current] = yield* sql<{
                readonly payload_json: string;
              }>`SELECT payload_json FROM orchestration_v2_projection_turn_items WHERE turn_item_id = ${key.id}`;
              if (
                current === undefined ||
                itemPayloadHash(current.payload_json) !== key.payloadHash
              )
                return;
              yield* sql`DELETE FROM orchestration_v2_projection_turn_items WHERE turn_item_id = ${key.id} AND thread_id = ${threadId} AND updated_at = ${key.updatedAt} AND payload_json = ${current.payload_json}`;
            }),
          { discard: true },
        ),
    );
    yield* sql`UPDATE orchestration_v2_thread_history_archives SET rows_deleted = 1 WHERE thread_id = ${threadId}`;
  });

  const fsyncDirectory = Effect.sync(() => {
    const fd = NodeFS.openSync(directory, "r");
    try {
      NodeFS.fsyncSync(fd);
    } finally {
      NodeFS.closeSync(fd);
    }
  });

  // Every line, frame by frame, with a yield between frames.
  const readArchive = Effect.fn("ThreadHistoryArchive.readArchive")(function* (
    row: ArchiveRow,
    visitFrame: (
      lines: ReadonlyArray<string>,
    ) => Effect.Effect<void, SqlError | ThreadHistoryArchiveError>,
  ) {
    const bytes = yield* fs.readFile(path.join(directory, row.file_name));
    const digest = NodeCrypto.createHash("sha256").update(bytes).digest("hex");
    if (digest !== row.sha256)
      return yield* new ThreadHistoryArchiveError({
        operation: "verify",
        threadId: row.thread_id,
        cause: "checksum mismatch",
      });
    let offset = 0;
    let lines = 0;
    const frames = yield* Effect.try({
      try: () => decodeFrames(row.frames_json),
      catch: fail("decode frames", row.thread_id),
    });
    for (const length of frames) {
      const text = yield* Effect.try({
        try: () =>
          NodeZlib.zstdDecompressSync(bytes.subarray(offset, offset + length)).toString("utf8"),
        catch: fail("decompress", row.thread_id),
      });
      offset += length;
      // Lines stay text here; visitors decode what they use, a group at a time.
      const decoded = text.split("\n").filter((line) => line !== "");
      yield* visitFrame(decoded);
      lines += decoded.length;
      yield* Effect.yieldNow;
    }
    if (lines !== row.item_count + row.event_count)
      return yield* new ThreadHistoryArchiveError({
        operation: "verify",
        threadId: row.thread_id,
        cause: "row count mismatch",
      });
  });

  const archiveThread = Effect.fn("ThreadHistoryArchive.archiveThread")(function* (
    threadId: string,
    now: number,
    settledBefore: string,
    settledAt: string,
    observation?: ArchivePassObservation,
  ) {
    const existing = yield* readArchiveRow(threadId);
    if (existing !== undefined) return undefined;
    const items = yield* itemKeys(threadId, observation);
    if (items === undefined) return undefined;
    const archivedItems: ArchivedItemKey[] = [];
    const events = yield* eventKeys(threadId, observation);
    if (items.length === 0 && events.length === 0) return undefined;
    const fileName = fileNameFor(threadId);
    const finalPath = path.join(directory, fileName);
    const temporaryPath = `${finalPath}.tmp`;
    const hash = NodeCrypto.createHash("sha256");
    const frames: number[] = [];
    let rawBytes = 0;
    let fileBytes = 0;
    yield* fs.makeDirectory(directory, { recursive: true });
    yield* Effect.scoped(
      Effect.gen(function* () {
        const file = yield* fs.open(temporaryPath, { flag: "w" });
        let buffer: string[] = [];
        let bufferBytes = 0;
        const flush = Effect.gen(function* () {
          if (buffer.length === 0) return;
          const frame = NodeZlib.zstdCompressSync(Buffer.from(buffer.join("")), {
            params: { [NodeZlib.constants.ZSTD_c_compressionLevel]: ZSTD_LEVEL },
          });
          yield* file.writeAll(frame);
          hash.update(frame);
          frames.push(frame.length);
          fileBytes += frame.length;
          buffer = [];
          bufferBytes = 0;
          yield* Effect.yieldNow;
        });
        // Untraced: it runs once per archived row.
        const append = Effect.fnUntraced(function* (line: string) {
          buffer.push(line, "\n");
          bufferBytes += Buffer.byteLength(line, "utf8") + 1;
          rawBytes += Buffer.byteLength(line, "utf8") + 1;
          if (bufferBytes >= FRAME_RAW_BYTES) yield* flush;
        });
        for (const key of items) {
          const [row] = yield* sql<
            Record<string, unknown>
          >`SELECT * FROM orchestration_v2_projection_turn_items WHERE turn_item_id = ${key.id}`;
          if (row !== undefined) {
            archivedItems.push({ ...key, payloadHash: itemPayloadHash(String(row.payload_json)) });
            yield* append(encodeLine({ t: "item", r: row }));
          }
          yield* Effect.yieldNow;
        }
        for (const sequence of events) {
          const [row] = yield* sql<
            Record<string, unknown>
          >`SELECT * FROM orchestration_events WHERE sequence = ${sequence}`;
          if (row !== undefined) yield* append(encodeLine({ t: "event", r: row }));
          yield* Effect.yieldNow;
        }
        yield* flush;
        yield* file.sync;
      }),
    );
    yield* fs.rename(temporaryPath, finalPath);
    yield* fsyncDirectory;
    const row: ArchiveRow = {
      thread_id: threadId,
      state: "archived",
      archived_at: DateTime.formatIso(DateTime.makeUnsafe(now)),
      file_name: fileName,
      sha256: hash.digest("hex"),
      frames_json: encodeFrames(frames),
      item_count: items.length,
      event_count: events.length,
      rows_deleted: 0,
    };
    // Verify what is on disk before any row leaves the database.
    yield* readArchive(row, () => Effect.void);
    return yield* threadCommands.withLock(
      ThreadId.make(threadId),
      Effect.gen(function* () {
        const published = yield* sql.withTransaction(
          Effect.gen(function* () {
            const eligible = yield* sql<{ readonly eligible: number }>`
        SELECT 1 AS eligible FROM orchestration_v2_projection_threads AS thread
        WHERE thread.thread_id = ${threadId}
          AND json_valid(thread.payload_json)
          AND json_type(thread.payload_json, '$.settledAt') = 'text'
          AND json_extract(thread.payload_json, '$.settledAt') <= ${settledBefore}
          AND json_extract(thread.payload_json, '$.settledAt') = ${settledAt}
      `;
            if (eligible.length === 0) return false;
            const liveRun = yield* sql`SELECT 1 FROM orchestration_v2_projection_runs
        WHERE thread_id = ${threadId} AND status IN ('queued', 'preparing', 'starting', 'running', 'waiting') LIMIT ${1}`;
            if (liveRun.length > 0) return false;
            const liveItem =
              yield* sql`SELECT 1 FROM orchestration_v2_projection_turn_items INDEXED BY orchestration_v2_projection_turn_items_thread_type_idx
        WHERE thread_id = ${threadId} AND type IN ('command_execution', 'dynamic_tool', 'subagent', 'human_handoff', 'secret_request', 'user_input_request', 'approval_request')
          AND status IN ('pending', 'running', 'waiting') LIMIT ${1}`;
            if (liveItem.length > 0) return false;
            yield* sql`
        INSERT INTO orchestration_v2_thread_history_archives
          (thread_id, state, archived_at, file_name, file_bytes, raw_bytes, item_count, event_count, sha256, frames_json, rows_deleted)
        VALUES (${threadId}, 'archived', ${row.archived_at}, ${fileName}, ${fileBytes}, ${rawBytes}, ${items.length}, ${events.length}, ${row.sha256}, ${row.frames_json}, 0)
      `;
            const highestSequence = events.reduce(
              (highest, sequence) => Math.max(highest, sequence),
              0,
            );
            if (highestSequence > 0) {
              yield* sql`INSERT INTO orchestration_v2_thread_history_archive_watermarks (thread_id, sequence)
            VALUES (${threadId}, ${highestSequence})
            ON CONFLICT(thread_id) DO UPDATE SET sequence = max(sequence, excluded.sequence)`;
            }
            return true;
          }),
        );
        if (!published) {
          yield* fs.remove(finalPath);
          return undefined;
        }
        pending.add(threadId);
        yield* announce(threadId, "archived");
        yield* deleteArchivedRows(threadId, archivedItems, events);
        return { rawBytes, fileBytes };
      }),
    );
  });

  const insertRow = (
    table: typeof TURN_ITEMS | typeof EVENTS,
    allowed: ReadonlySet<string>,
    row: Record<string, unknown>,
  ) => {
    const names = Object.keys(row).filter((name) => allowed.has(name));
    return sql.unsafe(
      `INSERT OR IGNORE INTO ${table} (${names.map((name) => `"${name}"`).join(", ")}) VALUES (${names.map(() => "?").join(", ")})`,
      names.map((name) => row[name]),
    );
  };

  const restoreLocked = Effect.fn("ThreadHistoryArchive.restoreLocked")(function* (
    threadId: string,
  ) {
    const row = yield* readArchiveRow(threadId);
    if (row === undefined || row.state === "deleted") {
      pending.delete(threadId);
      return false;
    }
    yield* sql`UPDATE orchestration_v2_thread_history_archives SET state = 'restoring' WHERE thread_id = ${threadId}`;
    // Inserts skip rows already present, so a restore cut short simply runs again.
    // Few commits, small transactions: rows go back in groups of RESTORE_ROWS or RESTORE_BYTES.
    yield* readArchive(row, (lines) =>
      Effect.gen(function* () {
        let start = 0;
        while (start < lines.length) {
          let end = start;
          let bytes = 0;
          while (end < lines.length && end - start < RESTORE_ROWS && bytes < RESTORE_BYTES) {
            bytes += lines[end]!.length;
            end++;
          }
          const group = yield* Effect.try({
            try: () => lines.slice(start, end).map((line) => decodeLine(line)),
            catch: fail("decode row", threadId),
          });
          yield* sql.withTransaction(
            Effect.forEach(
              group,
              (line) =>
                line.t === "item"
                  ? insertRow(TURN_ITEMS, columns.item, line.r)
                  : insertRow(EVENTS, columns.event, line.r),
              { discard: true },
            ),
          );
          yield* Effect.yieldNow;
          start = end;
        }
      }),
    );
    yield* sql`DELETE FROM orchestration_v2_thread_history_archives WHERE thread_id = ${threadId}`;
    yield* fs.remove(path.join(directory, row.file_name)).pipe(Effect.ignore);
    pending.delete(threadId);
    yield* announce(threadId, null);
    return true;
  });

  const restore = Effect.fn("ThreadHistoryArchive.restore")(function* (threadId: string) {
    if (!pending.has(threadId)) return false;
    return yield* threadCommands
      .withLockIfHeld(ThreadId.make(threadId), restoreLocked(threadId))
      .pipe(Effect.mapError(fail("restore", threadId)));
  });

  gate.install((threadId) =>
    Effect.gen(function* () {
      if (!pending.has(threadId)) return;
      const now = yield* Clock.currentTimeMillis;
      if ((restoreFailedUntil.get(threadId) ?? 0) > now) return;
      yield* restore(threadId).pipe(
        Effect.catch((error) =>
          Effect.sync(() => restoreFailedUntil.set(threadId, now + RESTORE_RETRY_MS)).pipe(
            Effect.andThen(
              Effect.logWarning("Thread history restore failed; showing the thread without it", {
                threadId,
                error,
              }),
            ),
          ),
        ),
        Effect.asVoid,
      );
    }),
  );

  // Rows left behind by a pass that stopped midway, and copies a restore did not finish.
  const recover = Effect.fn("ThreadHistoryArchive.recover")(function* () {
    const rows = yield* sql<ArchiveRow>`
      SELECT thread_id, state, archived_at, file_name, sha256, frames_json, item_count, event_count, rows_deleted
      FROM orchestration_v2_thread_history_archives
      WHERE state = 'restoring' OR (state = 'archived' AND rows_deleted = 0)
    `;
    for (const row of rows) {
      yield* threadCommands.withLock(
        ThreadId.make(row.thread_id),
        Effect.gen(function* () {
          const current = yield* readArchiveRow(row.thread_id);
          if (
            current === undefined ||
            current.state === "deleted" ||
            (current.rows_deleted === 1 && current.state === "archived")
          )
            return;
          if (current.state !== row.state || current.sha256 !== row.sha256) return;
          yield* Effect.sync(() => gate.changed(row.thread_id));
          if (row.state === "restoring") {
            yield* restoreLocked(row.thread_id);
            return;
          }
          const settled = yield* sql`SELECT 1 FROM orchestration_v2_projection_threads
        WHERE thread_id = ${row.thread_id} AND json_valid(payload_json)
          AND json_type(payload_json, '$.settledAt') = 'text'
          AND json_extract(payload_json, '$.settledAt') <= ${row.archived_at}
          AND NOT EXISTS (SELECT 1 FROM orchestration_v2_projection_runs
            WHERE thread_id = ${row.thread_id} AND status IN ('queued', 'preparing', 'starting', 'running', 'waiting'))
          AND NOT EXISTS (SELECT 1 FROM orchestration_v2_projection_turn_items
            WHERE thread_id = ${row.thread_id}
              AND type IN ('command_execution', 'dynamic_tool', 'subagent', 'human_handoff', 'secret_request', 'user_input_request', 'approval_request')
              AND status IN ('pending', 'running', 'waiting'))`;
          if (settled.length === 0) {
            yield* restoreLocked(row.thread_id);
            return;
          }
          const items: ArchivedItemKey[] = [];
          const events: number[] = [];
          yield* readArchive(row, (lines) =>
            Effect.try({
              try: () => {
                for (const text of lines) {
                  const line = decodeLine(text);
                  if (line.t === "event") events.push(Number(line.r.sequence));
                  else
                    items.push({
                      id: String(line.r.turn_item_id),
                      updatedAt: String(line.r.updated_at),
                      payloadHash: itemPayloadHash(String(line.r.payload_json)),
                    });
                }
              },
              catch: fail("decode row", row.thread_id),
            }),
          );
          yield* deleteArchivedRows(row.thread_id, items, events);
        }),
      );
    }
  });

  const removeStrayFiles = Effect.fn("ThreadHistoryArchive.removeStrayFiles")(function* () {
    const names = yield* fs.readDirectory(directory).pipe(Effect.orElseSucceed(() => []));
    if (names.length === 0) return;
    const known = new Set(
      (yield* sql<{ readonly file_name: string }>`
        SELECT file_name FROM orchestration_v2_thread_history_archives WHERE state != 'deleted'
      `).map((row) => row.file_name),
    );
    for (const name of names)
      if (name.endsWith(".tmp") || (name.endsWith(".jsonl.zst") && !known.has(name)))
        yield* fs.remove(path.join(directory, name)).pipe(Effect.ignore);
  });

  const deleteExpired = Effect.fn("ThreadHistoryArchive.deleteExpired")(function* (before: string) {
    const rows = yield* sql<{ readonly thread_id: string; readonly file_name: string }>`
      SELECT thread_id, file_name FROM orchestration_v2_thread_history_archives
      WHERE state = 'archived' AND rows_deleted = 1 AND archived_at < ${before}
    `;
    let deleted = 0;
    for (const row of rows) {
      const removed = yield* threadCommands.withLock(
        ThreadId.make(row.thread_id),
        Effect.gen(function* () {
          const current = yield* readArchiveRow(row.thread_id);
          if (
            current === undefined ||
            current.state !== "archived" ||
            current.rows_deleted !== 1 ||
            current.archived_at >= before ||
            current.file_name !== row.file_name
          )
            return false;
          // The row changes first: a crash before the file goes leaves only a stray file to sweep.
          yield* sql`UPDATE orchestration_v2_thread_history_archives SET state = 'deleted', file_bytes = 0 WHERE thread_id = ${row.thread_id}`;
          pending.delete(row.thread_id);
          yield* announce(row.thread_id, "deleted");
          yield* fs.remove(path.join(directory, row.file_name)).pipe(Effect.ignore);
          return true;
        }),
      );
      if (removed) deleted++;
    }
    return deleted;
  });

  const runPass = Effect.fn("ThreadHistoryArchive.runPass")(function* (
    policy: ThreadHistoryArchivePolicy,
  ) {
    return yield* lock
      .withPermits(1)(
        Effect.gen(function* () {
          const observer = yield* ThreadHistoryArchiveObserver;
          const observation =
            observer === undefined
              ? undefined
              : yield* Effect.acquireRelease(
                  Effect.sync(() => observer.onStart()),
                  (observation, exit) => Effect.sync(() => observation.onEnd(Exit.isSuccess(exit))),
                );
          yield* recover();
          yield* removeStrayFiles();
          let archivedThreads = 0;
          let archivedRawBytes = 0;
          let archiveFileBytes = 0;
          if (policy.archiveAfterDays !== null) {
            const idleBefore = DateTime.formatIso(
              DateTime.makeUnsafe(policy.now - policy.archiveAfterDays * 86_400_000),
            );
            let afterId = "";
            while (true) {
              const page = yield* sql<{ readonly thread_id: string; readonly settled_at: string }>`
              SELECT thread_id, json_extract(payload_json, '$.settledAt') AS settled_at FROM orchestration_v2_projection_threads
              WHERE thread_id > ${afterId} AND json_valid(payload_json)
                AND json_type(payload_json, '$.settledAt') = 'text'
                AND json_extract(payload_json, '$.settledAt') <= ${idleBefore}
              ORDER BY thread_id LIMIT ${PAGE_ROWS}
            `;
              observation?.onPage("threads", page.length);
              for (const thread of page) {
                const result = yield* archiveThread(
                  thread.thread_id,
                  policy.now,
                  idleBefore,
                  thread.settled_at,
                  observation,
                );
                if (result === undefined) continue;
                archivedThreads++;
                archivedRawBytes += result.rawBytes;
                archiveFileBytes += result.fileBytes;
              }
              if (page.length < PAGE_ROWS) break;
              afterId = page.at(-1)!.thread_id;
            }
          }
          const deletedArchives =
            policy.deleteAfterDays === null
              ? 0
              : yield* deleteExpired(
                  DateTime.formatIso(
                    DateTime.makeUnsafe(policy.now - policy.deleteAfterDays * 86_400_000),
                  ),
                );
          return { archivedThreads, archivedRawBytes, archiveFileBytes, deletedArchives };
        }),
      )
      .pipe(Effect.scoped, Effect.mapError(fail("pass")));
  });

  const stats = sql<{ readonly threads: number; readonly bytes: number | null }>`
    SELECT count(*) AS threads, sum(file_bytes) AS bytes FROM orchestration_v2_thread_history_archives WHERE state != 'deleted'
  `.pipe(
    Effect.map((rows) => ({ threads: rows[0]?.threads ?? 0, fileBytes: rows[0]?.bytes ?? 0 })),
    Effect.mapError(fail("stats")),
  );

  const mentions = Effect.fn("ThreadHistoryArchive.mentions")(
    function* (needles: ReadonlyArray<string>, maxRawBytes: number) {
      const rows = yield* sql<ArchiveRow & { readonly raw_bytes: number }>`
        SELECT archive.thread_id, archive.state, archive.archived_at, archive.file_name,
          archive.sha256, archive.frames_json, archive.item_count, archive.event_count,
          archive.rows_deleted, archive.raw_bytes
        FROM orchestration_v2_thread_history_archives AS archive
        JOIN orchestration_v2_projection_threads AS thread ON thread.thread_id = archive.thread_id
        WHERE archive.state != 'deleted' AND thread.deleted_at IS NULL
      `;
      if (rows.reduce((sum, row) => sum + row.raw_bytes, 0) > maxRawBytes) return null;
      const found = new Set<string>();
      for (const row of rows)
        yield* readArchive(row, (lines) =>
          Effect.sync(() => {
            for (const line of lines)
              for (const needle of needles) if (line.includes(needle)) found.add(needle);
          }),
        );
      return found;
    },
    (effect) => effect.pipe(Effect.orElseSucceed(() => null)),
  );

  return ThreadHistoryArchive.of({
    runPass,
    restore,
    needsRestoreForResume: Effect.fn("ThreadHistoryArchive.needsRestoreForResume")(
      (threadId, afterSequence) =>
        sql<{ readonly sequence: number | null; readonly state: string | null }>`
        SELECT watermark.sequence, archive.state FROM (SELECT ${threadId} AS thread_id) AS target
        LEFT JOIN orchestration_v2_thread_history_archives AS archive ON archive.thread_id = target.thread_id
        LEFT JOIN orchestration_v2_thread_history_archive_watermarks AS watermark
          ON watermark.thread_id = target.thread_id
      `.pipe(
          Effect.map((rows) => {
            const row = rows[0];
            return (
              row !== undefined &&
              (row.sequence === null ? row.state !== null : afterSequence < row.sequence)
            );
          }),
          Effect.mapError(fail("resume", threadId)),
        ),
    ),
    stats,
    mentions,
    snapshotKey: sql<{ readonly key: string | null }>`
      SELECT group_concat(entry, '|') AS key FROM (
        SELECT thread_id || ':' || state || ':' || rows_deleted || ':' || sha256 AS entry
        FROM orchestration_v2_thread_history_archives ORDER BY thread_id
      )
    `.pipe(
      Effect.map((rows) => rows[0]?.key ?? ""),
      Effect.orElseSucceed(() => null),
    ),
    changes: Stream.fromPubSub(changes),
  });
});

export const layer = Layer.effect(ThreadHistoryArchive, make).pipe(
  Layer.provide(ThreadCommandExecutor.layer),
);

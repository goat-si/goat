import {
  isSideChatThread,
  ThreadId,
  type OrchestrationV2ThreadShell,
  type ProjectId,
} from "@goat/contracts";
import * as DateTime from "effect/DateTime";
import * as Effect from "effect/Effect";
import * as Schema from "effect/Schema";
import type * as SqlClient from "effect/sql/SqlClient";
import type { ShellSnapshotOptions, ShellSnapshotRead } from "./ProjectionStore.ts";
import { makeShellThreadRows } from "./ProjectionShellThreadRows.ts";

const encodeIds = Schema.encodeSync(Schema.fromJsonString(Schema.Array(Schema.String)));

export type McpPageStatus = "preparing" | "starting" | "running";

export interface McpThreadPageInput {
  readonly projectId?: ProjectId | undefined;
  readonly includeSubagents: boolean;
  readonly settled?: boolean | undefined;
  readonly statuses?: ReadonlyArray<McpPageStatus> | undefined;
  readonly threadIds?: ReadonlyArray<ThreadId> | undefined;
  readonly offset: number;
  readonly limit: number;
  readonly matchesShell?: ((shell: OrchestrationV2ThreadShell) => boolean) | undefined;
}

export interface McpThreadPage {
  readonly total: number;
  readonly threads: ReadonlyArray<OrchestrationV2ThreadShell>;
}
export type PageOperation<E> = (input: McpThreadPageInput) => Effect.Effect<McpThreadPage, E>;

export const selectPage = Effect.fn("ProjectionMcpThreadPage.selectPage")(function* <E>(
  sql: SqlClient.SqlClient,
  readShells: (
    options: ShellSnapshotOptions,
  ) => Effect.Effect<Effect.Effect<ShellSnapshotRead, E>, E>,
  input: McpThreadPageInput,
) {
  return yield* sql
    .withTransaction(
      Effect.gen(function* () {
        const project =
          input.projectId === undefined ? sql`` : sql`AND project_id = ${input.projectId}`;
        const threadIds =
          input.threadIds === undefined
            ? sql``
            : sql`
        AND thread_id IN (SELECT value FROM json_each(${encodeIds(input.threadIds)}))`;
        const listed = input.includeSubagents
          ? sql``
          : sql`
      AND json_extract(payload_json, '$.lineage.relationshipToParent') IS NOT 'subagent'
      AND json_extract(payload_json, '$.sideChatOf') IS NULL`;
        const settled =
          input.settled === undefined
            ? sql``
            : input.settled
              ? sql`AND json_extract(payload_json, '$.settledOverride') IS 'settled'`
              : sql`AND json_extract(payload_json, '$.settledOverride') IS NOT 'settled'`;
        const { isSilentShellRun } = makeShellThreadRows(sql);
        const statuses =
          input.statuses === undefined
            ? sql``
            : sql`
      AND (SELECT r.status FROM orchestration_v2_projection_runs r
        INDEXED BY orchestration_v2_projection_runs_thread_status_idx
        WHERE r.thread_id = orchestration_v2_projection_threads.thread_id
          AND r.status IN ('preparing', 'starting', 'running', 'waiting')
          AND NOT ${isSilentShellRun("r")}
        ORDER BY r.ordinal DESC, r.run_id DESC LIMIT 1)
        IN (SELECT value FROM json_each(${encodeIds(input.statuses)}))`;
        const where = sql`deleted_at IS NULL AND archived_at IS NULL ${project} ${listed} ${threadIds} ${settled} ${statuses}`;
        // Derived filters require decoding every candidate to compute an exact total.
        const count =
          input.matchesShell === undefined
            ? ((yield* sql<{
                readonly total: number;
              }>`SELECT COUNT(*) AS total FROM orchestration_v2_projection_threads WHERE ${where}`)[0]
                ?.total ?? 0)
            : 0;
        const ids: ThreadId[] = [];
        const filtered: OrchestrationV2ThreadShell[] = [];
        let total = count;
        let seen = 0;
        let cursor: { updatedAt: string; id: string } | undefined;
        // SQLite binary ordering differs from localeCompare, so keep a whole timestamp group.
        let group: ThreadId[] = [];
        let groupTimestamp: string | undefined;
        let done = false;
        const consume = Effect.fnUntraced(function* () {
          group.sort((a, b) => b.localeCompare(a));
          for (let i = 0; i < group.length; i += 500) {
            const batch = group.slice(i, i + 500);
            if (input.matchesShell === undefined) {
              for (const id of batch) {
                if (seen >= input.offset && ids.length < input.limit) ids.push(id);
                seen++;
              }
            } else {
              const decode = yield* readShells({ location: "active", threadIds: batch });
              const snapshot = yield* decode;
              const byId = new Map(snapshot.threads.map((thread) => [thread.id, thread]));
              for (const id of batch) {
                const shell = byId.get(id);
                if (shell === undefined || !input.matchesShell(shell)) continue;
                if (total >= input.offset && filtered.length < input.limit) filtered.push(shell);
                total++;
              }
            }
          }
          group = [];
        });
        while (!done && (input.matchesShell !== undefined || seen < input.offset + input.limit)) {
          const continuation =
            cursor === undefined
              ? sql``
              : sql`AND (updated_at < ${cursor.updatedAt} OR (updated_at = ${cursor.updatedAt} AND thread_id < ${cursor.id}))`;
          const rows = yield* sql<{ readonly thread_id: string; readonly updated_at: string }>`
            SELECT thread_id, updated_at FROM orchestration_v2_projection_threads
            WHERE ${where} ${continuation} ORDER BY updated_at DESC, thread_id DESC LIMIT 500
          `;
          for (const row of rows) {
            if (groupTimestamp !== undefined && row.updated_at !== groupTimestamp) {
              yield* consume();
              if (input.matchesShell === undefined && seen >= input.offset + input.limit) {
                done = true;
                break;
              }
            }
            groupTimestamp = row.updated_at;
            group.push(ThreadId.make(row.thread_id));
          }
          if (rows.length < 500) {
            if (!done && group.length > 0) yield* consume();
            done = true;
          } else {
            const last = rows[rows.length - 1];
            if (last !== undefined) cursor = { updatedAt: last.updated_at, id: last.thread_id };
          }
        }
        const decode =
          ids.length === 0 ? null : yield* readShells({ location: "active", threadIds: ids });
        return { ids, total, filtered, decode };
      }),
    )
    .pipe(
      Effect.flatMap(({ ids, total, filtered, decode }) =>
        decode === null
          ? Effect.succeed({
              total,
              threads: filtered,
            } satisfies McpThreadPage)
          : decode.pipe(
              Effect.map((snapshot) => {
                const byId = new Map(snapshot.threads.map((thread) => [thread.id, thread]));
                return {
                  total,
                  threads: ids.flatMap((id) => {
                    const thread = byId.get(id);
                    return thread === undefined ? [] : [thread];
                  }),
                } satisfies McpThreadPage;
              }),
            ),
      ),
    );
});

export const memoryPage = (
  snapshot: ShellSnapshotRead,
  input: McpThreadPageInput,
): McpThreadPage => {
  const threads = snapshot.threads
    .filter(
      (thread) =>
        (input.matchesShell === undefined || input.matchesShell(thread)) &&
        (input.projectId === undefined || thread.projectId === input.projectId) &&
        (input.threadIds === undefined || input.threadIds.includes(thread.id)) &&
        (input.statuses === undefined ||
          (thread.activityRunStatus != null &&
            input.statuses.some((status) => status === thread.activityRunStatus))) &&
        (input.settled === undefined || (thread.settledOverride === "settled") === input.settled) &&
        (input.includeSubagents ||
          (thread.lineage.relationshipToParent !== "subagent" && !isSideChatThread(thread))),
    )
    .toSorted(
      (left, right) =>
        DateTime.toEpochMillis(right.updatedAt) - DateTime.toEpochMillis(left.updatedAt) ||
        right.id.localeCompare(left.id),
    );
  return {
    total: threads.length,
    threads: threads.slice(input.offset, input.offset + input.limit),
  };
};

import * as Effect from "effect/Effect";
import type * as SqlClient from "effect/sql/SqlClient";
import type { ProjectionStoreV2Shape, ProjectionThreadPullRequests } from "./ProjectionStore.ts";
import { decodeThreadPayload } from "./ProjectionThreadPayload.ts";

export const readPullRequestProjectionPage = Effect.fn(
  "ProjectionStore.readPullRequestProjectionPage",
)(function* (
  sql: SqlClient.SqlClient,
  threadId: Parameters<ProjectionStoreV2Shape["getThreadsWithPullRequests"]>[0],
  page: Parameters<ProjectionStoreV2Shape["getThreadsWithPullRequests"]>[1],
) {
  const cursor = page?.cursor;
  const rows = yield* sql<{ readonly payload_json: string }>`
    SELECT payload_json FROM orchestration_v2_projection_threads
    WHERE deleted_at IS NULL ${threadId === undefined ? sql`` : sql`AND thread_id = ${threadId}`}
      AND json_extract(payload_json, '$.archivedAt') IS NULL
      AND json_array_length(payload_json, '$.pullRequests') > 0
      ${cursor == null ? sql`` : sql`AND thread_id > ${cursor.threadId}`}
    ${page === undefined ? sql`ORDER BY updated_at ASC, thread_id ASC` : sql`ORDER BY thread_id ASC`}
    ${page === undefined ? sql`` : sql`LIMIT 200`}
  `;
  return yield* Effect.forEach(rows, (row) =>
    decodeThreadPayload(row.payload_json).pipe(
      Effect.map((thread): ProjectionThreadPullRequests => ({
        id: thread.id,
        projectId: thread.projectId,
        lineage: thread.lineage,
        settledOverride: thread.settledOverride,
        settledAt: thread.settledAt,
        updatedAt: thread.updatedAt,
        pullRequests: thread.pullRequests ?? [],
      })),
    ),
  );
});

export const forEachPullRequestProjectionPage = Effect.fn("PullRequestProjection.pages")(function* (
  projections: Pick<ProjectionStoreV2Shape, "getThreadsWithPullRequests">,
  consume: (page: ReadonlyArray<ProjectionThreadPullRequests>) => void,
) {
  let cursor: {
    threadId: ProjectionThreadPullRequests["id"];
  } | null = null;
  for (;;) {
    const page: ReadonlyArray<ProjectionThreadPullRequests> =
      yield* projections.getThreadsWithPullRequests(undefined, { cursor });
    consume(page);
    if (page.length < 200) return;
    const last: ProjectionThreadPullRequests | undefined = page[page.length - 1];
    if (last === undefined) return;
    cursor = { threadId: last.id };
    yield* Effect.yieldNow;
  }
});

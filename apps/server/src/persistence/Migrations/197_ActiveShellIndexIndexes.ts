import * as Effect from "effect/Effect";
import * as SqlClient from "effect/sql/SqlClient";

export default Effect.gen(function* () {
  const sql = yield* SqlClient.SqlClient;

  // ProjectionStore.listActiveShellIndex reads these fields from the index instead of parsing
  // every active thread's payload. Keep the expressions identical to that query's.
  yield* sql`
    CREATE INDEX IF NOT EXISTS orchestration_v2_projection_threads_active_shell_idx
    ON orchestration_v2_projection_threads(
      updated_at,
      thread_id,
      project_id,
      CASE WHEN json_valid(payload_json) THEN json_extract(payload_json, '$.lineage.relationshipToParent') END,
      CASE WHEN json_valid(payload_json) THEN json_extract(payload_json, '$.lineage.parentThreadId') END,
      CASE WHEN json_valid(payload_json) THEN json_extract(payload_json, '$.lineage.rootThreadId') END,
      CASE WHEN json_valid(payload_json) THEN json_extract(payload_json, '$.sideChatOf') END,
      CASE WHEN json_valid(payload_json)
        AND json_extract(payload_json, '$.launchedBy.kind') = 'launch'
        AND json_extract(payload_json, '$.launchedBy.via') IS NOT 'delegate_task'
        AND json_extract(payload_json, '$.launchedBy.environmentId') IS NULL
        THEN json_extract(payload_json, '$.launchedBy.threadId') END,
      CASE WHEN json_valid(payload_json) THEN json_extract(payload_json, '$.settledOverride') END,
      CASE WHEN json_valid(payload_json) THEN json_extract(payload_json, '$.settledAt') END,
      CASE WHEN json_valid(payload_json) THEN json_extract(payload_json, '$.pinnedAt') END,
      CASE WHEN json_valid(payload_json) THEN json_extract(payload_json, '$.pinOrderKey') END,
      CASE WHEN json_valid(payload_json) THEN json_extract(payload_json, '$.snoozedUntil') END,
      CASE WHEN json_valid(payload_json) THEN json_type(payload_json, '$.pullRequests[0]') END
    )
    WHERE deleted_at IS NULL AND archived_at IS NULL
  `;
  // ProjectionStore.listOlderSettledThreads orders active settled top-level threads newest-first.
  yield* sql`
    CREATE INDEX IF NOT EXISTS orchestration_v2_projection_threads_active_settled_idx
    ON orchestration_v2_projection_threads(
      CASE WHEN json_valid(payload_json) THEN json_extract(payload_json, '$.settledAt') END DESC,
      thread_id ASC,
      project_id,
      CASE WHEN json_valid(payload_json) THEN json_extract(payload_json, '$.sideChatOf') END
    )
    WHERE deleted_at IS NULL
      AND archived_at IS NULL
      AND CASE WHEN json_valid(payload_json)
        THEN json_extract(payload_json, '$.lineage.relationshipToParent') IS NOT 'subagent'
          AND json_extract(payload_json, '$.settledOverride') = 'settled'
          AND json_extract(payload_json, '$.settledAt') IS NOT NULL
        ELSE 0 END
  `;
  // Active-run lookup for listActiveShellIndex without scanning historical completed runs.
  yield* sql`
    CREATE INDEX IF NOT EXISTS orchestration_v2_projection_runs_active_status_idx
    ON orchestration_v2_projection_runs(thread_id)
    WHERE status IN ('preparing', 'queued', 'starting', 'running', 'waiting')
  `;
  // Pending runtime-request lookup for listActiveShellIndex covering thread_id directly.
  yield* sql`
    CREATE INDEX IF NOT EXISTS orchestration_v2_projection_runtime_requests_pending_thread_idx
    ON orchestration_v2_projection_runtime_requests(thread_id)
    WHERE status = 'pending'
  `;
});

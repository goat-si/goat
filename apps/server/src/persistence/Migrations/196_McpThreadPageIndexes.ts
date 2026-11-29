import * as Effect from "effect/Effect";
import * as SqlClient from "effect/sql/SqlClient";

export default Effect.gen(function* () {
  const sql = yield* SqlClient.SqlClient;
  yield* sql`CREATE INDEX IF NOT EXISTS orchestration_v2_threads_active_page_idx
    ON orchestration_v2_projection_threads(updated_at DESC, thread_id DESC)
    WHERE deleted_at IS NULL AND archived_at IS NULL`;
  yield* sql`CREATE INDEX IF NOT EXISTS orchestration_v2_threads_active_project_page_idx
    ON orchestration_v2_projection_threads(project_id, updated_at DESC, thread_id DESC)
    WHERE deleted_at IS NULL AND archived_at IS NULL`;
});

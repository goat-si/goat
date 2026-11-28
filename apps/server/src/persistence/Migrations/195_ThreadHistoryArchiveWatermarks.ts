import * as Effect from "effect/Effect";
import * as SqlClient from "effect/sql/SqlClient";

export default Effect.gen(function* () {
  const sql = yield* SqlClient.SqlClient;
  yield* sql`CREATE TABLE IF NOT EXISTS orchestration_v2_thread_history_archive_watermarks (
    thread_id TEXT PRIMARY KEY,
    sequence INTEGER NOT NULL CHECK (sequence > 0)
  )`;
});

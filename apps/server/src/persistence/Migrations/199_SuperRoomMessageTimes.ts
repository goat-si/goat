import * as Effect from "effect/Effect";
import * as SqlClient from "effect/sql/SqlClient";

export default Effect.gen(function* () {
  const sql = yield* SqlClient.SqlClient;
  yield* sql`ALTER TABLE super_room_messages ADD COLUMN posted_at TEXT`;
  yield* sql`ALTER TABLE super_room_messages ADD COLUMN activity_at TEXT`;

  // Old rooms recorded dispatch and completion, but never the time a message was posted.
  yield* sql`
    UPDATE super_room_messages AS m SET activity_at = first_dispatch.at
    FROM (
      SELECT d.seq, MIN(r.requested_at) AS at
      FROM super_room_deliveries d JOIN orchestration_v2_projection_runs r ON r.run_id = d.run
      WHERE d.attempt = 0 GROUP BY d.seq
    ) AS first_dispatch
    WHERE m.seq = first_dispatch.seq AND m.author IS NULL`;
  yield* sql`
    UPDATE super_room_messages AS reply SET activity_at = r.completed_at
    FROM super_room_deliveries d
    JOIN super_room_messages parent ON parent.seq = d.seq
    JOIN orchestration_v2_projection_runs r ON r.run_id = d.run
    WHERE d.state = 'done' AND r.completed_at IS NOT NULL
      AND reply.project = parent.project AND reply.author = d.handle
      AND reply.request = 'reply:' || d.seq || ':' || d.handle`;
});

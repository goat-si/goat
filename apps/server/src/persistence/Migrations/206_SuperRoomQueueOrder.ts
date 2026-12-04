import * as Effect from "effect/Effect";
import * as SqlClient from "effect/sql/SqlClient";

export default Effect.gen(function* () {
  const sql = yield* SqlClient.SqlClient;
  yield* sql`ALTER TABLE super_room_outbox ADD COLUMN position INTEGER NOT NULL DEFAULT 0`;
  yield* sql`UPDATE super_room_outbox SET position=id`;
  yield* sql`CREATE INDEX super_room_outbox_order ON super_room_outbox(project,position,id)`;
});

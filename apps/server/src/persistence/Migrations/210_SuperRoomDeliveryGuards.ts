import * as Effect from "effect/Effect";
import * as SqlClient from "effect/sql/SqlClient";

export default Effect.gen(function* () {
  const sql = yield* SqlClient.SqlClient;
  // Earlier servers recorded several different stop causes as "stopped". Only waive
  // a result when an explicit cancellation is known.
  yield* sql`ALTER TABLE super_room_deliveries ADD COLUMN waived INTEGER NOT NULL DEFAULT 0`;
  yield* sql`ALTER TABLE super_room_outbox ADD COLUMN revision INTEGER NOT NULL DEFAULT 0`;
  // Old drafts may already have been edited by a client that supplied only the previous body.
  yield* sql`UPDATE super_room_outbox SET revision=1`;
});

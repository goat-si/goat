import * as Effect from "effect/Effect";
import * as SqlClient from "effect/sql/SqlClient";

export default Effect.gen(function* () {
  const sql = yield* SqlClient.SqlClient;
  yield* sql`UPDATE super_room_members SET active=0 WHERE handle='devReplay' AND active=1`;
  yield* sql`UPDATE super_rooms SET default_handle=NULL WHERE default_handle='devReplay'`;
  yield* sql`UPDATE super_room_deliveries SET state='stopped', attempt=attempt+1, prompt=NULL
    WHERE handle='devReplay' AND state IN ('queued','running')`;
});

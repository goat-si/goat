import * as Effect from "effect/Effect";
import * as SqlClient from "effect/sql/SqlClient";

export default Effect.gen(function* () {
  const sql = yield* SqlClient.SqlClient;
  yield* sql`ALTER TABLE super_rooms ADD COLUMN default_handle TEXT`;
  yield* sql`ALTER TABLE super_room_messages ADD COLUMN reply_mode TEXT`;
});

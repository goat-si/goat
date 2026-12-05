import * as Effect from "effect/Effect";
import * as SqlClient from "effect/sql/SqlClient";

export default Effect.gen(function* () {
  const sql = yield* SqlClient.SqlClient;
  // Existing rows are the original project room. Their keys and history stay valid.
  yield* sql`ALTER TABLE super_rooms ADD COLUMN owner TEXT`;
  yield* sql`ALTER TABLE super_rooms ADD COLUMN room_id TEXT`;
  yield* sql`ALTER TABLE super_rooms ADD COLUMN ordinal INTEGER`;
  yield* sql`CREATE UNIQUE INDEX super_room_session ON super_rooms(owner, room_id)`;
  yield* sql`ALTER TABLE super_room_members ADD COLUMN active INTEGER NOT NULL DEFAULT 1`;
});

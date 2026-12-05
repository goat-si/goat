import * as Effect from "effect/Effect";
import * as SqlClient from "effect/sql/SqlClient";

export default Effect.gen(function* () {
  const sql = yield* SqlClient.SqlClient;
  yield* sql`CREATE TABLE super_room_outbox (
    id INTEGER PRIMARY KEY, project TEXT NOT NULL REFERENCES super_rooms(project),
    request TEXT NOT NULL, body TEXT NOT NULL, reply_mode TEXT, reference TEXT,
    targets TEXT NOT NULL, UNIQUE(project, request)
  )`;
});

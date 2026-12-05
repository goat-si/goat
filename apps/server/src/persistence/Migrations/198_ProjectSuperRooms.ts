import * as Effect from "effect/Effect";
import * as SqlClient from "effect/sql/SqlClient";

export default Effect.gen(function* () {
  const sql = yield* SqlClient.SqlClient;
  yield* sql`CREATE TABLE super_rooms (project TEXT PRIMARY KEY, enabled INTEGER NOT NULL, handoff_limit INTEGER NOT NULL, generation INTEGER NOT NULL DEFAULT 0)`;
  yield* sql`CREATE TABLE super_room_members (
    project TEXT NOT NULL REFERENCES super_rooms(project), handle TEXT NOT NULL, thread TEXT NOT NULL UNIQUE,
    model TEXT NOT NULL, cursor INTEGER NOT NULL DEFAULT 0, PRIMARY KEY(project,handle))`;
  yield* sql`CREATE TABLE super_room_messages (
    seq INTEGER PRIMARY KEY AUTOINCREMENT, project TEXT NOT NULL REFERENCES super_rooms(project),
    request TEXT NOT NULL, author TEXT, body TEXT NOT NULL, root INTEGER, UNIQUE(project,request))`;
  yield* sql`CREATE INDEX super_room_history ON super_room_messages(project,seq)`;
  yield* sql`CREATE TABLE super_room_deliveries (
    seq INTEGER NOT NULL REFERENCES super_room_messages(seq), handle TEXT NOT NULL,
    root INTEGER NOT NULL, generation INTEGER NOT NULL, state TEXT NOT NULL, checked REAL NOT NULL DEFAULT 0, attempt INTEGER NOT NULL DEFAULT 0, prompt TEXT, run TEXT, detail TEXT, tokens INTEGER,
    PRIMARY KEY(seq,handle))`;
  yield* sql`CREATE INDEX super_room_work ON super_room_deliveries(state,seq) WHERE state IN ('queued','running')`;
  yield* sql`CREATE INDEX super_room_handoffs ON super_room_deliveries(root)`;
});

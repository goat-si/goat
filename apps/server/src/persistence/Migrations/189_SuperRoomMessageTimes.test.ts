import { assert, it } from "@effect/vitest";
import { ProjectId } from "@goat/contracts";
import * as Sqlite from "@goat/shared/nodeSqliteClient";
import * as Effect from "effect/Effect";
import * as SqlClient from "effect/sql/SqlClient";
import { makeRoomStore } from "../../superRoom/RoomStore.ts";
import { runMigrations } from "../Migrations.ts";

it.effect("keeps historical dispatch and completion times distinct from posting times", () =>
  Effect.gen(function* () {
    const sql = yield* SqlClient.SqlClient;
    yield* runMigrations({ toMigrationInclusive: 188 });
    yield* sql`INSERT INTO super_rooms (project,enabled,handoff_limit) VALUES ('demo',1,2)`;
    yield* sql`INSERT INTO super_room_messages (seq,project,request,author,body) VALUES
      (1,'demo','person:p',NULL,'@a @b'), (2,'demo','reply:1:b','b','B'),
      (3,'demo','reply:1:a','a','A'), (4,'demo','person:note',NULL,'Note')`;
    yield* sql`INSERT INTO super_room_deliveries (seq,handle,root,generation,state,run)
      VALUES (1,'a',1,0,'done','run-a'), (1,'b',1,0,'done','run-b')`;
    yield* sql`INSERT INTO orchestration_v2_projection_runs
       (run_id,thread_id,ordinal,provider,status,requested_at,completed_at,payload_json) VALUES
       ('run-a','a',1,'a','completed','2026-01-02T01:00:01Z','2026-01-02T01:00:09Z','{}'),
       ('run-b','b',1,'b','completed','2026-01-02T01:00:02Z','2026-01-02T01:00:04Z','{}')`;
    yield* runMigrations({ toMigrationInclusive: 189 });
    const store = yield* makeRoomStore;
    const room = yield* store.read(ProjectId.make("demo"));
    assert.deepEqual(
      room!.messages.map((row) => [row.postedAt, row.activityAt]),
      [
        [null, "2026-01-02T01:00:01Z"],
        [null, "2026-01-02T01:00:04Z"],
        [null, "2026-01-02T01:00:09Z"],
        [null, null],
      ],
    );
  }).pipe(Effect.provide(Sqlite.layer({ filename: ":memory:" }))),
);

import { assert, it } from "@effect/vitest";
import * as Sqlite from "@goat/shared/nodeSqliteClient";
import * as Effect from "effect/Effect";
import * as SqlClient from "effect/sql/SqlClient";
import { runMigrations } from "../Migrations.ts";

it.effect("upgrades pending handoffs and recovers only live runs orphaned by old removals", () =>
  Effect.gen(function* () {
    const sql = yield* SqlClient.SqlClient;
    yield* runMigrations({ toMigrationInclusive: 208 });
    yield* sql`INSERT INTO super_rooms(project,enabled,handoff_limit) VALUES ('p',1,3)`;
    for (const h of ["a", "b", "c", "d", "e"])
      yield* sql`INSERT INTO super_room_members(project,handle,thread,model) VALUES ('p',${h},${h},'{}')`;
    yield* sql`INSERT INTO super_room_messages(seq,project,request,body,root) VALUES
      (1,'p','person:1','work',1),(2,'p','reply:1:a','A',1),(3,'p','reply:2:b','B',1)`;
    yield* sql`INSERT INTO super_room_deliveries(seq,handle,root,state,generation,checked,attempt,run,prompt) VALUES
      (1,'a',1,'done',0,1,0,'ra',NULL),(2,'b',1,'done',0,1,0,'rb',NULL),
      (3,'c',1,'queued',0,1,0,NULL,'stale'),(1,'d',1,'stopped',0,1,1,NULL,NULL),
      (1,'e',1,'stopped',0,1,1,'re',NULL)`;
    yield* sql`INSERT INTO orchestration_v2_projection_runs(run_id,thread_id,ordinal,provider,status,requested_at,payload_json)
      VALUES ('rd','d',1,'d','running','2026-01-01','{}'),('re','e',1,'e','completed','2026-01-01','{}')`;
    yield* sql`INSERT INTO orchestration_v2_projection_messages(message_id,thread_id,run_id,role,streaming,created_at,updated_at,payload_json)
      VALUES ('super:1:d:0','d','rd','user',0,'2026-01-01','2026-01-01','{}')`;
    yield* runMigrations();
    const rows = yield* sql<{
      handle: string;
      wave: number;
      state: string;
      stopping: number;
      run: string | null;
      prompt: string | null;
    }>`SELECT handle,wave,state,stopping,run,prompt FROM super_room_deliveries ORDER BY handle`;
    assert.deepEqual(
      rows.map((x) => x.wave),
      [0, 1, 2, 0, 0],
    );
    assert.isNull(rows[2]!.prompt);
    assert.deepEqual([rows[3]!.run, rows[3]!.state, rows[3]!.stopping], ["rd", "running", 1]);
    assert.deepEqual([rows[4]!.state, rows[4]!.stopping], ["stopped", 0]);
  }).pipe(Effect.provide(Sqlite.layer({ filename: ":memory:" }))),
);

import { assert, it } from "@effect/vitest";
import { ProjectId } from "@goat/contracts";
import * as Sqlite from "@goat/shared/nodeSqliteClient";
import * as Effect from "effect/Effect";
import * as SqlClient from "effect/sql/SqlClient";
import { makeRoomStore } from "../../superRoom/RoomStore.ts";
import { runMigrations } from "../Migrations.ts";

it.effect("preserves queued drafts and keeps unknown historical stop causes required", () =>
  Effect.gen(function* () {
    const sql = yield* SqlClient.SqlClient;
    yield* runMigrations({ toMigrationInclusive: 209 });
    yield* sql`INSERT INTO super_rooms(project,enabled,handoff_limit) VALUES ('p',1,2)`;
    yield* sql`INSERT INTO super_room_messages(seq,project,request,body) VALUES (1,'p','person:root','@a')`;
    yield* sql`INSERT INTO super_room_deliveries(seq,handle,root,generation,state) VALUES (1,'a',1,0,'stopped')`;
    yield* sql`INSERT INTO super_room_outbox(project,request,body,reply_mode,targets,position)
      VALUES ('p','person:next','draft','note','[]',7)`;
    yield* runMigrations();
    assert.deepEqual(yield* sql`SELECT state,waived FROM super_room_deliveries`, [
      { state: "stopped", waived: 0 },
    ]);
    assert.deepEqual(yield* sql`SELECT body,reply_mode,position,revision FROM super_room_outbox`, [
      { body: "draft", reply_mode: "note", position: 7, revision: 1 },
    ]);
    const store = yield* makeRoomStore;
    const project = ProjectId.make("p");
    const staleSave = yield* Effect.flip(
      store.change(
        project,
        {
          kind: "editQueued",
          requestId: "next",
          previousText: "draft",
          text: "draft",
          mode: "auto",
          reference: { handle: "a", seqs: [1] },
        },
        [],
      ),
    );
    assert.equal(staleSave.message, "The queued message has changed.");
    assert.isUndefined((yield* store.read(project))!.outbox![0]!.reference);
    assert.isEmpty(yield* runMigrations());
  }).pipe(Effect.provide(Sqlite.layer({ filename: ":memory:" }))),
);

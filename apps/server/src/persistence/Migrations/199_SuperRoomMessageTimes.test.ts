import { assert, it } from "@effect/vitest";
import { ProjectId } from "@goat/contracts";
import * as Sqlite from "@goat/shared/nodeSqliteClient";
import * as Effect from "effect/Effect";
import * as SqlClient from "effect/sql/SqlClient";
import { makeRoomStore } from "../../superRoom/RoomStore.ts";
import { migrationLedgerProblem } from "../migrationPreflight.ts";
import previewRooms from "./198_ProjectSuperRooms.ts";
import previewTimes from "./199_SuperRoomMessageTimes.ts";
import { reconcileGoatMigrationIds } from "../reconcileGoatMigrationIds.ts";
import { migrationEntries, runMigrations } from "../Migrations.ts";

it.effect("keeps historical dispatch and completion times distinct from posting times", () =>
  Effect.gen(function* () {
    const sql = yield* SqlClient.SqlClient;
    yield* runMigrations({ toMigrationInclusive: 198 });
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
    yield* runMigrations();
    const store = yield* makeRoomStore;
    const room = yield* store.read(ProjectId.make("demo"));
    assert.lengthOf(room!.deliveries, 2);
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

it.effect.each([
  { first: 188, hasTimes: false },
  { first: 188, hasTimes: true },
  { first: 194, hasTimes: false },
  { first: 194, hasTimes: true },
])(
  "upgrades the Super room preview with posting times %s and preserves its conversation",
  ({ first, hasTimes }) =>
    Effect.gen(function* () {
      const sql = yield* SqlClient.SqlClient;
      yield* runMigrations({ toMigrationInclusive: first - 1 });
      yield* previewRooms;
      yield* sql`INSERT INTO effect_sql_migrations (migration_id,name) VALUES (${first},'ProjectSuperRooms')`;
      yield* sql`INSERT INTO super_rooms (project,enabled,handoff_limit) VALUES ('demo',1,2)`;
      yield* sql`INSERT INTO super_room_members (project,handle,thread,model) VALUES ('demo','codex','room-a','{"instanceId":"codex","model":"default"}')`;
      yield* sql`INSERT INTO super_room_messages (seq,project,request,body) VALUES (1,'demo','person:test','@codex hello')`;
      yield* sql`INSERT INTO super_room_deliveries (seq,handle,root,generation,state) VALUES (1,'codex',1,0,'queued')`;
      const postedAt = "2026-01-02T03:00:00Z";
      if (hasTimes) {
        yield* previewTimes;
        yield* sql`INSERT INTO effect_sql_migrations (migration_id,name) VALUES (${first + 1},'SuperRoomMessageTimes')`;
        yield* sql`UPDATE super_room_messages SET posted_at=${postedAt} WHERE seq=1`;
      }
      const history = yield* sql<{
        migration_id: number;
        name: string;
      }>`SELECT migration_id,name FROM effect_sql_migrations`;
      assert.isUndefined(migrationLedgerProblem({ history, hasMemoryTables: true }, "dev"));
      yield* runMigrations();
      const view = yield* (yield* makeRoomStore).read(ProjectId.make("demo"));
      assert.deepEqual(
        view!.messages.map((m) => [m.seq, m.text, m.postedAt]),
        [[1, "@codex hello", hasTimes ? postedAt : null]],
      );
      assert.equal(view!.members[0]?.threadId, "room-a");
      assert.equal(view!.deliveries[0]?.state, "queued");
      const names = yield* sql<{
        name: string;
      }>`SELECT name FROM effect_sql_migrations WHERE migration_id >= 188 ORDER BY migration_id`;
      assert.deepEqual(
        names.map((r) => r.name),
        [
          "ProviderTurnAttemptIndex",
          "BackgroundRecoveryIndexes",
          "TurnStartReadIndexes",
          "ThreadItemCounts",
          "WorktreePathKeyIndex",
          "DeferredSlashCommandIndex",
          "SupersededRunAttemptIndex",
          "ThreadHistoryArchiveWatermarks",
          "McpThreadPageIndexes",
          "ActiveShellIndexIndexes",
          "ProjectSuperRooms",
          "SuperRoomMessageTimes",
          "SuperRoomSessions",
          "SuperRoomReplyRouting",
          "SuperRoomTitle",
          "SuperRoomArchive",
          "SuperRoomReferences",
          "SuperRoomOutbox",
          "SuperRoomQueueOrder",
          "RemoveSuperRoomReplayMember",
          "SuperRoomMemberModels",
          "SuperRoomDeliveryWaves",
          "SuperRoomDeliveryGuards",
        ],
      );
      assert.isEmpty(yield* runMigrations());
    }).pipe(Effect.provide(Sqlite.layer({ filename: ":memory:" }))),
);

it.effect("moves the entire room ledger when upstream claims the first GOAT id", () =>
  Effect.gen(function* () {
    yield* runMigrations();
    const firstGoat = migrationEntries.find(([, name]) => name === "ServerActivityIndexes")![0];
    const next = [
      ...migrationEntries.filter(([id]) => id < firstGoat),
      [firstGoat, "NewUpstreamMigration", Effect.void] as const,
      ...migrationEntries
        .filter(([id]) => id >= firstGoat)
        .map(([id, name, step]) => [id + 1, name, step] as const),
    ];
    yield* reconcileGoatMigrationIds(next);
    const sql = yield* SqlClient.SqlClient;
    assert.deepEqual(
      (yield* sql<{
        migration_id: number;
        name: string;
      }>`SELECT migration_id, name FROM effect_sql_migrations ORDER BY migration_id`).map((row) => [
        row.migration_id,
        row.name,
      ]),
      next.map(([id, name]) => [id, name]),
    );
    assert.isEmpty(yield* reconcileGoatMigrationIds(next));
  }).pipe(Effect.provide(Sqlite.layer({ filename: ":memory:" }))),
);

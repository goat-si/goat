import { assert, it } from "@effect/vitest";
import * as NodeSqliteClient from "@goat/shared/nodeSqliteClient";
import * as Effect from "effect/Effect";
import * as SqlClient from "effect/sql/SqlClient";
import { runMigrations } from "../Migrations.ts";

it.effect("upgrades existing archives without inventing their event coverage", () =>
  Effect.gen(function* () {
    const sql = yield* SqlClient.SqlClient;
    yield* runMigrations({ toMigrationInclusive: 194 });
    yield* sql`INSERT INTO orchestration_v2_thread_history_archives
      (thread_id, state, archived_at, file_name, file_bytes, raw_bytes, item_count, event_count, sha256, frames_json)
      VALUES ('old', 'archived', '2026-01-01', 'old.zst', 1, 1, 1, 1, 'hash', '[1]')`;
    assert.deepStrictEqual(yield* runMigrations({ toMigrationInclusive: 195 }), [
      [195, "ThreadHistoryArchiveWatermarks"],
    ]);
    assert.lengthOf(yield* sql`SELECT * FROM orchestration_v2_thread_history_archives`, 1);
    assert.isEmpty(yield* sql`SELECT * FROM orchestration_v2_thread_history_archive_watermarks`);
    assert.isEmpty(yield* runMigrations({ toMigrationInclusive: 195 }));
  }).pipe(Effect.provide(NodeSqliteClient.layer({ filename: ":memory:" }))),
);

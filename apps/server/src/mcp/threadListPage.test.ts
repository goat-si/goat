import { assert, it } from "@effect/vitest";
import * as Effect from "effect/Effect";
import * as SqlClient from "effect/sql/SqlClient";
import * as ProjectionStore from "../orchestration-v2/ProjectionStore.ts";
import type * as ThreadManagementService from "../orchestration-v2/ThreadManagementService.ts";
import { createD10Thread, layerTest } from "../orchestration-v2/ProjectionStore.testkit.ts";
import { listThreadPage } from "./threadListPage.ts";

it.effect("filters and pages matching shells across candidate batches", () =>
  Effect.gen(function* () {
    const store = yield* ProjectionStore.ProjectionStoreV2;
    const sql = yield* SqlClient.SqlClient;
    const original = yield* createD10Thread("filter-000");
    yield* sql`
      INSERT INTO orchestration_v2_projection_threads
        (thread_id, project_id, title, default_provider, provider_instance_id,
         runtime_mode, interaction_mode, created_at, updated_at, payload_json)
      WITH RECURSIVE n(i) AS (SELECT 1 UNION ALL SELECT i + 1 FROM n WHERE i < 500)
      SELECT 'thread:filter-' || printf('%03d', i), project_id,
        CASE WHEN i % 2 = 0 THEN title ELSE 'other' END,
        default_provider, provider_instance_id, runtime_mode, interaction_mode, created_at, updated_at,
        json_set(payload_json, '$.id', 'thread:filter-' || printf('%03d', i),
          '$.lineage.rootThreadId', 'thread:filter-' || printf('%03d', i),
          '$.title', CASE WHEN i % 2 = 0 THEN title ELSE 'other' END)
      FROM orchestration_v2_projection_threads, n WHERE thread_id = ${original}
    `;
    const result = yield* listThreadPage(
      store as unknown as ThreadManagementService.ThreadManagementService["Service"],
      { titleContains: "fixture" },
      { includeSubagents: true, offset: 249, limit: 2 },
      0,
    );
    assert.equal(result.total, 251);
    assert.deepEqual(
      result.threads.map((thread) => thread.id),
      ["thread:filter-002", "thread:filter-000"],
    );
  }).pipe(Effect.provide(layerTest)),
);

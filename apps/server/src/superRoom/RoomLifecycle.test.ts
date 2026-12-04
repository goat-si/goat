import { assert, it } from "@effect/vitest";
import { ProjectId, ProviderInstanceId } from "@goat/contracts";
import * as Sqlite from "@goat/shared/nodeSqliteClient";
import * as Effect from "effect/Effect";
import * as SqlClient from "effect/sql/SqlClient";
import { runMigrations } from "../persistence/Migrations.ts";
import { makeRoomStore } from "./RoomStore.ts";

const project = ProjectId.make("team");
const handles = ["a", "b", "c"];
const providers = handles.map((handle) => ({
  handle: ProviderInstanceId.make(handle),
  label: handle,
  modelSelection: { instanceId: ProviderInstanceId.make(handle), model: "test" },
}));
const fixture = Effect.gen(function* () {
  yield* runMigrations();
  const store = yield* makeRoomStore;
  for (const handle of handles)
    yield* store.change(project, { kind: "membership", handle, active: true }, providers);
  yield* store.change(
    project,
    { kind: "post", requestId: "one", text: "@a @b develop and test" },
    providers,
  );
  const jobs = yield* store.pending;
  for (const j of jobs) yield* store.sent(j, j.handle);
  return { store, a: { ...jobs[0]!, run: "a" }, b: { ...jobs[1]!, run: "b" } };
});
const db = Sqlite.layer({ filename: ":memory:" });

it.effect("waits for both peers and gives their shared reviewer both published results once", () =>
  Effect.gen(function* () {
    const { store, a, b } = yield* fixture;
    yield* store.finish(a, { text: "A-artifact", targets: ["c"] }, null, providers);
    assert.deepEqual(
      (yield* store.pending).map((j) => j.handle),
      ["b"],
    );
    yield* store.finish(b, { text: "B-artifact", targets: ["c"] }, null, providers);
    const jobs = yield* store.pending;
    assert.deepEqual(
      jobs.map((j) => j.handle),
      ["c"],
    );
    const prompt = yield* store.prepare(jobs[0]!, handles);
    assert.include(prompt, "A-artifact");
    assert.include(prompt, "B-artifact");
  }).pipe(Effect.provide(db)),
);

it.effect("keeps a removed run observable until interruption, even after rejoining", () =>
  Effect.gen(function* () {
    const { store, a } = yield* fixture;
    yield* store.change(project, { kind: "membership", active: false, handle: "a" }, providers);
    yield* store.change(project, { kind: "membership", active: true, handle: "a" }, providers);
    assert.deepEqual(
      (yield* store.pending).filter((j) => j.handle === "a").map((j) => j.run),
      ["a"],
    );
    yield* store.finish(a, { text: "stale result", targets: ["c"] }, null, providers);
    assert.isFalse((yield* store.read(project))!.messages.some((m) => m.text === "stale result"));
    yield* store.recordInterrupted(a);
    assert.equal(
      (yield* store.read(project))!.deliveries.find((d) => d.handle === "a")?.state,
      "stopped",
    );
  }).pipe(Effect.provide(db)),
);

it.effect(
  "edits queued work in place, rejects stale edits and never recreates published work",
  () =>
    Effect.gen(function* () {
      const { store, a, b } = yield* fixture;
      const post = (requestId: string, text: string) =>
        store.change(
          project,
          { kind: "post", requestId, text, ordered: true, mode: "auto" },
          providers,
        );
      yield* post("first", "@a do the task");
      yield* post("second", "@a leave this alone");
      const edit = (previousText: string, text: string) =>
        store.change(
          project,
          { kind: "editQueued", requestId: "first", mode: "auto", text, previousText },
          providers,
        );
      yield* edit("@a do the task", "@c revised task");
      assert.isTrue(yield* Effect.isFailure(edit("@a do the task", "@b stale replacement")));
      assert.deepEqual(
        (yield* store.read(project))!.outbox.map((m) => m.text),
        ["@c revised task", "@a leave this alone"],
      );
      for (const j of [a, b])
        yield* store.finish(j, { text: "Delivered", targets: [] }, null, providers);
      assert.deepEqual(
        (yield* store.pending).map((j) => j.handle),
        ["c"],
      );
      assert.isTrue(yield* Effect.isFailure(edit("@c revised task", "@a too late")));
      assert.deepEqual(
        (yield* store.read(project))!.outbox.map((m) => m.requestId),
        ["second"],
      );
    }).pipe(Effect.provide(db)),
);

it.effect("keeps each author's file base across history pages and membership changes", () =>
  Effect.gen(function* () {
    const { store, a, b } = yield* fixture;
    const sql = yield* SqlClient.SqlClient;
    for (const j of [a, b]) {
      yield* sql`INSERT INTO orchestration_v2_projection_threads
        (thread_id,project_id,title,default_provider,runtime_mode,interaction_mode,created_at,updated_at,payload_json)
        VALUES (${j.thread},${project},'Member','codex','approval-required','default','2026-01-01','2026-01-01',
          ${JSON.stringify({ worktreePath: "/scratch/" + j.handle })})`;
      yield* store.finish(j, { text: "[result](./result.ts)", targets: [] }, null, providers);
    }
    yield* store.change(project, { kind: "membership", handle: "a", active: false }, providers);
    const current = (yield* store.read(project))!;
    assert.deepEqual(
      current.messages.map((m) => m.worktreePath),
      [null, "/scratch/a", "/scratch/b"],
    );
    const older = (yield* store.read(project, a.root + 1))!;
    assert.deepEqual(
      older.answers.map((m) => m.worktreePath),
      ["/scratch/a", "/scratch/b"],
    );
  }).pipe(Effect.provide(db)),
);

it.effect("holds the reviewer while a peer needs retry and delivers only the retried result", () =>
  Effect.gen(function* () {
    const { store, a, b } = yield* fixture;
    yield* store.finish(a, { text: "Accepted A", targets: ["c"] }, null, providers);
    yield* store.fail(b, "try again");
    assert.isEmpty(yield* store.pending);
    yield* store.change(project, { kind: "retry", seq: b.seq, handle: b.handle }, providers);
    const [retry] = yield* store.pending;
    assert.equal(retry?.handle, "b");
    yield* store.sent(retry!, "retry-b");
    yield* store.finish(
      { ...retry!, run: "retry-b" },
      { text: "Accepted B retry", targets: ["c"] },
      null,
      providers,
    );
    const [review] = yield* store.pending;
    assert.equal(review?.handle, "c");
    const prompt = yield* store.prepare(review!, handles);
    assert.include(prompt, "Accepted A");
    assert.include(prompt, "Accepted B retry");
  }).pipe(Effect.provide(db)),
);

it.effect(
  "releases the outbox and identifies the missing peer when its original delivery cannot retry",
  () =>
    Effect.gen(function* () {
      const { store, a, b } = yield* fixture;
      const post = (requestId: string, text: string) =>
        store.change(
          project,
          { kind: "post", requestId, text, ordered: true, mode: "auto" },
          providers,
        );
      yield* store.fail(a, "A failed");
      yield* store.fail(b, "B failed");
      yield* post("new-b", "@b unrelated assignment");
      const [later] = yield* store.pending;
      yield* store.sent(later!, "later-b");
      yield* store.finish(
        { ...later!, run: "later-b" },
        { text: "Different B result", targets: [] },
        null,
        providers,
      );
      yield* store.change(project, { kind: "retry", handle: "a", seq: a.seq }, providers);
      const [retry] = yield* store.pending;
      yield* store.sent(retry!, "retried-a");
      yield* store.finish(
        { ...retry!, run: "retried-a" },
        { text: "A result", targets: ["c"] },
        null,
        providers,
      );
      yield* post("next", "@a next assignment");
      assert.lengthOf((yield* store.read(project))!.outbox, 1);

      const next = yield* store.pending;
      assert.deepEqual(
        next.map((j) => j.handle),
        ["a"],
      );
      const room = (yield* store.read(project))!;
      assert.isEmpty(room.outbox);
      const c = room.deliveries.find((d) => d.handle === "c")!;
      assert.equal(c.state, "stopped");
      assert.equal(c.detail, "Missing required results: @b (#" + b.seq + ").");
      assert.isFalse(c.retryable);
      assert.isFalse(room.deliveries.find((d) => d.handle === "b" && d.seq === b.seq)!.retryable);
      assert.isTrue(
        yield* Effect.isFailure(
          store.change(project, { kind: "retry", handle: "b", seq: b.seq }, providers),
        ),
      );
      assert.deepEqual(
        (yield* store.pending).map((j) => j.seq),
        next.map((j) => j.seq),
      );
    }).pipe(Effect.provide(db)),
);

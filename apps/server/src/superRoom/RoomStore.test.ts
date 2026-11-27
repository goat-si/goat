import { assert, it } from "@effect/vitest";
import { ProjectId, ProviderInstanceId } from "@goat/contracts";
import * as Sqlite from "@goat/shared/nodeSqliteClient";
import * as Effect from "effect/Effect";
import migration from "../persistence/Migrations/188_ProjectSuperRooms.ts";
import { makeRoomStore } from "./RoomStore.ts";
import { publicRoomReply, roomPrompt } from "./roomProtocol.ts";

const project = ProjectId.make("checkout");
const roster = ["developer", "tester", "reviewer"].map((handle) => ({
  handle,
  modelSelection: { instanceId: ProviderInstanceId.make(handle), model: "model" },
}));
const fixture = Effect.gen(function* () {
  yield* migration;
  const store = yield* makeRoomStore;
  yield* store.change(project, { kind: "create", members: roster, limit: 1 });
  const post = (requestId: string, text: string) =>
    store.change(project, { kind: "post", requestId, text });
  return { store, post };
});
const db = Sqlite.layer({ filename: ":memory:" });
it.effect("a correction is shared without waking anyone and each named member gets it once", () =>
  Effect.gen(function* () {
    const { store, post } = yield* fixture;
    yield* post("rule", "Failed logins must remain retryable.");
    assert.isEmpty(yield* store.pending);
    yield* Effect.all(
      [
        post("work", "@tester @reviewer check abc123 @tester"),
        post("work", "@tester @reviewer check abc123 @tester"),
      ],
      { concurrency: 2 },
    );
    let jobs = yield* store.pending;
    assert.deepEqual(jobs.map((j) => j.handle).sort(), ["reviewer", "tester"]);
    for (const j of jobs) {
      const prompt = yield* store.prepare(j);
      assert.include(prompt, "Failed logins");
      assert.include(prompt, "abc123");
    }
    const tester = jobs.find((j) => j.handle === "tester")!;
    yield* store.sent(tester, "run-test");
    yield* store.fail(tester, "provider offline");
    yield* store.change(project, { kind: "retry", seq: tester.seq, handle: "tester" });
    jobs = yield* store.pending;
    const retry = jobs.find((j) => j.handle === "tester")!;
    assert.equal(retry.attempt, 1);
    assert.include(yield* store.prepare(retry), "Failed logins");
    assert.equal(jobs.find((j) => j.handle === "reviewer")!.attempt, 0);
    assert.isNull(yield* store.read(ProjectId.make("another-checkout")));
  }).pipe(Effect.provide(db)),
);

it.effect("concurrent public replies share one handoff budget across the whole chain", () =>
  Effect.gen(function* () {
    const { store, post } = yield* fixture;
    yield* post("work", "@tester @reviewer verify abc123");
    const jobs = yield* store.pending;
    for (const j of jobs) yield* store.sent(j, j.handle);
    const finish = (j: (typeof jobs)[number]) =>
      store.finish(
        { ...j, run: j.handle },
        { text: "@developer can take this", targets: ["developer"] },
        24,
      );
    yield* Effect.forEach(jobs, finish, { concurrency: 2 });
    yield* finish(jobs[0]!);
    const view = yield* store.read(project);
    assert.lengthOf(view!.messages, 3);
    assert.deepEqual(view!.deliveries.map((d) => d.state).sort(), [
      "done",
      "done",
      "limited",
      "queued",
    ]);
    assert.equal(
      view!.deliveries.filter((d) => d.state === "done").reduce((n, d) => n + (d.tokens ?? 0), 0),
      48,
    );
  }).pipe(Effect.provide(db)),
);

it.effect("stopping cancels queued deliveries and resuming never revives an old handoff", () =>
  Effect.gen(function* () {
    const { store, post } = yield* fixture;
    yield* post("work", "@tester @reviewer check");
    const jobs = yield* store.pending;
    const running = jobs[0]!;
    yield* store.sent(running, "already-started");
    yield* store.change(project, { kind: "settings", enabled: false, limit: 4 });
    assert.isFalse(yield* store.allowed(jobs[1]!));
    yield* store.change(project, { kind: "settings", enabled: true, limit: 4 });
    yield* store.finish(
      { ...running, run: "already-started" },
      { text: "Finished", targets: ["developer"] },
      null,
    );
    assert.isEmpty(yield* store.pending);
    const view = yield* store.read(project);
    assert.deepEqual(view!.deliveries.map((d) => d.state).sort(), ["done", "stopped"]);
  }).pipe(Effect.provide(db)),
);

it("only an explicitly public final response with a final HANDOFF line can wake another member", () => {
  assert.isNull(publicRoomReply("Private log\nHANDOFF: @tester", "developer", ["tester"]));
  assert.deepEqual(
    publicRoomReply("ROOM_REPLY: Ask @tester or me@example.org.", "developer", ["tester"]),
    { text: "Ask @tester or me@example.org.", targets: [] },
  );
  assert.deepEqual(
    publicRoomReply("ROOM_REPLY: Ready.\nHANDOFF: @tester @developer @tester", "developer", [
      "tester",
      "developer",
    ]),
    { text: "Ready.", targets: ["tester"] },
  );
});

it("keeps the addressed message and marks a clipped history", () => {
  const newest = { seq: 103, author: null, text: "@tester" + "\u0001".repeat(3993) };
  const history = Array.from({ length: 101 }, (_, i) => ({
    seq: 102 - i,
    author: null,
    text: "Older " + i,
  }));
  const prompt = roomPrompt("tester", ["tester"], [newest, ...history]);
  assert.include(prompt, JSON.stringify({ from: "user", message: newest.text }));
  assert.include(prompt, "Earlier room messages were omitted");
  const many = roomPrompt("tester", ["tester"], history);
  assert.include(many, "Earlier room messages were omitted");
  assert.notInclude(many, "Older 100");
});

it.effect("an old failure cannot retry after a newer delivery or a pause", () =>
  Effect.gen(function* () {
    const { store, post } = yield* fixture;
    yield* post("first", "@tester verify");
    const [first] = yield* store.pending;
    yield* store.sent(first!, "run-one");
    yield* store.fail(first!, "offline");
    assert.isTrue((yield* store.read(project))!.deliveries[0]!.retryable);
    yield* post("second", "@tester verify the new commit");
    const [second] = yield* store.pending;
    yield* store.sent(second!, "run-two");
    yield* store.fail(second!, "offline");
    assert.isFalse((yield* store.read(project))!.deliveries[0]!.retryable);
    yield* store.change(project, { kind: "settings", enabled: false, limit: 1 });
    yield* store.change(project, { kind: "settings", enabled: true, limit: 1 });
    assert.isFalse((yield* store.read(project))!.deliveries[1]!.retryable);
    assert.isTrue(
      yield* Effect.isFailure(
        store.change(project, { kind: "retry", seq: second!.seq, handle: "tester" }),
      ),
    );
  }).pipe(Effect.provide(db)),
);

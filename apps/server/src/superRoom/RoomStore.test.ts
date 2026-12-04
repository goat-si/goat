import { assert, it } from "@effect/vitest";
import { ProjectId, ProviderInstanceId } from "@goat/contracts";
import * as Sqlite from "@goat/shared/nodeSqliteClient";
import * as Effect from "effect/Effect";
import * as FileSystem from "effect/FileSystem";
import * as NodeServices from "@effect/platform-node/NodeServices";
import * as Path from "effect/Path";
import { runMigrations } from "../persistence/Migrations.ts";
import { makeRoomStore } from "./RoomStore.ts";
import { publicRoomPreview, publicRoomReply, roomPrompt } from "./roomProtocol.ts";

const project = ProjectId.make("checkout");
const roster = ["developer", "tester", "reviewer"].map((handle) => ({
  handle: ProviderInstanceId.make(handle),
  label: handle,
  modelSelection: { instanceId: ProviderInstanceId.make(handle), model: "model" },
}));
const fixture = Effect.gen(function* () {
  yield* runMigrations({ toMigrationInclusive: 208 });
  const store = yield* makeRoomStore;
  yield* store.change(project, { kind: "settings", enabled: true, limit: 1 }, roster);
  const post = (requestId: string, text: string) =>
    store.change(project, { kind: "post", requestId, text }, roster);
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
    const rooms = yield* store.directory;
    assert.equal(rooms.length, 1);
    assert.equal(rooms[0]?.projectId, project);
    assert.deepEqual(rooms[0]?.memberThreadIds.toSorted(), jobs.map((j) => j.thread).toSorted());
    for (const j of jobs) {
      const prompt = yield* store.prepare(
        j,
        roster.map((p) => p.handle),
      );
      assert.include(prompt, "Failed logins");
      assert.include(prompt, "abc123");
    }
    const tester = jobs.find((j) => j.handle === "tester")!;
    yield* store.sent(tester, "run-test");
    yield* store.fail(tester, "provider offline");
    yield* store.change(project, { kind: "retry", seq: tester.seq, handle: "tester" }, roster);
    jobs = yield* store.pending;
    const retry = jobs.find((j) => j.handle === "tester")!;
    assert.equal(retry.attempt, 1);
    assert.include(
      yield* store.prepare(
        retry,
        roster.map((p) => p.handle),
      ),
      "Failed logins",
    );
    assert.equal(jobs.find((j) => j.handle === "reviewer")!.attempt, 0);
    assert.isNull(yield* store.read(ProjectId.make("another-checkout")));
  }).pipe(Effect.provide(db)),
);

it.effect("concurrent public replies share one handoff budget across the whole chain", () =>
  Effect.gen(function* () {
    const { store } = yield* fixture;
    const available = [...roster, { ...roster[0]!, handle: ProviderInstanceId.make("designer") }];
    for (const handle of ["developer", "designer"]) {
      yield* store.change(project, { kind: "membership", active: true, handle }, available);
    }
    const post = (requestId: string, text: string) =>
      store.change(project, { kind: "post", requestId, text }, available);
    yield* post("work", "@tester @reviewer verify abc123");
    const jobs = yield* store.pending;
    for (const j of jobs) yield* store.sent(j, j.handle);
    const finish = (j: (typeof jobs)[number]) =>
      store.finish(
        { ...j, run: j.handle },
        {
          text: "Please check.",
          targets: [
            j.handle === "tester" ? "reviewer" : "tester",
            j.handle === "tester" ? "developer" : "designer",
          ],
        },
        24,
        available,
      );
    yield* Effect.forEach(jobs, finish, { concurrency: 2 });
    yield* finish(jobs[0]!);
    const view = yield* store.read(project);
    assert.lengthOf(view!.messages, 3);
    for (const message of view!.messages) {
      assert.match(message.postedAt ?? "", /^\d{4}-\d{2}-\d{2}T.*Z$/);
      assert.isNull(message.activityAt);
    }
    yield* post("work", "@tester @reviewer verify abc123");
    const reread = yield* store.read(project, view!.messages[2]!.seq);
    assert.deepEqual(reread!.messages, view!.messages.slice(0, 2));
    assert.deepEqual(view!.deliveries.map((d) => d.state).sort(), [
      "done",
      "done",
      "limited",
      "queued",
    ]);
    assert.deepEqual(
      view!.deliveries
        .filter((d) => d.seq !== d.rootSeq)
        .map((d) => d.handle)
        .sort(),
      ["designer", "developer"],
    );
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
    yield* store.change(project, { kind: "settings", enabled: false, limit: 4 }, roster);
    assert.isFalse(yield* store.allowed(jobs[1]!));
    yield* store.change(project, { kind: "settings", enabled: true, limit: 4 }, roster);
    yield* store.finish(
      { ...running, run: "already-started" },
      { text: "Finished", targets: ["developer"] },
      null,
      roster,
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
    yield* store.change(project, { kind: "settings", enabled: false, limit: 1 }, roster);
    yield* store.change(project, { kind: "settings", enabled: true, limit: 1 }, roster);
    assert.isFalse((yield* store.read(project))!.deliveries[1]!.retryable);
    assert.isTrue(
      yield* Effect.isFailure(
        store.change(project, { kind: "retry", seq: second!.seq, handle: "tester" }, roster),
      ),
    );
  }).pipe(Effect.provide(db)),
);

it.effect(
  "the first inline provider mention joins its own account and receives its instructions",
  () =>
    Effect.gen(function* () {
      yield* runMigrations({ toMigrationInclusive: 208 });
      const store = yield* makeRoomStore;
      const providers = ["opencode", "codex", "codex-work"].map((handle) => ({
        handle: ProviderInstanceId.make(handle),
        label: handle,
        modelSelection: { instanceId: ProviderInstanceId.make(handle), model: "default" },
      }));
      const post = (id: string, text: string) =>
        store.change(project, { kind: "post", requestId: id, text }, providers);
      yield* post("brief", "Only the login handler is in scope.");
      assert.isEmpty((yield* store.read(project))!.members);
      yield* post("dev", "请@Codex修复登录，@codex-work 只审查，不要编辑。");
      yield* post("dev", "请@Codex修复登录，@codex-work 只审查，不要编辑。");
      const jobs = yield* store.pending;
      assert.deepEqual(jobs.map((j) => j.handle).sort(), ["codex", "codex-work"]);
      assert.notEqual(jobs[0]!.thread, jobs[1]!.thread);
      for (const j of jobs) {
        assert.include(j.model, j.handle);
        const prompt = yield* store.prepare(
          j,
          providers.map((p) => p.handle),
        );
        assert.include(prompt, "Only the login handler");
        assert.include(prompt, "只审查，不要编辑");
      }
      assert.isTrue(yield* Effect.isFailure(post("typo", "@codez review")));
      assert.lengthOf((yield* store.read(project))!.messages, 2);
      const j = jobs[0]!;
      yield* store.sent(j, "ok");
      yield* store.finish(
        { ...j, run: "ok" },
        { text: "Ready for tests", targets: ["opencode"] },
        null,
        providers,
      );
      assert.notInclude(
        (yield* store.pending).map((job) => job.handle),
        "opencode",
      );
      yield* post("invite", "@OpenCode 现在只做 review");
      assert.include(
        (yield* store.pending).map((job) => job.handle),
        "opencode",
      );
    }).pipe(Effect.provide(db)),
);

it.effect("acknowledges a lost post response after a pause without waking a member again", () =>
  Effect.gen(function* () {
    const { store, post } = yield* fixture;
    yield* post("original", "@tester check");
    yield* store.change(project, { kind: "settings", enabled: false, limit: 1 }, roster);
    yield* post("original", "@tester check");
    assert.isTrue(yield* Effect.isFailure(post("original", "different text")));
    assert.isTrue(yield* Effect.isFailure(post("new", "@tester check")));
    const room = yield* store.read(project);
    assert.lengthOf(room!.messages, 1);
    assert.deepEqual(
      room!.deliveries.map((d) => d.state),
      ["stopped"],
    );
  }).pipe(Effect.provide(db)),
);

it("never publishes MiniMax reasoning as a public reply or a handoff", () => {
  const parse = (text: string) => publicRoomReply(text, "writer", ["tester"]);
  assert.isNull(
    parse("ROOM_REPLY: private draft\nHANDOFF: @tester\n</mm:think>public text without a marker"),
  );
  assert.deepEqual(parse("<mm:think>private\nHANDOFF: @tester</mm:think>\nROOM_REPLY: Ready."), {
    text: "Ready.",
    targets: [],
  });
  assert.isNull(parse("ROOM_REPLY: <mm:think>unfinished\nHANDOFF: @tester"));
});

it.effect("retry uses the corrected project model on the original member thread", () =>
  Effect.gen(function* () {
    const { store, post } = yield* fixture;
    yield* post("old-model", "@tester check the change");
    const [original] = yield* store.pending;
    yield* store.sent(original!, "refused-model");
    yield* store.fail(original!, "Model unavailable");
    const updated = roster.map((provider) => ({
      ...provider,
      modelSelection: { ...provider.modelSelection, model: "available-model" },
    }));
    yield* store.change(project, { kind: "retry", handle: "tester", seq: original!.seq }, updated);
    const [retry] = yield* store.pending;
    assert.equal(retry!.thread, original!.thread);
    assert.deepEqual(JSON.parse(retry!.model), { instanceId: "tester", model: "available-model" });
  }).pipe(Effect.provide(db)),
);

it("publishes the marked reply after a client's verification line", () => {
  const parse = (text: string) => publicRoomReply(text, "reviewer", ["developer"]);
  assert.deepEqual(
    parse(
      "Verified: inspected the files locally.\r\n\r\nROOM_REPLY: All tests passed.\nHANDOFF: @developer",
    ),
    { text: "All tests passed.", targets: ["developer"] },
  );
  assert.isNull(parse("Verified: private note\nHANDOFF: @developer"));
  assert.isNull(parse("Private draft\n\nROOM_REPLY: quoted example"));
  assert.isNull(parse("Verified: <mm:think>unfinished\n\nROOM_REPLY: private draft"));
});

it.effect(
  "a late first reply and a repeated retry receipt cannot dispatch the reviewer twice",
  () =>
    Effect.gen(function* () {
      const { store, post } = yield* fixture;
      yield* post("register", "@reviewer join");
      const [registration] = yield* store.pending;
      yield* store.sent(registration!, "registered");
      yield* store.finish(
        { ...registration!, run: "registered" },
        { text: "Ready", targets: [] },
        null,
        roster,
      );

      yield* post("task", "@tester verify the change");
      const [first] = yield* store.pending;
      yield* store.sent(first!, "timed-out");
      const stale = { ...first!, run: "timed-out" };
      yield* store.fail(stale, "Provider timed out");
      yield* store.change(project, { kind: "retry", seq: first!.seq, handle: "tester" }, roster);
      const [retry] = yield* store.pending;
      assert.equal(retry!.attempt, first!.attempt + 1);
      yield* store.sent(retry!, "successful");
      const current = { ...retry!, run: "successful" };
      yield* store.fail(stale, "Delayed timeout before the retry finishes");
      assert.equal(
        (yield* store.read(project))!.deliveries.find((d) => d.seq === retry!.seq)?.state,
        "running",
      );
      const success = { text: "Verified", targets: ["reviewer"] };
      yield* store.finish(current, success, 10, roster);
      yield* store.finish(stale, { text: "Old verification", targets: ["reviewer"] }, 20, roster);
      yield* store.fail(stale, "Delayed timeout");
      yield* store.finish(current, success, 10, roster);
      const review = yield* store.pending;
      assert.deepEqual(
        review.map((j) => j.handle),
        ["reviewer"],
      );
      yield* store.sent(review[0]!, "review");
      yield* store.finish(
        { ...review[0]!, run: "review" },
        { text: "Approved", targets: [] },
        null,
        roster,
      );
      const view = (yield* store.read(project))!;
      assert.deepEqual(
        view.messages.filter((m) => m.author === "tester").map((m) => m.text),
        ["Verified"],
      );
      assert.deepEqual(
        view.deliveries
          .filter((d) => d.seq >= first!.seq)
          .map((d) => [d.handle, d.state, d.tokens]),
        [
          ["tester", "done", 10],
          ["reviewer", "done", null],
        ],
      );
      const source = view.messages.find((m) => m.seq === first!.seq)!;
      const transfer = view.messages.find((m) => m.text === "Verified")!;
      const result = view.messages.find((m) => m.text === "Approved")!;
      assert.equal(view.deliveries.find((d) => d.seq === source.seq)?.resultSeq, transfer.seq);
      const receipt = view.deliveries.find((d) => d.seq === transfer.seq)!;
      assert.equal(receipt.rootSeq, source.seq);
      assert.equal(receipt.resultSeq, result.seq);
      assert.equal(receipt.threadId, review[0]!.thread);
      assert.isEmpty(yield* store.pending);
    }).pipe(Effect.provide(db)),
);

it.effect(
  "reopening a room delivers its committed handoff once, including after history reads",
  () =>
    Effect.gen(function* () {
      const fs = yield* FileSystem.FileSystem;
      const paths = yield* Path.Path;
      const dir = yield* fs.makeTempDirectoryScoped();
      const database = Sqlite.layer({ filename: paths.join(dir, "room.sqlite") });
      const sent = yield* Effect.gen(function* () {
        const { store, post } = yield* fixture;
        yield* post("join", "@reviewer join");
        const [join] = yield* store.pending;
        yield* store.sent(join!, "joined");
        yield* store.finish(
          { ...join!, run: "joined" },
          { text: "Joined", targets: [] },
          null,
          roster,
        );
        yield* post("task", "@tester verify");
        const [job] = yield* store.pending;
        yield* store.sent(job!, "verify");
        const sender = { ...job!, run: "verify" };
        yield* store.finish(sender, { text: "Delivery-42", targets: ["reviewer"] }, null, roster);
        return sender;
      }).pipe(Effect.provide(database));
      yield* Effect.gen(function* () {
        const store = yield* makeRoomStore;
        yield* store.read(project);
        yield* store.finish(sent, { text: "Delivery-42", targets: ["reviewer"] }, null, roster);
        const jobs = yield* store.pending;
        assert.deepEqual(
          jobs.map((j) => j.handle),
          ["reviewer"],
        );
        const job = jobs[0]!;
        const receipt = (yield* store.read(project))!.deliveries.find((d) => d.seq === job.seq)!;
        assert.equal(receipt.rootSeq, sent.seq);
        assert.equal(receipt.cancellableAttempt, job.attempt);
        assert.isNull(receipt.resultSeq);
        assert.include(yield* store.prepare(job, ["tester", "reviewer"]), "Delivery-42");
        yield* store.sent(job, "review");
        yield* store.finish(
          { ...job, run: "review" },
          { text: "Received", targets: [] },
          null,
          roster,
        );
      }).pipe(Effect.provide(database));
      yield* Effect.gen(function* () {
        const store = yield* makeRoomStore;
        const room = (yield* store.read(project))!;
        yield* store.read(project, room.messages.at(-1)!.seq);
        assert.deepEqual(
          room.messages.slice(-2).map((m) => m.text),
          ["Delivery-42", "Received"],
        );
        const transfer = room.messages.at(-2)!;
        const result = room.messages.at(-1)!;
        const oldPage = (yield* store.read(project, result.seq))!;
        const receipt = oldPage.deliveries.find((d) => d.seq === transfer.seq)!;
        assert.equal(receipt.rootSeq, sent.seq);
        assert.equal(receipt.resultSeq, result.seq);
        assert.isNull(receipt.cancellableAttempt);
        assert.isEmpty(yield* store.pending);
      }).pipe(Effect.provide(database));
    }).pipe(Effect.scoped, Effect.provide(NodeServices.layer)),
);

it.effect(
  "creates independent rooms with real providers only and persists membership changes",
  () =>
    Effect.gen(function* () {
      const { store } = yield* fixture;
      const replayId = ProviderInstanceId.make("devReplay");
      const available = [
        ...roster,
        {
          handle: replayId,
          label: "Replay (dev)",
          modelSelection: { instanceId: replayId, model: "replay" },
        },
      ];
      for (const id of ["a", "b"]) yield* store.change(project, { kind: "create" }, available, id);
      const first = yield* store.read(project, undefined, "a");
      const second = yield* store.read(project, undefined, "b");
      assert.deepEqual(
        first?.members.map((m) => m.handle),
        roster.map((r) => r.handle),
      );
      assert.notEqual(first?.members[0]?.threadId, second?.members[0]?.threadId);
      const post = { kind: "post", requestId: "same", text: "@tester hello" } as const;
      yield* store.change(project, post, roster, "a");
      const [job] = yield* store.pending;
      assert.equal(job!.project, project);
      yield* store.change(
        project,
        { kind: "membership", handle: "tester", active: false },
        roster,
        "a",
      );
      yield* store.change(project, { kind: "create" }, roster, "a");
      yield* store.sent(job!, "stale");
      assert.isEmpty(yield* store.pending);
      assert.isTrue(
        yield* Effect.isFailure(
          store.change(project, { ...post, requestId: "another" }, roster, "a"),
        ),
      );
      assert.lengthOf((yield* store.read(project, undefined, "b"))!.messages, 0);
      yield* store.change(project, post, roster, "b");
      yield* store.change(
        project,
        { kind: "membership", handle: "tester", active: true },
        roster,
        "a",
      );
      yield* store.change(project, { ...post, requestId: "again" }, roster, "a");
      assert.lengthOf(yield* store.pending, 2);
      yield* store.change(project, { kind: "rename", title: "发布讨论" }, roster, "a");
      assert.deepEqual(
        (yield* store.directory).map((r) => r.title),
        [null, "发布讨论", null],
      );
      assert.deepEqual(
        (yield* store.directory).map((r) => r.ordinal),
        [2, 1, undefined],
      );
    }).pipe(Effect.provide(db)),
);

it.effect("routes human posts by room preference, mentions, broadcast, or note", () =>
  Effect.gen(function* () {
    const { store } = yield* fixture;
    const room = "routing";
    const change = (input: Parameters<typeof store.change>[1]) =>
      store.change(project, input, roster, room);
    yield* change({ kind: "create" });
    assert.equal((yield* store.read(project, undefined, room))?.defaultHandle, "developer");
    yield* change({ kind: "defaultMember", handle: "tester" });
    const post = (requestId: string, mode: "auto" | "all" | "note", text: string) =>
      change({ kind: "post", requestId, mode, text });
    yield* post("one", "auto", "hello");
    yield* post("two", "auto", "@developer @developer hello");
    yield* post("three", "note", "@tester FYI");
    yield* post("four", "all", "opinions?");
    yield* post("four", "all", "opinions?");
    yield* post("five", "all", "@reviewer @reviewer only you");
    assert.isTrue(yield* Effect.isFailure(post("unknown", "all", "@missing do not broadcast")));
    const view = (yield* store.read(project, undefined, room))!;
    assert.deepEqual(
      view.messages.map((m) => view.deliveries.filter((d) => d.seq === m.seq).map((d) => d.handle)),
      [["tester"], ["developer"], [], ["developer", "reviewer", "tester"], ["reviewer"]],
    );
    const job = (yield* store.pending).find((j) => j.handle === "reviewer")!;
    yield* store.sent(job, "run");
    yield* store.finish(
      { ...job, run: "run" },
      { text: "reply", targets: ["developer"] },
      null,
      roster,
    );
    assert.lengthOf((yield* store.read(project, undefined, room))!.deliveries, 6);
    yield* change({ kind: "membership", active: false, handle: "tester" });
    assert.equal((yield* store.read(project, undefined, room))?.defaultHandle, "developer");
  }).pipe(Effect.provide(db)),
);

it.effect("starts a fresh room with the same active roster and restores archived history", () =>
  Effect.gen(function* () {
    const { store } = yield* fixture;
    const source = "source";
    const destination = "105a5032-1d1d-4b53-9e95-42aa5ff9f111";
    yield* store.change(project, { kind: "create" }, roster, source);
    yield* store.change(
      project,
      { kind: "membership", handle: "reviewer", active: false },
      roster,
      source,
    );
    yield* store.change(project, { kind: "defaultMember", handle: "tester" }, roster, source);
    yield* store.change(project, { kind: "settings", enabled: true, limit: 5 }, roster, source);
    yield* store.change(
      project,
      { kind: "post", requestId: "background", text: "Prior discussion", mode: "note" },
      roster,
      source,
    );
    yield* store.change(project, { kind: "archive", archived: true }, roster, source);
    assert.isTrue((yield* store.directory).find((r) => r.roomId === source)?.archived);
    for (let attempt = 0; attempt < 2; attempt++)
      yield* store.change(project, { kind: "duplicate", destination }, roster, source);
    const copy = (yield* store.read(project, undefined, destination))!;
    const original = (yield* store.read(project, undefined, source))!;
    assert.deepEqual(
      copy.members.map((m) => m.handle),
      original.members.map((m) => m.handle),
    );
    assert.isFalse(
      copy.members.some((m) => original.members.some((o) => o.threadId === m.threadId)),
    );
    assert.equal(copy.defaultHandle, "tester");
    assert.equal(copy.limit, 5);
    assert.isEmpty(copy.messages);
    assert.isEmpty(copy.deliveries);
    assert.lengthOf(original.messages, 1);
    yield* store.change(project, { kind: "archive", archived: false }, roster, source);
    assert.isFalse((yield* store.directory).find((r) => r.roomId === source)?.archived);
  }).pipe(Effect.provide(db)),
);

it.effect("cancels only unclaimed handoffs and fences a stale dispatch", () =>
  Effect.gen(function* () {
    const { store } = yield* fixture;
    const roomId = "cancel";
    yield* store.change(project, { kind: "create" }, roster, roomId);
    yield* store.change(project, { kind: "settings", enabled: true, limit: 2 }, roster, roomId);
    yield* store.change(
      project,
      { kind: "post", requestId: "task", text: "@developer plan" },
      roster,
      roomId,
    );
    const [first] = yield* store.pending;
    yield* store.sent(first!, "plan");
    yield* store.finish(
      { ...first!, run: "plan" },
      { text: "Review this", targets: ["reviewer", "tester"] },
      null,
      roster,
    );
    const [reviewer, tester] = yield* store.pending;
    assert.isDefined(reviewer);
    assert.isDefined(tester);
    const cancel = (j: NonNullable<typeof reviewer>) => ({
      kind: "cancelHandoff" as const,
      seq: j.seq,
      attempt: j.attempt,
      handle: j.handle,
    });
    assert.isTrue(
      yield* Effect.isFailure(store.change(project, cancel(reviewer!), roster, "other")),
    );
    yield* store.change(project, cancel(reviewer!), roster, roomId);
    assert.isFalse(yield* store.allowed(reviewer!));
    yield* store.sent(reviewer!, "obsolete");
    yield* store.fail(reviewer!, "late error");
    yield* store.checked(tester!);
    assert.isTrue(yield* Effect.isFailure(store.change(project, cancel(tester!), roster, roomId)));
    assert.isTrue(yield* store.allowed(tester!));
    const room = (yield* store.read(project, undefined, roomId))!;
    assert.equal(room.deliveries.find((d) => d.handle === reviewer!.handle)?.state, "stopped");
    assert.isNull(room.deliveries.find((d) => d.handle === tester!.handle)?.cancellableAttempt);
    assert.deepEqual(
      (yield* store.pending).map((j) => j.handle),
      [tester!.handle],
    );
  }).pipe(Effect.provide(db)),
);

it.effect(
  "matches out-of-order answers to their question across pages and quotes only selected replies",
  () =>
    Effect.gen(function* () {
      const { store, post } = yield* fixture;
      yield* post("first", "@tester inspect the original");
      yield* post("second", "@reviewer inspect the newer question");
      const jobs = yield* store.pending;
      const first = jobs.find((j) => j.handle === "tester")!;
      const second = jobs.find((j) => j.handle === "reviewer")!;
      for (const j of [second, first]) {
        yield* store.sent(j, "run-" + j.handle);
        yield* store.finish(
          { ...j, run: "run-" + j.handle },
          { text: "Answer from " + j.handle, targets: [] },
          null,
          roster,
        );
      }
      const earlierPage = (yield* store.read(project, first.seq + 1))!;
      assert.lengthOf(earlierPage.answers, 1);
      const answer = earlierPage.answers[0]!;
      assert.equal(answer.parentSeq, first.seq);
      assert.equal(answer.author, "tester");
      const latest = (yield* store.read(project))!;
      assert.isEmpty(latest.answers);
      const other = latest.messages.find((m) => m.parentSeq === second.seq)!;
      const duplicate = {
        kind: "post",
        mode: "auto",
        text: "Compare the selected evidence; @tester is quoted text.",
        requestId: "compare",
        reference: { handle: "reviewer", seqs: [answer.seq, other.seq] },
      } as const;
      yield* store.change(project, duplicate, roster);
      yield* store.change(project, duplicate, roster);
      const pending = yield* store.pending;
      assert.lengthOf(pending, 1);
      const j = pending[0]!;
      assert.equal(j.handle, "reviewer");
      const prompt = yield* store.prepare(
        j,
        roster.map((p) => p.handle),
      );
      assert.include(prompt, answer.text);
      assert.include(prompt, other.text);
      assert.notInclude(prompt, "inspect the newer question");
      assert.deepEqual(
        (yield* store.read(project))?.messages.find((m) => m.seq === j.seq)?.reference,
        duplicate.reference,
      );
      assert.isTrue(
        yield* Effect.isFailure(
          store.change(
            project,
            { ...duplicate, reference: { ...duplicate.reference, seqs: [other.seq] } },
            roster,
          ),
        ),
      );
      assert.isTrue(
        yield* Effect.isFailure(
          store.change(
            project,
            { ...duplicate, requestId: "outside", reference: { handle: "tester", seqs: [999999] } },
            roster,
          ),
        ),
      );
      yield* store.sent(j, "comparison");
      yield* store.finish(
        { ...j, run: "comparison" },
        { text: "Compared", targets: [] },
        null,
        roster,
      );
      const latestAnswer = (yield* store.read(project))!.messages.at(-1)!;
      assert.deepEqual(latestAnswer.question, { seq: j.seq, number: 3 });
    }).pipe(Effect.provide(db)),
);

it("preserves quote order and complete heavily escaped evidence within the allowed size", () => {
  const text = "\u0001".repeat(3998);
  const first = { seq: 4, author: "first", text: text + "A" };
  const second = { seq: 7, author: "second", text: text + "B" };
  const prompt = roomPrompt(
    "reviewer",
    ["reviewer"],
    [{ seq: 9, author: null, text: "Compare" }, second, first],
    [4, 7],
  );
  const evidence = prompt
    .split("\n")
    .slice(-3)
    .map((line) => JSON.parse(line));
  assert.deepEqual(evidence, [
    { quotedReply: 4, from: "first", message: first.text },
    { quotedReply: 7, from: "second", message: second.text },
    { from: "user", message: "Compare" },
  ]);
});

it.effect("fences running handoff stops by room, attempt, and run even after publication", () =>
  Effect.gen(function* () {
    const { store } = yield* fixture;
    const roomId = "running-stop";
    yield* store.change(project, { kind: "create" }, roster, roomId);
    yield* store.change(
      project,
      { kind: "post", requestId: "start", text: "@developer implement" },
      roster,
      roomId,
    );
    const [start] = yield* store.pending;
    yield* store.sent(start!, "implementation");
    const initialRoom = (yield* store.read(project, undefined, roomId))!;
    assert.equal(initialRoom.deliveries[0]?.runningAttempt, start!.attempt);
    assert.deepEqual(
      yield* store.runningHandoff(
        project,
        {
          kind: "stopHandoff",
          seq: start!.seq,
          handle: start!.handle,
          attempt: start!.attempt,
        },
        roomId,
      ),
      { thread: start!.thread, run: "implementation" },
    );
    yield* store.finish(
      { ...start!, run: "implementation" },
      { text: "Ready to review", targets: ["tester", "reviewer"] },
      null,
      roster,
    );
    const jobs = yield* store.pending;
    const review = jobs.find((j) => j.handle === "reviewer")!;
    const test = jobs.find((j) => j.handle === "tester")!;
    const stop = {
      kind: "stopHandoff",
      handle: review.handle,
      seq: review.seq,
      attempt: review.attempt,
    } as const;
    assert.isTrue(yield* Effect.isFailure(store.runningHandoff(project, stop, roomId)));
    yield* store.sent(review, "old-review");
    const old = { ...review, run: "old-review" };
    assert.isTrue(yield* Effect.isFailure(store.runningHandoff(project, stop, "different-room")));
    assert.isTrue(
      yield* Effect.isFailure(
        store.runningHandoff(project, { ...stop, attempt: stop.attempt + 1 }, roomId),
      ),
    );
    assert.deepEqual(yield* store.runningHandoff(project, stop, roomId), {
      thread: review.thread,
      run: old.run,
    });
    yield* store.fail(old, "Provider unavailable");
    yield* store.change(
      project,
      { kind: "retry", handle: old.handle, seq: old.seq },
      roster,
      roomId,
    );
    const retry = (yield* store.pending).find((j) => j.handle === review.handle)!;
    yield* store.sent(retry, "new-review");
    const current = { ...retry, run: "new-review" };
    assert.isTrue(yield* Effect.isFailure(store.runningHandoff(project, stop, roomId)));
    yield* store.recordInterrupted(old);
    yield* store.recordInterrupted({ ...current, run: old.run });
    assert.deepEqual(
      yield* store.runningHandoff(project, { ...stop, attempt: current.attempt }, roomId),
      { thread: current.thread, run: current.run },
    );
    yield* store.finish(current, { text: "Accepted", targets: [] }, null, roster);
    yield* store.recordInterrupted(old);
    yield* store.recordInterrupted(current);
    yield* store.sent(test, "test");
    yield* store.recordInterrupted({ ...test, run: "test" });
    yield* store.finish(
      { ...test, run: "test" },
      { text: "Interrupted", targets: [] },
      null,
      roster,
    );
    const view = (yield* store.read(project, undefined, roomId))!;
    assert.equal(view.deliveries.find((d) => d.handle === "reviewer")?.state, "done");
    assert.equal(view.deliveries.find((d) => d.handle === "tester")?.state, "stopped");
    assert.deepEqual(
      view.messages.filter((m) => m.parentSeq === review.seq).map((m) => m.text),
      ["Accepted"],
    );
  }).pipe(Effect.provide(db)),
);

it("shows only explicitly published fragments and withholds partial control lines", () => {
  assert.isNull(publicRoomPreview("ROOM_RE", true, false));
  assert.isNull(publicRoomPreview("ROOM_REPLY: private draft</mm:think>", true, true));
  assert.isNull(publicRoomPreview("ROOM_REPLY: private draft", true, true));
  assert.equal(
    publicRoomPreview("<mm:think>draft</mm:think>ROOM_REPLY: Ready", true, true),
    "Ready",
  );
  assert.equal(publicRoomPreview("ROOM_REPLY: Ready\nHAND", true, false), "Ready");
  assert.equal(publicRoomPreview("ROOM_REPLY: Ready\nHANDOFF: @tester", true, false), "Ready");
});

it.effect("keeps later turns out of history until every member settles, then publishes FIFO", () =>
  Effect.gen(function* () {
    const { store, post } = yield* fixture;
    yield* post("first", "@tester @reviewer OK");
    const enqueue = (requestId: string) =>
      store.change(
        project,
        {
          kind: "post",
          ordered: true,
          requestId,
          text: "@developer " + requestId,
        },
        roster,
      );
    yield* enqueue("O");
    yield* enqueue("O");
    yield* enqueue("removed");
    yield* enqueue("third");
    yield* store.change(
      project,
      { kind: "moveQueued", requestId: "third", target: "O", after: false },
      roster,
    );
    assert.deepEqual(
      (yield* store.read(project))!.outbox.map((m) => m.requestId),
      ["third", "O", "removed"],
    );
    yield* store.change(
      project,
      { kind: "moveQueued", requestId: "third", target: "removed", after: true },
      roster,
    );
    yield* store.change(project, { kind: "removeQueued", requestId: "removed" }, roster);
    const [first, second] = yield* store.pending;
    yield* store.fail(first!, "offline");
    assert.deepEqual(
      (yield* store.pending).map((j) => j.handle),
      [second!.handle],
    );
    const waiting = yield* store.read(project);
    assert.deepEqual(
      waiting!.messages.map((m) => m.text),
      ["@tester @reviewer OK"],
    );
    assert.deepEqual(
      waiting!.outbox.map((m) => m.requestId),
      ["O", "third"],
    );
    yield* store.fail(second!, "offline");
    const [next] = yield* store.pending;
    assert.equal(next!.handle, "developer");
    assert.equal((yield* store.read(project))!.messages.at(-1)!.text, "@developer O");
    yield* store.fail(next!, "offline");
    yield* store.pending;
    assert.equal((yield* store.read(project))!.messages.at(-1)!.text, "@developer third");
  }).pipe(Effect.provide(db)),
);

it.effect("pins each member selection and preserves the dispatched model after a room edit", () =>
  Effect.gen(function* () {
    const { store } = yield* fixture;
    const p = roster[0]!;
    const options = [{ id: "reasoningEffort", value: "high" }];
    const available = [
      {
        ...p,
        models: [
          { slug: "model", name: "Base" },
          {
            slug: "review",
            name: "Review",
            capabilities: {
              optionDescriptors: [
                {
                  type: "select" as const,
                  id: "reasoningEffort",
                  label: "Effort",
                  options: [{ id: "high", label: "High" }],
                },
              ],
            },
          },
        ],
      },
    ];
    const selection = { instanceId: p.handle, model: "review", options };
    const change = (c: import("@goat/contracts").SuperRoomChange) => {
      if (c.kind === "stopHandoff") throw new Error("unexpected");
      return store.change(project, c, available, "configured");
    };
    assert.isTrue(
      yield* Effect.isFailure(
        change({ kind: "create", selections: [{ ...selection, model: "gone" }] }),
      ),
    );
    yield* change({ kind: "create", selections: [selection] });
    yield* change({ kind: "post", requestId: "question", text: "Hello", mode: "all" });
    yield* change({ kind: "memberModel", selection: p.modelSelection });
    const [job] = yield* store.pending;
    assert.deepEqual(JSON.parse(job!.model), selection);
    const view = yield* store.read(project, undefined, "configured");
    assert.deepEqual(view?.deliveries[0]?.modelSelection, selection);
    assert.deepEqual(view?.members[0]?.modelSelection, p.modelSelection);
  }).pipe(Effect.provide(db)),
);

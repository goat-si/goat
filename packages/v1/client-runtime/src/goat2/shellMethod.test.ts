import { describe, expect, it } from "@effect/vitest";
import type { ThreadCard } from "@goat2/contracts-rs";
import { projectShellSnapshot } from "./shellProjection.ts";

const card = (id: string): ThreadCard => ({ id, kind: "human", title: id, projectId: null, botId: null, parent: null, engine: { providerInstanceId: "codex", modelSelection: { instanceId: "codex", model: "model" }, runtimeMode: "full-access", cwd: "/repo" }, engineRef: null, status: "idle", needsYou: null, latestAnswerExcerpt: "", children: { total: 0, running: 0, needsYou: 0 }, followUpMode: "steer", archivedAt: null, updatedAt: "2026-11-01T00:00:00Z", epoch: "epoch", appliedSeq: 1, cardSeq: 1 } as ThreadCard);

describe("GOAT 2 shell method", () => {
  it("projects the host cwd and worktree mode, and accepts older cards", () => {
    const current = { ...card("current"), effectiveCwd: "/actual", workspace: { mode: "worktree", root: "/repo", worktreePath: null, branch: null, baseRef: null, managed: true, preparation: null } } as ThreadCard;
    const [shell, old] = projectShellSnapshot([current, card("old")], [], "host").threads;
    expect(shell).toMatchObject({ effectiveCwd: "/actual", workspaceMode: "worktree", worktreePath: null });
    expect(old?.effectiveCwd).toBeUndefined();
    expect(old?.workspaceMode).toBeUndefined();
    const encoded = Schema.encodeSync(OrchestrationV2ThreadShellJson)(shell!);
    expect(Schema.decodeUnknownSync(OrchestrationV2ThreadShellJson)(encoded)).toMatchObject({ effectiveCwd: "/actual", workspaceMode: "worktree" });
    expect(presentThreadShell(EnvironmentId.make("host"), shell!).source.effectiveCwd).toBe("/actual");
  });
  it("keeps a thread whose host cwd is blank and leaves the cwd out", () => {
    const blank = { ...card("blank"), effectiveCwd: "   " } as ThreadCard;
    const [shell] = projectShellSnapshot([blank], [], "host").threads;
    expect(shell?.id).toBe("blank");
    expect(shell?.effectiveCwd).toBeUndefined();
  });
  it("skips a card that v1 cannot decode", () => {
    const invalid = { ...card("invalid"), updatedAt: "not-a-date" };
    expect(projectShellSnapshot([invalid, card("valid")], [], "host").threads.map(t => t.id)).toEqual(["valid"]);
  });
});

import { Effect, Fiber, Option, Queue, Schema, Stream, SubscriptionRef } from "effect";
import { EnvironmentId, OrchestrationV2ThreadShellJson, ORCHESTRATION_V2_WS_METHODS } from "@goat/contracts";
import { Goat2PenConnectionTarget, AVAILABLE_CONNECTION_STATE, type PreparedConnection } from "../connection/model.ts";
import * as Supervisor from "../connection/supervisor.ts";
import * as Persistence from "../platform/persistence.ts";
import * as Loader from "../state/shellSnapshotHttp.ts";
import { makeEnvironmentShellState } from "../state/shell.ts";
import { presentThreadShell } from "../state/models.ts";
import { threadWokeAt } from "../state/threadSettled.ts";
import { makeGoat2RpcSession } from "./session.ts";
import { makeGoat2Wire } from "./wire.ts";
import {
  CARD_UPDATE_BATCH_MS,
  clearDefaultGoat2ShellCursorStoreForTests,
  createGoat2ShellCursorStore,
  decodeRemoteMachineThreadId,
  encodeRemoteMachineThreadId,
  registerGoat2Methods,
  setDefaultGoat2ShellCursorPersistence,
  subscribeGoat2Shell,
  type Goat2ShellBaseline,
} from "./shellMethod.ts";
import { makeHostDouble } from "./testing/hostDouble.ts";
import { getGoat2ThreadFollowUpMode } from "./threadRegistry.ts";
import { wireThread } from "./remoteThreadIdentity.ts";

const at = "2026-11-01T00:00:00Z";
const hostWithSnapshot = () => makeHostDouble({ subscriptions: {
  subscribe_cards: [{ type: "card_changed", card: { ...card("one"), status: "needs_you", needsYou: { kind: "question", summary: "ask" } } }, { type: "cards_caught_up", cursor: { epoch: "epoch", cardSeq: 1 } }],
  subscribe_projects: [{ type: "projects", projects: [{ id: "real", title: "Real", workspaceRoot: "/real", defaultModelSelection: null, scripts: [], createdAt: at, updatedAt: at, deletedAt: null }] }],
  subscribe_inbox: [{ type: "inbox", items: [{ status: "open", dock: { threadId: "one", requestId: "request" }, createdAt: at } as never] }],
} });

describe("GOAT 2 shell stream", () => {
  it("exposes a remote card's request hint without inventing a request id", async () => {
    const machine = { nodeId: "peer-1", name: "Mac Studio" };
    const host = makeHostDouble({ subscriptions: {
      subscribe_cards: [{ type: "card_changed", card: { ...card("same"), machine, status: "needs_you", openAsks: 3, needsYou: { kind: "usage_limit", summary: "Latest request" } } }, { type: "cards_caught_up", cursor: { epoch: "e", cardSeq: 1 } }],
      subscribe_projects: [{ type: "projects", projects: [] }],
      subscribe_inbox: [{ type: "inbox", items: [] }],
    } });
    const snapshot = await Effect.runPromise(Effect.scoped(Effect.gen(function* () {
      const wire = yield* makeGoat2Wire(host.socket);
      return yield* subscribeGoat2Shell(wire, {}, { includeRemote: true }).pipe(
        Stream.filter((entry) => entry.kind === "snapshot"), Stream.runHead, Effect.map(Option.getOrThrow),
      );
    })));
    expect(snapshot).toMatchObject({ kind: "snapshot", snapshot: { threads: [
      { id: "goat2-remote:peer-1:same", remoteMachine: machine, remoteNeedsYou: true, remoteOpenAsks: 3, pendingRuntimeRequest: null },
    ] } });
    if (snapshot.kind !== "snapshot") throw new Error("expected snapshot");
    const thread = snapshot.snapshot.threads[0]!;
    const encoded = Schema.encodeSync(OrchestrationV2ThreadShellJson)(thread);
    expect(Schema.decodeUnknownSync(OrchestrationV2ThreadShellJson)(encoded).remoteOpenAsks).toBe(3);
    const { remoteOpenAsks: _count, ...oldThread } = encoded;
    expect(Schema.decodeUnknownSync(OrchestrationV2ThreadShellJson)(oldThread).remoteOpenAsks).toBeUndefined();
  });
  it("preserves the request hint from a peer without openAsks", async () => {
    const machine = { nodeId: "peer-1", name: "Mac Studio" };
    const host = makeHostDouble({ subscriptions: {
      subscribe_cards: [{ type: "card_changed", card: { ...card("old"), machine, status: "needs_you", needsYou: { kind: "question", summary: "Question" } } }, { type: "cards_caught_up", cursor: { epoch: "e", cardSeq: 1 } }],
      subscribe_projects: [{ type: "projects", projects: [] }],
      subscribe_inbox: [{ type: "inbox", items: [] }],
    } });
    const snapshot = await Effect.runPromise(Effect.scoped(Effect.gen(function* () {
      const wire = yield* makeGoat2Wire(host.socket);
      return yield* subscribeGoat2Shell(wire, {}, { includeRemote: true }).pipe(
        Stream.filter((entry) => entry.kind === "snapshot"), Stream.runHead, Effect.map(Option.getOrThrow),
      );
    })));
    expect(snapshot).toMatchObject({ kind: "snapshot", snapshot: { threads: [
      { id: "goat2-remote:peer-1:old", remoteNeedsYou: true },
    ] } });
    if (snapshot.kind !== "snapshot") throw new Error("expected snapshot");
    expect(snapshot.snapshot.threads[0]?.remoteOpenAsks).toBeUndefined();
  });
  it("receives a remote card after the session raises fleet interest", async () => {
    let fleetSub = "";
    let cardsSub = "";
    let fleetReady!: () => void;
    const fleetSubscribed = new Promise<void>((resolve) => { fleetReady = resolve; });
    const machine = { nodeId: "remote", name: "Remote" };
    const host = makeHostDouble({
      subscriptions: {
        subscribe_cards: [{ type: "cards_caught_up", cursor: { epoch: "epoch", cardSeq: 0 } }],
        subscribe_projects: [{ type: "projects", projects: [] }],
        subscribe_inbox: [{ type: "inbox", items: [] }],
      },
      onSend: (frame, { push }) => {
        if (frame.type === "subscribe_fleet") { fleetSub = frame.subId; fleetReady(); }
        if (frame.type === "subscribe_cards") {
          cardsSub = frame.subId;
          push({ type: "fleet", subId: fleetSub, snapshot: { machines: [{ status: { machine, state: "online" } }] } });
        }
        if (frame.type === "set_machine_interest" && frame.level === "visible") {
          push({ type: "card_changed", subId: cardsSub, card: { ...card("remote-thread"), machine } });
        }
      },
    });
    const remote = await Effect.runPromise(Effect.scoped(Effect.gen(function* () {
      const target = new Goat2PenConnectionTarget({ environmentId: EnvironmentId.make("machine"), label: "Machine", connectionId: "pen", nodeId: "pen-node", noisePub: "key", relays: [], phoneKeyRef: "ref" });
      const session = yield* makeGoat2RpcSession({ environmentId: target.environmentId, label: target.label, target, httpBaseUrl: "http://pen.invalid", socketUrl: "ws://pen.invalid/ws", httpAuthorization: null }, host.socket, { subscribeProvidersOnConnect: false });
      yield* session.ready;
      yield* Effect.promise(() => fleetSubscribed);
      return yield* session.client[ORCHESTRATION_V2_WS_METHODS.subscribeShell]({}).pipe(
        Stream.filter((item) =>
          (item.kind === "thread.updated" && item.thread.remoteMachine?.nodeId === "remote") ||
          (item.kind === "snapshot" && item.snapshot.threads.some((thread) => thread.remoteMachine?.nodeId === "remote")),
        ),
        Stream.runHead,
        Effect.map(Option.getOrThrow),
      );
    })));
    expect(JSON.stringify(remote)).toContain('"remoteMachine":{"nodeId":"remote","name":"Remote"}');
    expect(host.sent.filter((frame) => frame.type === "set_machine_interest")).toMatchObject([{ machine, level: "visible" }]);
  });
  it("normalizes whitespace folder names", () => {
    const c = card("spaces");
    const snap = projectShellSnapshot([{ ...c, engine: { ...c.engine, cwd: "   " } }], [], "host");
    expect(snap.projects[0]).toMatchObject({ title: "No folder", workspaceRoot: "/" });
  });
  it("waits for all initial data and delivers live changes, folders and resets", async () => {
    const host = hostWithSnapshot();
    const result = await Effect.runPromise(Effect.scoped(Effect.gen(function* () {
      const wire = yield* makeGoat2Wire(host.socket);
      const items = yield* Queue.unbounded<import("@goat/contracts").OrchestrationV2ShellStreamItem>();
      const fiber = yield* Effect.forkChild(Stream.runForEach(subscribeGoat2Shell(wire, { afterSequence: 999 }), item => Queue.offer(items, item)));
      const initial = yield* Queue.take(items); const synchronized = yield* Queue.take(items);
      const followUpMode = getGoat2ThreadFollowUpMode(wire, "one");
      const sub = host.sent.find(f => f.type === "subscribe_cards");
      if (!sub || sub.type !== "subscribe_cards") throw new Error("missing cards subscription");
      host.push({ type: "card_changed", subId: sub.subId, card: { ...card("one"), cardSeq: 1, fenced: { at, reason: "write_failed" } } });
      const republish = yield* Queue.take(items);
      host.push({ type: "card_changed", subId: sub.subId, card: { ...card("one"), cardSeq: 2, archivedAt: at } });
      const archive = [yield* Queue.take(items)];
      host.push({ type: "card_removed", subId: sub.subId, threadId: "one", cardSeq: 3 });
      const removal = [yield* Queue.take(items)];
      host.push({ type: "cards_reset", subId: sub.subId, reason: "epoch_changed", epoch: "new" });
      host.push({ type: "card_changed", subId: sub.subId, card: { ...card("new"), cardSeq: 1 } });
      host.push({ type: "cards_caught_up", subId: sub.subId, cursor: { epoch: "new", cardSeq: 1 } });
      const rebuilt = yield* Queue.take(items); const resync = yield* Queue.take(items);
      yield* Fiber.interrupt(fiber);
      return { initial, synchronized, followUpMode, republish, archive, removal, rebuilt, resync, sent: host.sent };
    })).pipe(Effect.timeout("10 seconds")));
    expect(result.initial).toMatchObject({ kind: "snapshot", snapshot: { projects: expect.arrayContaining([expect.objectContaining({ id: "real" })]), threads: [expect.objectContaining({ pendingRuntimeRequest: expect.objectContaining({ id: "request" }) })] } });
    expect(result.synchronized.kind).toBe("synchronized");
    expect(result.followUpMode).toBe("steer");
    expect(result.sent.find(f => f.type === "subscribe_cards")).toMatchObject({ after: null });
    expect(result.republish).toMatchObject({ kind: "thread.updated", thread: { status: "interrupted" } });
    expect((result.republish as { sequence: number }).sequence).toBeGreaterThan((result.initial as { snapshot: { snapshotSequence: number } }).snapshot.snapshotSequence);
    // v1 keeps the archive in its own query (shellReducer.ts:161-177): archiving leaves the live shell as a removal.
    expect(result.archive).toMatchObject([{ kind: "thread.removed", location: "active", threadId: "one" }]);
    expect(result.removal).toMatchObject([{ kind: "project.removed", projectId: "goat2-folder:/repo" }]);
    expect(result.rebuilt).toMatchObject({ kind: "snapshot", snapshot: { threads: [expect.objectContaining({ id: "new" })] } });
    expect(result.resync.kind).toBe("synchronized");
  });
  it("keeps a folder and its valid threads when one card in it is invalid", async () => {
    const bad = { ...card("bad"), updatedAt: "not-a-date" };
    const host = makeHostDouble({ subscriptions: {
      subscribe_cards: [{ type: "card_changed", card: bad }, { type: "card_changed", card: card("good") }, { type: "cards_caught_up", cursor: { epoch: "e", cardSeq: 1 } }],
      subscribe_projects: [{ type: "projects", projects: [] }], subscribe_inbox: [{ type: "inbox", items: [] }],
    } });
    const live = await Effect.runPromise(Effect.scoped(Effect.gen(function* () {
      const wire = yield* makeGoat2Wire(host.socket);
      const items = yield* Queue.unbounded<import("@goat/contracts").OrchestrationV2ShellStreamItem>();
      const fiber = yield* Effect.forkChild(Stream.runForEach(subscribeGoat2Shell(wire, {}), item => Queue.offer(items, item)));
      const first = yield* Queue.take(items); yield* Queue.take(items);
      const sub = host.sent.find(f => f.type === "subscribe_cards");
      if (!sub || sub.type !== "subscribe_cards") throw new Error("missing cards subscription");
      host.push({ type: "card_changed", subId: sub.subId, card: { ...bad, cardSeq: 2 } });
      host.push({ type: "card_changed", subId: sub.subId, card: { ...card("other"), cardSeq: 3 } });
      const after = yield* Queue.take(items);
      yield* Fiber.interrupt(fiber);
      return { first, after };
    })).pipe(Effect.timeout("10 seconds")));
    expect(live.first).toMatchObject({ kind: "snapshot", snapshot: { projects: [expect.objectContaining({ id: "goat2-folder:/repo" })], threads: [expect.objectContaining({ id: "good" })] } });
    // the bad card's live change emits nothing; the next valid card arrives normally
    expect(live.after).toMatchObject({ kind: "thread.updated", thread: { id: "other", projectId: "goat2-folder:/repo" } });
  });
  it("survives refused projects and propagates a wire drop", async () => {
    const host = makeHostDouble({ subscriptions: { subscribe_cards: [{ type: "cards_caught_up", cursor: { epoch: "e", cardSeq: 0 } }], subscribe_projects: [{ type: "error", code: "unsupported", message: "no projects" }], subscribe_inbox: [{ type: "inbox", items: [] }] } });
    const error = await Effect.runPromise(Effect.scoped(Effect.gen(function* () {
      const wire = yield* makeGoat2Wire(host.socket);
      const ready = yield* Queue.unbounded<void>();
      const fiber = yield* Effect.forkChild(Effect.flip(Stream.runForEach(subscribeGoat2Shell(wire, {}), item => item.kind === "synchronized" ? Queue.offer(ready, undefined) : Effect.void)));
      yield* Queue.take(ready); host.drop(4001, "gone"); return yield* Fiber.join(fiber);
    })).pipe(Effect.timeout("10 seconds")));
    expect(error).toMatchObject({ code: 4001, reason: "gone" });
  });
  it("emits inbox and folder changes and fails on cards refusal", async () => {
    const host = hostWithSnapshot();
    const result = await Effect.runPromise(Effect.scoped(Effect.gen(function* () {
      const wire = yield* makeGoat2Wire(host.socket);
      const items = yield* Queue.unbounded<import("@goat/contracts").OrchestrationV2ShellStreamItem>();
      const fiber = yield* Effect.forkChild(Effect.flip(Stream.runForEach(subscribeGoat2Shell(wire, {}), item => Queue.offer(items, item))));
      yield* Queue.take(items); yield* Queue.take(items);
      const cards = host.sent.find(f => f.type === "subscribe_cards");
      const inbox = host.sent.find(f => f.type === "subscribe_inbox");
      if (!cards || cards.type !== "subscribe_cards" || !inbox || inbox.type !== "subscribe_inbox") throw new Error("subscriptions missing");
      host.push({ type: "inbox", subId: inbox.subId, items: [] });
      const inboxUpdate = yield* Queue.take(items);
      const second = card("two");
      host.push({ type: "card_changed", subId: cards.subId, card: { ...second, cardSeq: 2, engine: { ...second.engine, cwd: "/another" } } });
      const project = yield* Queue.take(items); const update = yield* Queue.take(items);
      host.push({ type: "error", subId: cards.subId, code: "denied", message: "cards denied" });
      const error = yield* Fiber.join(fiber);
      return { inboxUpdate, update, project, error };
    })).pipe(Effect.timeout("10 seconds")));
    expect(result.inboxUpdate).toMatchObject({ kind: "thread.updated", thread: { pendingRuntimeRequest: null } });
    expect(result.update).toMatchObject({ kind: "thread.updated", thread: { id: "two", projectId: "goat2-folder:/another" } });
    expect(result.project).toMatchObject({ kind: "project.updated", project: { id: "goat2-folder:/another" } });
    expect(result.error).toMatchObject({ code: "denied", message: "cards denied" });
  });
  it("feeds a real environment shell state through a GOAT 2 session", async () => {
    const host = hostWithSnapshot();
    const result = await Effect.runPromise(Effect.scoped(Effect.gen(function* () {
      const target = new Goat2PenConnectionTarget({ environmentId: EnvironmentId.make("machine"), label: "Machine", connectionId: "pen", nodeId: "node", noisePub: "key", relays: [], phoneKeyRef: "ref" });
      const prepared: PreparedConnection = { environmentId: target.environmentId, label: target.label, target, httpBaseUrl: "http://pen.invalid", socketUrl: "ws://pen.invalid/ws", httpAuthorization: null };
      const session = yield* makeGoat2RpcSession(prepared, host.socket, { recordIdentity: false });
      const supervisor = Supervisor.EnvironmentSupervisor.of({ target, state: yield* SubscriptionRef.make(AVAILABLE_CONNECTION_STATE), session: yield* SubscriptionRef.make(Option.some(session)), prepared: yield* SubscriptionRef.make(Option.some(prepared)), connect: Effect.void, disconnect: Effect.void, retryNow: Effect.void });
      const cache = Persistence.EnvironmentCacheStore.of({ loadShell: () => Effect.succeedNone, saveShell: () => Effect.void, loadShellMeta: () => Effect.succeedNone, saveShellMeta: () => Effect.void, loadThread: () => Effect.succeedNone, saveThread: () => Effect.void, removeThread: () => Effect.void, loadServerConfig: () => Effect.succeedNone, saveServerConfig: () => Effect.void, loadVcsRefs: () => Effect.succeedNone, saveVcsRefs: () => Effect.void, removeVcsRefs: () => Effect.void, clearVcsRefs: () => Effect.void, clear: () => Effect.void });
      const state = yield* makeEnvironmentShellState().pipe(Effect.provideService(Supervisor.EnvironmentSupervisor, supervisor), Effect.provideService(Persistence.EnvironmentCacheStore, cache), Effect.provideService(Loader.ShellSnapshotLoader, { load: () => Effect.succeedNone }));
      const first = yield* SubscriptionRef.changes(state).pipe(Stream.filter(s => Option.isSome(s.snapshot)), Stream.runHead, Effect.map(Option.getOrThrow));
      const changed = yield* Effect.forkChild(SubscriptionRef.changes(state).pipe(Stream.filter(s => Option.isSome(s.snapshot) && s.snapshot.value.threads[0]?.status === "interrupted"), Stream.runHead, Effect.map(Option.getOrThrow)));
      yield* Effect.yieldNow;
      const sub = host.sent.find(f => f.type === "subscribe_cards");
      if (!sub || sub.type !== "subscribe_cards") throw new Error("missing cards subscription");
      host.push({ type: "card_changed", subId: sub.subId, card: { ...card("one"), fenced: { at, reason: "write_failed" } } });
      return { first, updated: yield* Fiber.join(changed) };
    })).pipe(Effect.timeout("10 seconds")));
    expect(Option.getOrThrow(result.first.snapshot).threads).toEqual([expect.objectContaining({ id: "one" })]);
    expect(Option.getOrThrow(result.updated.snapshot).threads[0]).toMatchObject({ status: "interrupted" });
    expect(host.sent.some(f => f.type === "subscribe_cards")).toBe(true);
    expect(ORCHESTRATION_V2_WS_METHODS.subscribeShell).toBeTruthy();
  });

  it("resumes subscribe_cards with saved cursor (exact resume, unexpected drop resume, no live CardCursor advance, and cards_reset fallback)", async () => {
    const cursorStore = createGoat2ShellCursorStore();

    // 1. Cold open + live card_changed(cardSeq: 5) that must NOT advance CardCursor beyond cards_caught_up(cardSeq: 1)
    const host1 = makeHostDouble({
      subscriptions: {
        subscribe_cards: [
          { type: "card_changed", card: { ...card("one"), cardSeq: 1 } },
          { type: "cards_caught_up", cursor: { epoch: "ep-1", cardSeq: 1 } },
        ],
        subscribe_projects: [{ type: "projects", projects: [] }],
        subscribe_inbox: [{ type: "inbox", items: [] }],
      },
    });
    const firstRun = await Effect.runPromise(
      Effect.scoped(
        Effect.gen(function* () {
          const wire = yield* makeGoat2Wire(host1.socket);
          const q = yield* Queue.unbounded<import("@goat/contracts").OrchestrationV2ShellStreamItem>();
          const fiber = yield* Effect.forkChild(
            Stream.runForEach(subscribeGoat2Shell(wire, {}, { cursorStore, cardUpdateBatchMs: 20 }), (item) => Queue.offer(q, item)),
          );
          const snap = yield* Queue.take(q);
          yield* Queue.take(q); // synchronized
          const sub = host1.sent.find((f) => f.type === "subscribe_cards");
          if (!sub || sub.type !== "subscribe_cards") throw new Error("missing sub");
          host1.push({ type: "card_changed", subId: sub.subId, card: { ...card("one"), title: "Updated Live", cardSeq: 5 } });
          const liveUpd = yield* Queue.take(q);
          yield* Fiber.interrupt(fiber);
          return { snap, liveUpd };
        }),
      ).pipe(Effect.timeout("10 seconds")),
    );
    expect(firstRun.liveUpd).toMatchObject({ kind: "thread.updated", thread: { id: "one", title: "Updated Live" } });
    const afterLiveSeq = firstRun.liveUpd.kind === "thread.updated" ? firstRun.liveUpd.sequence : -1;
    // CardCursor must remain at cards_caught_up's cardSeq: 1 (NEVER advanced to 5 on live card_changed)
    expect(cursorStore.get("machine")?.cursor).toEqual({ epoch: "ep-1", cardSeq: 1 });

    // 2. Exact cursor resume with ZERO missed changes -> sends after: { epoch: "ep-1", cardSeq: 1 } and emits ONLY synchronized!
    const host2 = makeHostDouble({
      subscriptions: {
        subscribe_cards: (frame) => {
          expect(frame.after).toEqual({ epoch: "ep-1", cardSeq: 1 });
          return [{ type: "cards_caught_up", cursor: { epoch: "ep-1", cardSeq: 5 } }];
        },
        subscribe_projects: [{ type: "projects", projects: [] }],
        subscribe_inbox: [{ type: "inbox", items: [] }],
      },
    });
    const cleanItems = await Effect.runPromise(
      Effect.scoped(
        Effect.gen(function* () {
          const wire = yield* makeGoat2Wire(host2.socket);
          return yield* Stream.runCollect(
            Stream.take(subscribeGoat2Shell(wire, { afterSequence: afterLiveSeq }, { cursorStore }), 1),
          );
        }),
      ).pipe(Effect.timeout("10 seconds")),
    );
    expect(Array.from(cleanItems)).toEqual([{ kind: "synchronized" }]);
    expect(cursorStore.get("machine")?.cursor).toEqual({ epoch: "ep-1", cardSeq: 5 });

    // 3. Exact cursor resume with missed delta card -> emits ONLY project.updated + thread.updated + synchronized (no full snapshot!)
    const host3 = makeHostDouble({
      subscriptions: {
        subscribe_cards: (frame) => {
          expect(frame.after).toEqual({ epoch: "ep-1", cardSeq: 5 });
          const two = card("two");
          return [
            { type: "card_changed", card: { ...two, cardSeq: 6, engine: { ...two.engine, cwd: "/other" } } },
            { type: "cards_caught_up", cursor: { epoch: "ep-1", cardSeq: 6 } },
          ];
        },
        subscribe_projects: [{ type: "projects", projects: [] }],
        subscribe_inbox: [{ type: "inbox", items: [] }],
      },
    });
    const deltaItems = await Effect.runPromise(
      Effect.scoped(
        Effect.gen(function* () {
          const wire = yield* makeGoat2Wire(host3.socket);
          const q = yield* Queue.unbounded<import("@goat/contracts").OrchestrationV2ShellStreamItem>();
          const fiber = yield* Effect.forkChild(
            Effect.flip(
              Stream.runForEach(subscribeGoat2Shell(wire, { afterSequence: afterLiveSeq }, { cursorStore }), (item) => Queue.offer(q, item)),
            ),
          );
          const p = yield* Queue.take(q);
          const t = yield* Queue.take(q);
          const s = yield* Queue.take(q);
          // Unexpected transport drop marks disconnectedUnexpectedly = true
          host3.drop(4001, "network lost");
          const dropErr = yield* Fiber.join(fiber);
          return { p, t, s, dropErr };
        }),
      ).pipe(Effect.timeout("10 seconds")),
    );
    expect(deltaItems.p).toMatchObject({ kind: "project.updated", project: { id: "goat2-folder:/other" } });
    expect(deltaItems.t).toMatchObject({ kind: "thread.updated", thread: { id: "two", projectId: "goat2-folder:/other" } });
    expect(deltaItems.s.kind).toBe("synchronized");
    expect(deltaItems.dropErr).toMatchObject({ code: 4001 });
    expect(cursorStore.get("machine")?.disconnectedUnexpectedly).toBe(true);

    // 4. Reconnect with afterSequence: undefined after unexpected drop -> STILL sends after: { epoch: "ep-1", cardSeq: 6 } over wire
    //    and emits local snapshot (combining retained cards + wire delta) + synchronized!
    const host4 = makeHostDouble({
      subscriptions: {
        subscribe_cards: (frame) => {
          expect(frame.after).toEqual({ epoch: "ep-1", cardSeq: 6 });
          return [
            { type: "card_changed", card: { ...card("three"), cardSeq: 7 } },
            { type: "cards_caught_up", cursor: { epoch: "ep-1", cardSeq: 7 } },
          ];
        },
        subscribe_projects: [{ type: "projects", projects: [] }],
        subscribe_inbox: [{ type: "inbox", items: [] }],
      },
    });
    const dropResume = await Effect.runPromise(
      Effect.scoped(
        Effect.gen(function* () {
          const wire = yield* makeGoat2Wire(host4.socket);
          return yield* Stream.runCollect(
            Stream.take(subscribeGoat2Shell(wire, {}, { cursorStore }), 2),
          );
        }),
      ).pipe(Effect.timeout("10 seconds")),
    );
    const [reSnap, reSync] = Array.from(dropResume);
    expect(reSnap?.kind).toBe("snapshot");
    expect(reSync?.kind).toBe("synchronized");
    if (reSnap?.kind === "snapshot") {
      expect(reSnap.snapshot.threads.map((t) => t.id).sort()).toEqual(["one", "three", "two"]);
    }

    // 5. Host signals cards_reset (epoch_changed / invalid_cursor / too_far_behind / thread_missing) -> full snapshot fallback
    for (const reason of ["epoch_changed", "invalid_cursor", "too_far_behind", "thread_missing"] as const) {
      const seqNow = cursorStore.get("machine")?.lastSequence;
      const hostReset = makeHostDouble({
        subscriptions: {
          subscribe_cards: (frame) => {
            expect(frame.after).not.toBeNull();
            return [
              { type: "cards_reset", reason, epoch: `ep-${reason}` },
              { type: "card_changed", card: { ...card(`fresh-${reason}`), cardSeq: 1 } },
              { type: "cards_caught_up", cursor: { epoch: `ep-${reason}`, cardSeq: 1 } },
            ];
          },
          subscribe_projects: [{ type: "projects", projects: [] }],
          subscribe_inbox: [{ type: "inbox", items: [] }],
        },
      });
      const resetItems = await Effect.runPromise(
        Effect.scoped(
          Effect.gen(function* () {
            const wire = yield* makeGoat2Wire(hostReset.socket);
            return yield* Stream.runCollect(
              Stream.take(
                subscribeGoat2Shell(
                  wire,
                  seqNow !== undefined ? { afterSequence: seqNow } : {},
                  { cursorStore },
                ),
                2,
              ),
            );
          }),
        ).pipe(Effect.timeout("10 seconds")),
      );
      const [rSnap, rSync] = Array.from(resetItems);
      expect(rSnap?.kind).toBe("snapshot");
      expect(rSync?.kind).toBe("synchronized");
      if (rSnap?.kind === "snapshot") {
        expect(rSnap.snapshot.threads.map((t) => t.id)).toEqual([`fresh-${reason}`]);
      }
    }
  });

  it("coalesces rapid card_changed bursts over 250ms (<= 4 UI updates/sec) and preserves folder-before-thread order", async () => {
    expect(CARD_UPDATE_BATCH_MS).toBe(250);
    const cursorStore = createGoat2ShellCursorStore();
    const host = makeHostDouble({
      subscriptions: {
        subscribe_cards: [
          { type: "card_changed", card: { ...card("one"), cardSeq: 1 } },
          { type: "cards_caught_up", cursor: { epoch: "ep-batch", cardSeq: 1 } },
        ],
        subscribe_projects: [{ type: "projects", projects: [] }],
        subscribe_inbox: [{ type: "inbox", items: [] }],
      },
    });

    const res = await Effect.runPromise(
      Effect.scoped(
        Effect.gen(function* () {
          const wire = yield* makeGoat2Wire(host.socket);
          const emitted: Array<import("@goat/contracts").OrchestrationV2ShellStreamItem> = [];
          const q = yield* Queue.unbounded<import("@goat/contracts").OrchestrationV2ShellStreamItem>();
          const fiber = yield* Effect.forkChild(
            Stream.runForEach(subscribeGoat2Shell(wire, {}, { cursorStore }), (item) =>
              Effect.sync(() => { emitted.push(item); }).pipe(Effect.andThen(Queue.offer(q, item))),
            ),
          );
          yield* Queue.take(q); // snapshot
          yield* Queue.take(q); // synchronized
          const sub = host.sent.find((f) => f.type === "subscribe_cards");
          if (!sub || sub.type !== "subscribe_cards") throw new Error("missing sub");

          // 20 rapid updates to card "one" including moving it from /repo -> /tmp -> /final
          for (let i = 2; i <= 21; i++) {
            const cwd = i === 21 ? "/final" : i % 2 === 0 ? "/tmp" : "/repo";
            host.push({
              type: "card_changed",
              subId: sub.subId,
              card: { ...card("one"), title: `v-${i}`, cardSeq: i, engine: { ...card("one").engine, cwd } },
            });
          }
          // Expect exactly: project.updated(/final), thread.updated(one, v-21), project.removed(/repo)
          const item1 = yield* Queue.take(q);
          const item2 = yield* Queue.take(q);
          const item3 = yield* Queue.take(q);

          // Sustained burst: push updates every 30ms for ~600ms -> should emit <= 3 thread.updated batches!
          const countBeforeSustained = emitted.length;
          for (let step = 0; step < 18; step++) {
            host.push({
              type: "card_changed",
              subId: sub.subId,
              card: { ...card("one"), title: `sustained-${step}`, cardSeq: 22 + step, engine: { ...card("one").engine, cwd: "/final" } },
            });
            yield* Effect.sleep("30 millis");
          }
          // Wait one final batch window for the trailing update
          yield* Effect.sleep("300 millis");
          const sustainedUpdates = emitted.slice(countBeforeSustained).filter((i) => i.kind === "thread.updated");

          yield* Fiber.interrupt(fiber);
          return { item1, item2, item3, sustainedUpdates };
        }),
      ).pipe(Effect.timeout("10 seconds")),
    );

    expect(res.item1).toMatchObject({ kind: "project.updated", project: { id: "goat2-folder:/final" } });
    expect(res.item2).toMatchObject({ kind: "thread.updated", thread: { id: "one", title: "v-21", projectId: "goat2-folder:/final" } });
    expect(res.item3).toMatchObject({ kind: "project.removed", projectId: "goat2-folder:/repo" });
    expect(res.sustainedUpdates.length).toBeGreaterThanOrEqual(1);
    expect(res.sustainedUpdates.length).toBeLessThanOrEqual(4);
    const lastSustained = res.sustainedUpdates[res.sustainedUpdates.length - 1];
    expect(lastSustained).toMatchObject({ kind: "thread.updated", thread: { id: "one", title: "sustained-17" } });
  });

  it("flushes pending batched card changes before live cards_caught_up advances the saved cursor", async () => {
    const cursorStore = createGoat2ShellCursorStore();
    const envHello = {
      type: "phone_hello",
      hello: { protocolVersion: 1, minProtocolVersion: 1, capabilities: [], hostVersion: "test" },
      environmentId: "env-live-caught-up-flush",
      label: "Machine",
      phoneId: "abcdefghijklmnopqrstuvwxyz",
    };
    const host1 = makeHostDouble({
      hello: envHello,
      subscriptions: {
        subscribe_cards: [
          { type: "card_changed", card: { ...card("one"), title: "Initial", cardSeq: 1 } },
          { type: "cards_caught_up", cursor: { epoch: "ep-1", cardSeq: 1 } },
        ],
        subscribe_projects: [{ type: "projects", projects: [] }],
        subscribe_inbox: [{ type: "inbox", items: [] }],
      },
    });

    const firstRes = await Effect.runPromise(
      Effect.scoped(
        Effect.gen(function* () {
          const wire = yield* makeGoat2Wire(host1.socket);
          const q = yield* Queue.unbounded<import("@goat/contracts").OrchestrationV2ShellStreamItem>();
          const fiber = yield* Effect.forkChild(
            Effect.flip(Stream.runForEach(subscribeGoat2Shell(wire, {}, { cursorStore }), (item) => Queue.offer(q, item))),
          );
          yield* Queue.take(q); // snapshot
          yield* Queue.take(q); // synchronized
          const sub = host1.sent.find((f) => f.type === "subscribe_cards");
          if (!sub || sub.type !== "subscribe_cards") throw new Error("missing sub");

          // Push a live card_changed followed immediately (before 250ms batch fires) by live cards_caught_up, then drop!
          host1.push({ type: "card_changed", subId: sub.subId, card: { ...card("one"), title: "Before CaughtUp", cardSeq: 2 } });
          host1.push({ type: "cards_caught_up", subId: sub.subId, cursor: { epoch: "ep-1", cardSeq: 2 } });
          const flushed = yield* Queue.take(q);
          host1.drop(4001, "dropped right after caught_up");
          yield* Fiber.join(fiber);
          return flushed;
        }),
      ).pipe(Effect.timeout("10 seconds")),
    );

    expect(firstRes).toMatchObject({ kind: "thread.updated", thread: { id: "one", title: "Before CaughtUp" } });
    // Reconnect resumes from cursor cardSeq: 2 and retains the flushed card without losing it.
    const host2 = makeHostDouble({
      hello: envHello,
      subscriptions: {
        subscribe_cards: [{ type: "cards_caught_up", cursor: { epoch: "ep-1", cardSeq: 2 } }],
        subscribe_projects: [{ type: "projects", projects: [] }],
        subscribe_inbox: [{ type: "inbox", items: [] }],
      },
    });
    const resumed = await Effect.runPromise(
      Effect.scoped(
        Effect.gen(function* () {
          const wire = yield* makeGoat2Wire(host2.socket);
          return Array.from(yield* Stream.runCollect(Stream.take(subscribeGoat2Shell(wire, {}, { cursorStore }), 2)));
        }),
      ).pipe(Effect.timeout("10 seconds")),
    );
    expect(host2.sent.find((f) => f.type === "subscribe_cards")).toMatchObject({ after: { epoch: "ep-1", cardSeq: 2 } });
    expect(resumed[0]).toMatchObject({ kind: "snapshot", snapshot: { threads: [expect.objectContaining({ id: "one", title: "Before CaughtUp" })] } });
  });

  it("defaults to includeRemote: false, scopes remote cards under machine.nodeId when opted in, and only sends persisted after with matching baseline", async () => {
    const remoteMachine = { nodeId: "remote-1", name: "Mac Studio" };

    // 1. Default includeRemote: false ignores remote cards and sends after: null on cold start even when loadCursor has a saved cursor!
    const persistedCursor: import("@goat2/contracts-rs").CardCursor = {
      epoch: "ep-hub",
      cardSeq: 10,
      remotes: [{ nodeId: "remote-1", epoch: "ep-r1", cardSeq: 4 }],
    };
    const allLocalCards = [
      { ...card("local-1"), cardSeq: 5 },
      { ...card("shared-id"), title: "Local Shared", cardSeq: 10 },
      { ...card("local-2"), cardSeq: 11 },
    ];
    const allRemoteCards = [
      { ...card("shared-id"), title: "Remote Shared", machine: remoteMachine, cardSeq: 4 },
      { ...card("remote-thread-1"), machine: remoteMachine, cardSeq: 5 },
    ];
    const realisticSubscribeCards = (
      frame: Extract<import("./frames.ts").ClientFrame, { type: "subscribe_cards" }>,
    ) => {
      const localAfter = frame.after?.cardSeq ?? 0;
      const remoteAfter = frame.after?.remotes?.find((r) => r.nodeId === "remote-1")?.cardSeq ?? 0;
      const out: Array<Record<string, unknown>> = [];
      for (const c of allLocalCards) {
        if (c.cardSeq > localAfter) out.push({ type: "card_changed", card: c });
      }
      if (frame.includeRemote) {
        for (const c of allRemoteCards) {
          if (c.cardSeq > remoteAfter) out.push({ type: "card_changed", card: c });
        }
      }
      out.push({
        type: "cards_caught_up",
        cursor: {
          epoch: "ep-hub",
          cardSeq: 11,
          ...(frame.includeRemote
            ? { remotes: [{ nodeId: "remote-1", epoch: "ep-r1", cardSeq: 5 }] }
            : {}),
        },
      });
      return out as never;
    };

    const coldStore = createGoat2ShellCursorStore();
    const coldHost = makeHostDouble({
      subscriptions: {
        subscribe_cards: realisticSubscribeCards,
        subscribe_projects: [{ type: "projects", projects: [] }],
        subscribe_inbox: [{ type: "inbox", items: [] }],
      },
    });
    const coldOutcome = await Effect.runPromise(
      Effect.scoped(
        Effect.gen(function* () {
          const wire = yield* makeGoat2Wire(coldHost.socket);
          const items = Array.from(
            yield* Stream.runCollect(
              Stream.take(
                subscribeGoat2Shell(wire, {}, {
                  cursorStore: coldStore,
                  loadCursor: async () => persistedCursor,
                }),
                2,
              ),
            ),
          );
          return { sub: coldHost.sent.find((f) => f.type === "subscribe_cards"), items };
        }),
      ).pipe(Effect.timeout("10 seconds")),
    );
    // Default is includeRemote: false AND cold start without baseline sends after: null -> full snapshot!
    expect(coldOutcome.sub).toMatchObject({
      type: "subscribe_cards",
      includeRemote: false,
      after: null,
    });
    const coldSnap = coldOutcome.items[0];
    expect(coldSnap?.kind).toBe("snapshot");
    if (coldSnap?.kind === "snapshot") {
      expect(coldSnap.snapshot.threads.map((t) => t.id).sort()).toEqual(["local-1", "local-2", "shared-id"]);
    }

    // 2. Explicit includeRemote: true + restored matching initialCards baseline sends after: persistedCursor,
    //    merges ONLY deltas from host without losing prior cards, and tags remote cards with machine.nodeId!
    const muxStore = createGoat2ShellCursorStore();
    const persistedCursors: Array<import("@goat2/contracts-rs").CardCursor | null> = [];
    const muxHost = makeHostDouble({
      subscriptions: {
        subscribe_cards: realisticSubscribeCards,
        subscribe_projects: [{ type: "projects", projects: [] }],
        subscribe_inbox: [{ type: "inbox", items: [] }],
      },
    });

    const outcome = await Effect.runPromise(
      Effect.scoped(
        Effect.gen(function* () {
          const wire = yield* makeGoat2Wire(muxHost.socket);
          const q = yield* Queue.unbounded<import("@goat/contracts").OrchestrationV2ShellStreamItem>();
          const fiber = yield* Effect.forkChild(
            Stream.runForEach(
              subscribeGoat2Shell(
                wire,
                {},
                {
                  cursorStore: muxStore,
                  cardUpdateBatchMs: 20,
                  includeRemote: true,
                  initialCards: {
                    cursor: persistedCursor,
                    cards: [allLocalCards[0]!, allLocalCards[1]!, allRemoteCards[0]!],
                  },
                  loadCursor: async () => persistedCursor,
                  saveCursor: (_envId, cursor) => {
                    persistedCursors.push(cursor);
                  },
                },
              ),
              (item) => Queue.offer(q, item),
            ),
          );
          const initial = yield* Queue.take(q);
          yield* Queue.take(q); // synchronized
          const sub = muxHost.sent.find((f) => f.type === "subscribe_cards");
          if (!sub || sub.type !== "subscribe_cards") throw new Error("missing subscribe_cards");

          // Machine-scoped reset removes ONLY remote-1 cards and keeps local cards (including local "shared-id") alive!
          muxHost.push({
            type: "cards_reset",
            subId: sub.subId,
            machine: remoteMachine,
            reason: "epoch_changed",
            epoch: "ep-r1-new",
          });
          const resetItems = [yield* Queue.take(q), yield* Queue.take(q), yield* Queue.take(q)];

          // Remote card_changed arrives on the same Home/Hub socket and emits scoped under remote-1.
          muxHost.push({
            type: "card_changed",
            subId: sub.subId,
            card: { ...card("remote-thread-2"), machine: remoteMachine, title: "Remote Fresh", cardSeq: 1 },
          });
          const remoteFolderAdded = yield* Queue.take(q);
          const remoteAdded = yield* Queue.take(q);

          yield* Fiber.interrupt(fiber);
          return { sub, initial, resetItems, remoteFolderAdded, remoteAdded, target: wireThread(encodeRemoteMachineThreadId("remote-1", "shared-id"), wire) };
        }),
      ).pipe(Effect.timeout("10 seconds")),
    );

    const remoteSharedId = encodeRemoteMachineThreadId("remote-1", "shared-id");
    expect(outcome.target).toEqual({ threadId: "shared-id", machine: remoteMachine });
    const remoteThread1Id = encodeRemoteMachineThreadId("remote-1", "remote-thread-1");
    const remoteThread2Id = encodeRemoteMachineThreadId("remote-1", "remote-thread-2");
    expect(decodeRemoteMachineThreadId(remoteThread2Id)).toEqual({
      nodeId: "remote-1",
      threadId: "remote-thread-2",
    });
    expect(outcome.sub).toMatchObject({
      type: "subscribe_cards",
      includeRemote: true,
      after: persistedCursor,
    });
    // Baseline (local-1, local shared-id, remote shared-id) + deltas (local-2, remote-thread-1) ALL present!
    expect(outcome.initial).toMatchObject({
      kind: "snapshot",
      snapshot: {
        threads: expect.arrayContaining([
          expect.objectContaining({ id: "local-1" }),
          expect.objectContaining({ id: "local-2" }),
          expect.objectContaining({ id: "shared-id", title: "Local Shared" }),
          expect.objectContaining({ id: remoteSharedId, title: "Remote Shared", remoteMachine }),
          expect.objectContaining({ id: remoteThread1Id }),
        ]),
      },
    });
    // Machine-scoped reset removed ONLY remote-1 threads and remote-1's synthetic folder (local shared-id untouched).
    expect(outcome.resetItems).toEqual(
      expect.arrayContaining([
        expect.objectContaining({ kind: "thread.removed", threadId: remoteSharedId }),
        expect.objectContaining({ kind: "thread.removed", threadId: remoteThread1Id }),
        expect.objectContaining({ kind: "project.removed", projectId: "goat2-folder:remote:remote-1:/repo" }),
      ]),
    );
    expect(outcome.remoteFolderAdded).toMatchObject({
      kind: "project.updated",
      project: { id: "goat2-folder:remote:remote-1:/repo" },
    });
    expect(outcome.remoteAdded).toMatchObject({
      kind: "thread.updated",
      thread: { id: remoteThread2Id, title: "Remote Fresh", projectId: "goat2-folder:remote:remote-1:/repo" },
    });
    expect(persistedCursors.at(-1)).toEqual({
      epoch: "ep-hub",
      cardSeq: 11,
    });
  });

  it("persists and restores cold-start cursor + baseline through registerGoat2Methods default persistence, falling back safely on mismatch or missing baseline", async () => {
    const savedCursors = new Map<string, import("@goat2/contracts-rs").CardCursor>();
    const savedBaselines = new Map<string, Goat2ShellBaseline>();
    const allCards: ReadonlyArray<ThreadCard> = [
      { ...card("cold-1"), title: "Cold One", cardSeq: 1 },
      { ...card("cold-2"), title: "Cold Two", cardSeq: 2 },
      { ...card("cold-3"), title: "Delta Three", cardSeq: 3 },
    ];

    const makeDeltaHost = (cardsAvailable: ReadonlyArray<ThreadCard>, caughtUpSeq: number) =>
      makeHostDouble({
        hello: {
          type: "phone_hello",
          hello: { protocolVersion: 1, minProtocolVersion: 1, capabilities: [], hostVersion: "test" },
          environmentId: "env-cold-shell",
          label: "Cold Shell Host",
          phoneId: "abcdefghijklmnopqrstuvwxyz",
        },
        subscriptions: {
          subscribe_cards: (frame) => {
            const afterSeq = frame.after?.cardSeq ?? 0;
            return [
              ...cardsAvailable
                .filter((c) => c.cardSeq > afterSeq)
                .map((c) => ({ type: "card_changed" as const, card: c })),
              { type: "cards_caught_up" as const, cursor: { epoch: "ep-cold", cardSeq: caughtUpSeq } },
            ] as never;
          },
          subscribe_projects: [{ type: "projects", projects: [] }],
          subscribe_inbox: [{ type: "inbox", items: [] }],
        },
      });

    setDefaultGoat2ShellCursorPersistence({
      loadCursor: (envId) => savedCursors.get(envId) ?? null,
      saveCursor: (envId, cursor) => {
        if (cursor === null) savedCursors.delete(envId);
        else savedCursors.set(envId, cursor);
      },
      loadBaseline: (envId) => savedBaselines.get(envId) ?? null,
      saveBaseline: (envId, baseline) => {
        if (baseline === null) savedBaselines.delete(envId);
        else savedBaselines.set(envId, baseline);
      },
    });

    try {
      const methods = registerGoat2Methods();

      // Session 1: initial subscribe via registerGoat2Methods() persists both cursor and baseline (without realProjects).
      const host1 = makeDeltaHost(allCards.slice(0, 2), 2);
      await Effect.runPromise(
        Effect.scoped(
          Effect.gen(function* () {
            const wire = yield* makeGoat2Wire(host1.socket);
            yield* Stream.runCollect(
              Stream.take(methods[ORCHESTRATION_V2_WS_METHODS.subscribeShell](wire, {}), 2),
            );
          }),
        ).pipe(Effect.timeout("10 seconds")),
      );
      expect(savedCursors.get("env-cold-shell")).toEqual({ epoch: "ep-cold", cardSeq: 2 });
      expect(host1.sent.find((frame) => frame.type === "subscribe_cards")).toMatchObject({ includeRemote: true });
      expect(savedBaselines.get("env-cold-shell")?.cursor).toEqual({ epoch: "ep-cold", cardSeq: 2 });
      expect(savedBaselines.get("env-cold-shell")?.realProjects).toBeUndefined();

      // Simulate cold process restart by clearing the in-memory cursorStore.
      clearDefaultGoat2ShellCursorStoreForTests();

      // Session 2: cold start via registerGoat2Methods() (no explicit options!) sends persisted `after`
      // and merges only the delta card while preserving prior cards!
      const host2 = makeDeltaHost(allCards, 3);
      const session2 = await Effect.runPromise(
        Effect.scoped(
          Effect.gen(function* () {
            const wire = yield* makeGoat2Wire(host2.socket);
            const items = Array.from(
              yield* Stream.runCollect(
                Stream.take(methods[ORCHESTRATION_V2_WS_METHODS.subscribeShell](wire, {}), 2),
              ),
            );
            return { sub: host2.sent.find((f) => f.type === "subscribe_cards"), items };
          }),
        ).pipe(Effect.timeout("10 seconds")),
      );
      expect(session2.sub).toMatchObject({
        type: "subscribe_cards",
        after: { epoch: "ep-cold", cardSeq: 2 },
      });
      expect(session2.items[0]?.kind).toBe("snapshot");
      if (session2.items[0]?.kind === "snapshot") {
        expect(session2.items[0].snapshot.threads.map((t) => t.id).sort()).toEqual([
          "cold-1",
          "cold-2",
          "cold-3",
        ]);
      }
      expect(savedCursors.get("env-cold-shell")).toEqual({ epoch: "ep-cold", cardSeq: 3 });

      // Mismatched cursor vs baseline safely falls back to after: null (full snapshot, never drops prior cards).
      savedCursors.set("env-cold-shell", { epoch: "ep-cold", cardSeq: 99 });
      const hostMismatch = makeDeltaHost(allCards, 3);
      const mismatchOut = await Effect.runPromise(
        Effect.scoped(
          Effect.gen(function* () {
            const wire = yield* makeGoat2Wire(hostMismatch.socket);
            const items = Array.from(
              yield* Stream.runCollect(
                Stream.take(methods[ORCHESTRATION_V2_WS_METHODS.subscribeShell](wire, {}), 2),
              ),
            );
            return { sub: hostMismatch.sent.find((f) => f.type === "subscribe_cards"), items };
          }),
        ).pipe(Effect.timeout("10 seconds")),
      );
      expect(mismatchOut.sub).toMatchObject({ type: "subscribe_cards", after: null });
      if (mismatchOut.items[0]?.kind === "snapshot") {
        expect(mismatchOut.items[0].snapshot.threads.map((t) => t.id).sort()).toEqual([
          "cold-1",
          "cold-2",
          "cold-3",
        ]);
      }

      // Missing baseline safely falls back to after: null.
      savedBaselines.delete("env-cold-shell");
      const hostMissing = makeDeltaHost(allCards, 3);
      const missingOut = await Effect.runPromise(
        Effect.scoped(
          Effect.gen(function* () {
            const wire = yield* makeGoat2Wire(hostMissing.socket);
            const items = Array.from(
              yield* Stream.runCollect(
                Stream.take(methods[ORCHESTRATION_V2_WS_METHODS.subscribeShell](wire, {}), 2),
              ),
            );
            return { sub: hostMissing.sent.find((f) => f.type === "subscribe_cards"), items };
          }),
        ).pipe(Effect.timeout("10 seconds")),
      );
      expect(missingOut.sub).toMatchObject({ type: "subscribe_cards", after: null });
      if (missingOut.items[0]?.kind === "snapshot") {
        expect(missingOut.items[0].snapshot.threads.map((t) => t.id).sort()).toEqual([
          "cold-1",
          "cold-2",
          "cold-3",
        ]);
      }
    } finally {
      setDefaultGoat2ShellCursorPersistence(null);
    }
  });

  it("maps remote launchedBy onto phone keys so remote children fold under their launcher", async () => {
    const cc02 = { nodeId: "cc-02", name: "cc-02" };
    const cc03 = { nodeId: "cc-03", name: "cc-03" };
    const hostPenNodeId = "pen-node-mac-studio";
    const coordinator = { ...card("thr-coord"), title: "Coordinator", status: "idle" };
    const remoteChildA = {
      ...card("thr-remote-a"),
      title: "Lane A on cc-02",
      machine: cc02,
      status: "running",
      launchedBy: {
        kind: "launch",
        threadId: "thr-coord",
        environmentId: hostPenNodeId,
        environmentLabel: "Mac Studio",
        threadTitle: "Coordinator",
        via: "thread_launch",
      },
    } as ThreadCard;
    const remoteChildB = {
      ...card("thr-remote-b"),
      title: "Lane B on cc-03",
      machine: cc03,
      unread: true,
      launchedBy: {
        kind: "launch",
        threadId: "thr-coord",
        environmentId: hostPenNodeId,
        environmentLabel: "Mac Studio",
        threadTitle: "Coordinator",
        via: "thread_launch",
      },
    } as ThreadCard;
    const remoteSameMachineChild = {
      ...card("thr-remote-a-sub"),
      title: "Same-machine child on cc-02",
      machine: cc02,
      launchedBy: {
        kind: "launch",
        threadId: "thr-remote-a",
        environmentId: null,
        environmentLabel: null,
        threadTitle: "Lane A on cc-02",
        via: "thread_launch",
      },
    } as ThreadCard;
    const remoteCrossMachineChild = {
      ...card("thr-remote-cross"),
      title: "Cross-remote child on cc-03",
      machine: cc03,
      launchedBy: {
        kind: "launch",
        threadId: "thr-remote-a",
        environmentId: cc02.nodeId,
        environmentLabel: "cc-02",
        threadTitle: "Lane A on cc-02",
        via: "thread_launch",
      },
    } as ThreadCard;
    // Same threadId as local coordinator, but launchedBy explicitly names another remote machine:
    // must NOT misfold under the local coordinator.
    const remoteCollidingIdChild = {
      ...card("thr-remote-collide"),
      title: "Colliding ID launcher on cc-02",
      machine: cc03,
      launchedBy: {
        kind: "launch",
        threadId: "thr-coord",
        environmentId: cc02.nodeId,
        environmentLabel: "cc-02",
        threadTitle: "Remote coordinator",
        via: "thread_launch",
      },
    } as ThreadCard;

    const host = makeHostDouble({
      subscriptions: {
        subscribe_cards: [
          { type: "card_changed", card: coordinator },
          { type: "card_changed", card: remoteChildA },
          { type: "card_changed", card: remoteChildB },
          { type: "card_changed", card: remoteSameMachineChild },
          { type: "card_changed", card: remoteCrossMachineChild },
          { type: "card_changed", card: remoteCollidingIdChild },
          { type: "cards_caught_up", cursor: { epoch: "e", cardSeq: 1 } },
        ],
        subscribe_projects: [{ type: "projects", projects: [] }],
        subscribe_inbox: [{ type: "inbox", items: [] }],
      },
    });
    const target = new Goat2PenConnectionTarget({
      environmentId: EnvironmentId.make("machine"),
      label: "Machine",
      connectionId: "pen",
      nodeId: hostPenNodeId,
      noisePub: "key",
      relays: [],
      phoneKeyRef: "ref",
    });
    const snapshot = await Effect.runPromise(
      Effect.scoped(
        Effect.gen(function* () {
          const session = yield* makeGoat2RpcSession(
            {
              environmentId: target.environmentId,
              label: target.label,
              target,
              httpBaseUrl: "http://pen.invalid",
              socketUrl: "ws://pen.invalid/ws",
              httpAuthorization: null,
            },
            host.socket,
            { recordIdentity: false, subscribeProvidersOnConnect: false },
          );
          return yield* session.client[ORCHESTRATION_V2_WS_METHODS.subscribeShell]({}).pipe(
            Stream.filter((item) => item.kind === "snapshot"),
            Stream.runHead,
            Effect.map(Option.getOrThrow),
          );
        }),
      ),
    );
    if (snapshot.kind !== "snapshot") throw new Error("expected snapshot");
    const byId = new Map(snapshot.snapshot.threads.map((t) => [String(t.id), t]));
    expect(byId.get(encodeRemoteMachineThreadId("cc-02", "thr-remote-a"))?.launchedBy).toMatchObject({
      environmentId: "machine",
      threadId: "thr-coord",
    });
    expect(byId.get(encodeRemoteMachineThreadId("cc-03", "thr-remote-b"))?.launchedBy).toMatchObject({
      environmentId: "machine",
      threadId: "thr-coord",
    });
    expect(byId.get(encodeRemoteMachineThreadId("cc-02", "thr-remote-a-sub"))?.launchedBy).toMatchObject({
      environmentId: "machine",
      threadId: encodeRemoteMachineThreadId("cc-02", "thr-remote-a"),
    });
    expect(byId.get(encodeRemoteMachineThreadId("cc-03", "thr-remote-cross"))?.launchedBy).toMatchObject({
      environmentId: "machine",
      threadId: encodeRemoteMachineThreadId("cc-02", "thr-remote-a"),
    });
    expect(byId.get(encodeRemoteMachineThreadId("cc-03", "thr-remote-collide"))?.launchedBy).toMatchObject({
      environmentId: "machine",
      threadId: encodeRemoteMachineThreadId("cc-02", "thr-coord"),
    });
  });

  it("subscribes to host_status on session connect and forwards remote thread.visit with machine name and observed appliedSeq", async () => {
    const cc02 = { nodeId: "cc-02", name: "Build VM 02" };
    const remoteCard = {
      ...card("thr-remote-unread"),
      machine: cc02,
      unread: true,
      appliedSeq: 42,
      cardSeq: 7,
    } as ThreadCard;
    let hostStatusDelivered!: () => void;
    const hostStatusReady = new Promise<void>((resolve) => {
      hostStatusDelivered = resolve;
    });
    const host = makeHostDouble({
      subscriptions: {
        subscribe_cards: [
          { type: "card_changed", card: remoteCard },
          { type: "cards_caught_up", cursor: { epoch: "e", cardSeq: 1 } },
        ],
        subscribe_projects: [{ type: "projects", projects: [] }],
        subscribe_inbox: [{ type: "inbox", items: [] }],
      },
      onSend: (frame, { push }) => {
        if (frame.type === "subscribe_host_status") {
          push({ type: "host_status", subId: frame.subId, remoteMarkRead: true });
          hostStatusDelivered();
        }
      },
    });
    const target = new Goat2PenConnectionTarget({
      environmentId: EnvironmentId.make("machine"),
      label: "Machine",
      connectionId: "pen",
      nodeId: "pen-node-mac",
      noisePub: "key",
      relays: [],
      phoneKeyRef: "ref",
    });
    await Effect.runPromise(
      Effect.scoped(
        Effect.gen(function* () {
          const session = yield* makeGoat2RpcSession(
            {
              environmentId: target.environmentId,
              label: target.label,
              target,
              httpBaseUrl: "http://pen.invalid",
              socketUrl: "ws://pen.invalid/ws",
              httpAuthorization: null,
            },
            host.socket,
            { subscribeProvidersOnConnect: false },
          );
          yield* session.ready;
          yield* Effect.promise(() => hostStatusReady);
          yield* session.client[ORCHESTRATION_V2_WS_METHODS.subscribeShell]({}).pipe(
            Stream.filter((item) => item.kind === "snapshot"),
            Stream.runHead,
            Effect.map(Option.getOrThrow),
          );
          yield* session.client[ORCHESTRATION_V2_WS_METHODS.dispatchCommand]({
            type: "thread.visit",
            commandId: "cmd-remote-read" as never,
            threadId: encodeRemoteMachineThreadId("cc-02", "thr-remote-unread") as never,
            visitedAt: "2026-12-03T12:00:00.000Z",
          });
        }),
      ),
    );
    expect(host.sent).toContainEqual(expect.objectContaining({ type: "subscribe_host_status" }));
    expect(host.sent).toContainEqual(
      expect.objectContaining({
        type: "mark_read",
        threadId: "thr-remote-unread",
        machine: cc02,
        seq: 42,
      }),
    );
  });

  it("projects remote snooze wakes, clears Woke on acknowledged thread.visit, and keeps Woke on host refusal", async () => {
    const cc02 = { nodeId: "cc-02", name: "cc-02" };
    const snoozedAt = "2026-12-03T11:30:00.000Z";
    const wokeAt = "2026-12-03T12:04:00.000Z";
    const afterWake = "2026-12-03T12:04:00.050Z";
    const laterWokeAt = "2026-12-03T12:10:00.000Z";
    const timerWokenRemote = {
      ...card("thr-remote-woke"),
      machine: cc02,
      title: "Remote timer woke",
      snoozedAt: null,
      snoozedUntil: null,
      lastSnoozeWakeAt: wokeAt,
      lastActivityAt: "2026-12-03T11:25:00.000Z",
      updatedAt: afterWake,
      unread: false,
      appliedSeq: 42,
      cardSeq: 7,
    } as ThreadCard;
    const unreadExpiredRemote = {
      ...card("thr-remote-unread-woke"),
      machine: cc02,
      title: "Remote unread expired snooze",
      snoozedAt,
      snoozedUntil: wokeAt,
      lastActivityAt: "2026-12-03T12:04:30.000Z",
      updatedAt: "2026-12-03T12:04:30.000Z",
      unread: true,
      appliedSeq: 19,
      cardSeq: 8,
    } as ThreadCard;
    let hostStatusDelivered!: () => void;
    const hostStatusReady = new Promise<void>((resolve) => {
      hostStatusDelivered = resolve;
    });
    let allowMarkRead = false;
    let cardsSubId = "";
    const host = makeHostDouble({
      subscriptions: {
        subscribe_cards: [
          { type: "card_changed", card: timerWokenRemote },
          { type: "card_changed", card: unreadExpiredRemote },
          { type: "cards_caught_up", cursor: { epoch: "e", cardSeq: 1 } },
        ],
        subscribe_projects: [{ type: "projects", projects: [] }],
        subscribe_inbox: [{ type: "inbox", items: [] }],
      },
      command: (frame) => {
        if (frame.type === "mark_read" && !allowMarkRead) {
          return {
            type: "command_result",
            ok: false,
            error: {
              code: "unavailable",
              reason: "not_allowed",
              message: "remote host offline",
              retryable: false,
            },
          };
        }
        return { type: "command_result", ok: true };
      },
      onSend: (frame, { push }) => {
        if (frame.type === "subscribe_cards") {
          cardsSubId = frame.subId;
        }
        if (frame.type === "subscribe_host_status") {
          push({ type: "host_status", subId: frame.subId, remoteMarkRead: true });
          hostStatusDelivered();
        }
      },
    });
    const target = new Goat2PenConnectionTarget({
      environmentId: EnvironmentId.make("machine"),
      label: "Machine",
      connectionId: "pen",
      nodeId: "pen-node-mac",
      noisePub: "key",
      relays: [],
      phoneKeyRef: "ref",
    });

    const remoteWokeId = encodeRemoteMachineThreadId("cc-02", "thr-remote-woke");
    const remoteUnreadWokeId = encodeRemoteMachineThreadId("cc-02", "thr-remote-unread-woke");
    const isResolvedWoke = (shell: ReturnType<typeof presentThreadShell>, now: string) => {
      const resolved = threadWokeAt(shell, { now });
      if (resolved == null || shell.lastVisitedAt == null) return resolved;
      return Date.parse(shell.lastVisitedAt) < Date.parse(resolved) ? resolved : null;
    };

    await Effect.runPromise(
      Effect.scoped(
        Effect.gen(function* () {
          const session = yield* makeGoat2RpcSession(
            {
              environmentId: target.environmentId,
              label: target.label,
              target,
              httpBaseUrl: "http://pen.invalid",
              socketUrl: "ws://pen.invalid/ws",
              httpAuthorization: null,
            },
            host.socket,
            { subscribeProvidersOnConnect: false },
          );
          yield* session.ready;
          yield* Effect.promise(() => hostStatusReady);
          const streamQueue = yield* Queue.unbounded<unknown>();
          const fiber = yield* session.client[ORCHESTRATION_V2_WS_METHODS.subscribeShell]({}).pipe(
            Stream.runForEach((item) => Queue.offer(streamQueue, item)),
            Effect.forkChild,
          );
          const nextMatching = <T,>(pred: (item: any) => item is T) =>
            Effect.gen(function* () {
              while (true) {
                const item = yield* Queue.take(streamQueue);
                if (pred(item)) return item;
              }
            });

          const snapItem = yield* nextMatching(
            (item: any): item is { kind: "snapshot"; snapshot: { threads: Array<any> } } =>
              item?.kind === "snapshot",
          );
          const remoteWokeWire = snapItem.snapshot.threads.find((t) => t.id === remoteWokeId);
          const remoteUnreadWire = snapItem.snapshot.threads.find(
            (t) => t.id === remoteUnreadWokeId,
          );
          expect(remoteWokeWire).toBeDefined();
          expect(remoteUnreadWire).toBeDefined();

          const remoteWokeShell = presentThreadShell(target.environmentId, remoteWokeWire);
          const remoteUnreadShell = presentThreadShell(target.environmentId, remoteUnreadWire);
          expect(isResolvedWoke(remoteWokeShell, "2026-12-03T12:05:00.000Z")).toBe(wokeAt);
          expect(isResolvedWoke(remoteUnreadShell, "2026-12-03T12:05:00.000Z")).toBe(wokeAt);

          // 1. Host refusal: dispatch fails and Woke stays intact on shell.
          const refusedExit = yield* Effect.exit(
            session.client[ORCHESTRATION_V2_WS_METHODS.dispatchCommand]({
              type: "thread.visit",
              commandId: "cmd-remote-woke-refused" as never,
              threadId: remoteWokeId as never,
              visitedAt: wokeAt,
            }),
          );
          expect(refusedExit._tag).toBe("Failure");
          yield* Effect.sync(() =>
            host.push({
              type: "card_changed",
              subId: cardsSubId,
              card: { ...timerWokenRemote, cardSeq: 9 },
            }),
          );
          const unchangedUpdate = yield* nextMatching(
            (item: any): item is { kind: "thread.updated"; thread: any } =>
              item?.kind === "thread.updated" && item?.thread?.id === remoteWokeId,
          );
          expect(
            isResolvedWoke(
              presentThreadShell(target.environmentId, unchangedUpdate.thread),
              "2026-12-03T12:05:00.000Z",
            ),
          ).toBe(wokeAt);

          // 2. Host acks mark_read: shell immediately emits thread.updated clearing Woke even though card.unread was false.
          allowMarkRead = true;
          yield* session.client[ORCHESTRATION_V2_WS_METHODS.dispatchCommand]({
            type: "thread.visit",
            commandId: "cmd-remote-woke-ack" as never,
            threadId: remoteWokeId as never,
            visitedAt: wokeAt,
          });
          const dismissedUpdate = yield* nextMatching(
            (item: any): item is { kind: "thread.updated"; thread: any } =>
              item?.kind === "thread.updated" && item?.thread?.id === remoteWokeId,
          );
          expect(
            isResolvedWoke(
              presentThreadShell(target.environmentId, dismissedUpdate.thread),
              "2026-12-03T12:05:00.000Z",
            ),
          ).toBeNull();

          // 3. Re-snooze and a later wake after visitedAt shows Woke again.
          host.push({
            type: "card_changed",
            subId: cardsSubId,
            card: {
              ...timerWokenRemote,
              snoozedAt: "2026-12-03T12:06:00.000Z",
              snoozedUntil: null,
              lastSnoozeWakeAt: laterWokeAt,
              updatedAt: "2026-12-03T12:10:00.050Z",
              appliedSeq: 45,
              cardSeq: 10,
            },
          });
          const laterWokeUpdate = yield* nextMatching(
            (item: any): item is { kind: "thread.updated"; thread: any } =>
              item?.kind === "thread.updated" && item?.thread?.id === remoteWokeId,
          );
          expect(
            isResolvedWoke(
              presentThreadShell(target.environmentId, laterWokeUpdate.thread),
              "2026-12-03T12:11:00.000Z",
            ),
          ).toBe(laterWokeAt);

          // 4. Swipe Read / Mark all as read clears Woke even if phone clock lags behind host lastSnoozeWakeAt.
          yield* session.client[ORCHESTRATION_V2_WS_METHODS.dispatchCommand]({
            type: "thread.visit",
            commandId: "cmd-remote-woke-skew" as never,
            threadId: remoteWokeId as never,
            visitedAt: "2026-12-03T12:09:50.000Z",
          });
          const skewDismissedUpdate = yield* nextMatching(
            (item: any): item is { kind: "thread.updated"; thread: any } =>
              item?.kind === "thread.updated" && item?.thread?.id === remoteWokeId,
          );
          expect(
            isResolvedWoke(
              presentThreadShell(target.environmentId, skewDismissedUpdate.thread),
              "2026-12-03T12:11:00.000Z",
            ),
          ).toBeNull();

          yield* Fiber.interrupt(fiber);
        }),
      ),
    );
  });

  it("keeps manual thread.unsnooze awake without showing Woke, while waking a subsequent timer snooze", async () => {
    const snoozedLocal = {
      ...card("thr-local-unsnooze"),
      snoozedAt: "2026-12-03T11:30:00.000Z",
      snoozedUntil: "2026-12-03T12:30:00.000Z",
      lastActivityAt: "2026-12-03T11:25:00.000Z",
      updatedAt: "2026-12-03T11:30:00.000Z",
      unread: false,
      appliedSeq: 10,
      cardSeq: 1,
    } as ThreadCard;
    let cardsSubId = "";
    const host = makeHostDouble({
      subscriptions: {
        subscribe_cards: [
          { type: "card_changed", card: snoozedLocal },
          { type: "cards_caught_up", cursor: { epoch: "e", cardSeq: 1 } },
        ],
        subscribe_projects: [{ type: "projects", projects: [] }],
        subscribe_inbox: [{ type: "inbox", items: [] }],
      },
      onSend: (frame, { push }) => {
        if (frame.type === "subscribe_cards") cardsSubId = frame.subId;
        if (frame.type === "subscribe_host_status") {
          push({ type: "host_status", subId: frame.subId, remoteMarkRead: true });
        }
      },
    });
    const target = new Goat2PenConnectionTarget({
      environmentId: EnvironmentId.make("machine"),
      label: "Machine",
      connectionId: "pen",
      nodeId: "pen-node-mac",
      noisePub: "key",
      relays: [],
      phoneKeyRef: "ref",
    });

    await Effect.runPromise(
      Effect.scoped(
        Effect.gen(function* () {
          const session = yield* makeGoat2RpcSession(
            {
              environmentId: target.environmentId,
              label: target.label,
              target,
              httpBaseUrl: "http://pen.invalid",
              socketUrl: "ws://pen.invalid/ws",
              httpAuthorization: null,
            },
            host.socket,
            { subscribeProvidersOnConnect: false },
          );
          yield* session.ready;
          const streamQueue = yield* Queue.unbounded<unknown>();
          const fiber = yield* session.client[ORCHESTRATION_V2_WS_METHODS.subscribeShell]({}).pipe(
            Stream.runForEach((item) => Queue.offer(streamQueue, item)),
            Effect.forkChild,
          );
          const nextMatching = <T,>(pred: (item: any) => item is T) =>
            Effect.gen(function* () {
              while (true) {
                const item = yield* Queue.take(streamQueue);
                if (pred(item)) return item;
              }
            });
          yield* nextMatching((item: any): item is { kind: "snapshot" } => item?.kind === "snapshot");

          // Host stamps lastSnoozeWakeAt when manual unsnooze commits.
          yield* session.client[ORCHESTRATION_V2_WS_METHODS.dispatchCommand]({
            type: "thread.unsnooze",
            commandId: "cmd-unsnooze" as never,
            threadId: "thr-local-unsnooze" as never,
            reason: "user",
          });
          yield* nextMatching(
            (item: any): item is { kind: "thread.updated" } =>
              item?.kind === "thread.updated" && item?.thread?.id === "thr-local-unsnooze",
          );
          host.push({
            type: "card_changed",
            subId: cardsSubId,
            card: {
              ...snoozedLocal,
              snoozedAt: null,
              snoozedUntil: null,
              lastSnoozeWakeAt: "2026-12-03T11:35:00.000Z",
              updatedAt: "2026-12-03T11:35:00.005Z",
              appliedSeq: 11,
              cardSeq: 2,
            },
          });
          const unsnoozedUpdate = yield* nextMatching(
            (item: any): item is { kind: "thread.updated"; thread: any } =>
              item?.kind === "thread.updated" &&
              item?.thread?.id === "thr-local-unsnooze" &&
              item?.thread?.snoozedUntil === null,
          );
          const unsnoozeShell = presentThreadShell(target.environmentId, unsnoozedUpdate.thread);
          expect(
            threadWokeAt(unsnoozeShell, {
              now: "2026-12-03T11:36:00.000Z",
            }),
          ).toBeNull();
          expect(Date.parse(unsnoozeShell.lastVisitedAt!)).toBeGreaterThanOrEqual(
            Date.parse("2026-12-03T11:35:00.000Z"),
          );

          // Re-snooze then wake on host timer -> Woke surfaces again.
          host.push({
            type: "card_changed",
            subId: cardsSubId,
            card: {
              ...snoozedLocal,
              snoozedAt: "2026-12-03T11:40:00.000Z",
              snoozedUntil: "2026-12-03T12:00:00.000Z",
              lastSnoozeWakeAt: "2026-12-03T11:35:00.000Z",
              updatedAt: "2026-12-03T11:40:00.000Z",
              appliedSeq: 12,
              cardSeq: 3,
            },
          });
          yield* nextMatching(
            (item: any): item is { kind: "thread.updated"; thread: any } =>
              item?.kind === "thread.updated" && item?.thread?.snoozedUntil != null,
          );
          host.push({
            type: "card_changed",
            subId: cardsSubId,
            card: {
              ...snoozedLocal,
              snoozedAt: null,
              snoozedUntil: null,
              lastSnoozeWakeAt: "2026-12-03T12:00:00.000Z",
              updatedAt: "2026-12-03T12:00:00.050Z",
              appliedSeq: 13,
              cardSeq: 4,
            },
          });
          const timerWakeUpdate = yield* nextMatching(
            (item: any): item is { kind: "thread.updated"; thread: any } =>
              item?.kind === "thread.updated" &&
              item?.thread?.snoozedUntil === null &&
              item?.thread?.itemCount === 13,
          );
          const timerShell = presentThreadShell(target.environmentId, timerWakeUpdate.thread);
          const resolvedWoke = threadWokeAt(timerShell, { now: "2026-12-03T12:01:00.000Z" });
          expect(resolvedWoke).toBe("2026-12-03T12:00:00.000Z");
          expect(Date.parse(timerShell.lastVisitedAt!)).toBeLessThan(Date.parse(resolvedWoke!));

          yield* Fiber.interrupt(fiber);
        }),
      ),
    );
  });
});

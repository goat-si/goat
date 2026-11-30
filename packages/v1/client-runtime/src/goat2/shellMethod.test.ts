import { describe, expect, it } from "@effect/vitest";
import type { ThreadCard } from "@goat2/contracts-rs";
import { projectShellSnapshot } from "./shellProjection.ts";

const card = (id: string): ThreadCard => ({ id, kind: "human", title: id, projectId: null, botId: null, parent: null, engine: { providerInstanceId: "codex", modelSelection: { instanceId: "codex", model: "model" }, runtimeMode: "full-access", cwd: "/repo" }, engineRef: null, status: "idle", needsYou: null, latestAnswerExcerpt: "", children: { total: 0, running: 0, needsYou: 0 }, followUpMode: "steer", archivedAt: null, updatedAt: "2026-11-01T00:00:00Z", epoch: "epoch", appliedSeq: 1, cardSeq: 1 } as ThreadCard);

describe("GOAT 2 shell method", () => {
  it("skips a card that v1 cannot decode", () => {
    const invalid = { ...card("invalid"), updatedAt: "not-a-date" };
    expect(projectShellSnapshot([invalid, card("valid")], [], "host").threads.map(t => t.id)).toEqual(["valid"]);
  });
});

import { Effect, Fiber, Option, Queue, Stream, SubscriptionRef } from "effect";
import { EnvironmentId, ORCHESTRATION_V2_WS_METHODS } from "@goat/contracts";
import { Goat2PenConnectionTarget, AVAILABLE_CONNECTION_STATE, type PreparedConnection } from "../connection/model.ts";
import * as Supervisor from "../connection/supervisor.ts";
import * as Persistence from "../platform/persistence.ts";
import * as Loader from "../state/shellSnapshotHttp.ts";
import { makeEnvironmentShellState } from "../state/shell.ts";
import { makeGoat2RpcSession } from "./session.ts";
import { makeGoat2Wire } from "./wire.ts";
import { subscribeGoat2Shell } from "./shellMethod.ts";
import { makeHostDouble } from "./testing/hostDouble.ts";

const at = "2026-11-01T00:00:00Z";
const hostWithSnapshot = () => makeHostDouble({ subscriptions: {
  subscribe_cards: [{ type: "card_changed", card: { ...card("one"), status: "needs_you", needsYou: { kind: "question", summary: "ask" } } }, { type: "cards_caught_up", cursor: { epoch: "epoch", cardSeq: 1 } }],
  subscribe_projects: [{ type: "projects", projects: [{ id: "real", title: "Real", workspaceRoot: "/real", defaultModelSelection: null, scripts: [], createdAt: at, updatedAt: at, deletedAt: null }] }],
  subscribe_inbox: [{ type: "inbox", items: [{ status: "open", dock: { threadId: "one", requestId: "request" }, createdAt: at } as never] }],
} });

describe("GOAT 2 shell stream", () => {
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
      return { initial, synchronized, republish, archive, removal, rebuilt, resync, sent: host.sent };
    })).pipe(Effect.timeout("10 seconds")));
    expect(result.initial).toMatchObject({ kind: "snapshot", snapshot: { projects: expect.arrayContaining([expect.objectContaining({ id: "real" })]), threads: [expect.objectContaining({ pendingRuntimeRequest: expect.objectContaining({ id: "request" }) })] } });
    expect(result.synchronized.kind).toBe("synchronized");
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
});

import { beforeEach, describe, expect, it } from "@effect/vitest";
import type { ThreadCard } from "@goat2/contracts-rs";
import { applyCardChanged, projectShellSnapshot, projectThreadShell } from "./shellProjection.ts";
import { isThreadWoke } from "../state/threadListPriority.ts";
import { threadWokeAt } from "../state/threadSettled.ts";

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
import { EnvironmentId, OrchestrationV2ThreadShellJson, ORCHESTRATION_V2_WS_METHODS } from "@goat2/contracts";
import { Goat2PenConnectionTarget, AVAILABLE_CONNECTION_STATE, type PreparedConnection } from "../connection/model.ts";
import * as Supervisor from "../connection/supervisor.ts";
import * as Persistence from "../platform/persistence.ts";
import * as Loader from "../state/shellSnapshotHttp.ts";
import { makeEnvironmentShellState } from "../state/shell.ts";
import { presentThreadShell } from "../state/models.ts";
import { applyShellStreamEvent, reuseUnchangedThreadShells } from "../state/shellReducer.ts";
import { makeShellCacheRecord, StoredOrchestrationShellSnapshot } from "../platform/orchestrationCache.ts";
import { makeStoredShellSnapshotEncoder } from "../platform/shellCacheEncoding.ts";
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
import { getGoat2ChildCards, getGoat2ThreadFollowUpMode } from "./threadRegistry.ts";
import { wireThread } from "./remoteThreadIdentity.ts";

const at = "2026-11-01T00:00:00Z";
const hostWithSnapshot = () => makeHostDouble({ subscriptions: {
  subscribe_cards: [{ type: "card_changed", card: { ...card("one"), status: "needs_you", needsYou: { kind: "question", summary: "ask" } } }, { type: "cards_caught_up", cursor: { epoch: "epoch", cardSeq: 1 } }],
  subscribe_projects: [{ type: "projects", projects: [{ id: "real", title: "Real", workspaceRoot: "/real", defaultModelSelection: null, scripts: [], createdAt: at, updatedAt: at, deletedAt: null }] }],
  subscribe_inbox: [{ type: "inbox", items: [{ status: "open", dock: { threadId: "one", requestId: "request" }, createdAt: at } as never] }],
} });

describe("GOAT 2 shell stream", () => {
  // Each test is a fresh process: a subscribe resumes from whatever the default cursor store holds for its environment.
  beforeEach(() => {
    clearDefaultGoat2ShellCursorStoreForTests();
  });
  it("keeps a confirmed persistence pause through shell equality, cache restore and a clearing card", async () => {
    const envId = EnvironmentId.make("machine");
    const original = card("thread");
    const selection = { ...original.engine.modelSelection, options: [
      { id: "reasoningEffort", value: "high" }, { id: "persistenceMode", value: true },
    ] };
    const idle = { ...original, engine: { ...original.engine, modelSelection: selection } };
    const paused = { ...idle, persistencePausedRunId: "observed-run" };
    const before = projectShellSnapshot([idle], [], envId);
    const next = reuseUnchangedThreadShells(before, projectShellSnapshot([paused], [], envId));
    expect(next.threads[0]).not.toBe(before.threads[0]);
    const encode = makeStoredShellSnapshotEncoder();
    const decode = Schema.decodeUnknownSync(Schema.fromJsonString(StoredOrchestrationShellSnapshot));
    const cached = decode(await Effect.runPromise(encode(makeShellCacheRecord(envId, next)))).snapshot;
    const restored = presentThreadShell(envId, cached.threads[0]!);
    expect(restored.persistencePausedRunId).toBe("observed-run");
    expect(restored.modelSelection.options).toEqual(selection.options);
    const cleared = applyCardChanged({ ...idle, cardSeq: 2 });
    if (cleared?.kind !== "thread.updated") throw new Error("expected updated shell");
    const after = applyShellStreamEvent(cached, cleared);
    const reread = decode(await Effect.runPromise(encode(makeShellCacheRecord(envId, after)))).snapshot;
    expect(presentThreadShell(envId, reread.threads[0]!).persistencePausedRunId).toBeNull();
    const { persistencePausedRunId: _old, ...legacy } = cached.threads[0]!;
    expect(presentThreadShell(envId, legacy).persistencePausedRunId).toBeNull();
    const fenced = { ...paused, fenced: { at, reason: "log_write_failed" } };
    const invalid = { ...paused, persistencePausedRunId: " " };
    for (const unusable of [fenced, invalid]) {
      const snapshot = projectShellSnapshot([unusable], [], envId);
      expect(snapshot.threads[0]).toMatchObject({ id: "thread", persistencePausedRunId: null });
    }
  });

  it("routes persistence control from the phone session only to the observed run and machine", async () => {
    const target = new Goat2PenConnectionTarget({ environmentId: EnvironmentId.make("machine"), label: "Machine", connectionId: "pen", nodeId: "node", noisePub: "key", relays: [], phoneKeyRef: "ref" });
    const prepared = { environmentId: target.environmentId, label: target.label, target, httpBaseUrl: "http://pen.invalid", socketUrl: "ws://pen.invalid/ws", httpAuthorization: null };
    const machine = { nodeId: "peer", name: "Desk" };
    const host = makeHostDouble({
      subscriptions: {
        subscribe_cards: [
          { type: "card_changed", card: { ...card("same"), activeRunId: "local-run", status: "running" } },
          { type: "card_changed", card: { ...card("same"), machine, persistencePausedRunId: "peer-run" } },
          { type: "cards_caught_up", cursor: { epoch: "epoch", cardSeq: 1 } },
        ],
        subscribe_projects: [{ type: "projects", projects: [] }],
        subscribe_inbox: [{ type: "inbox", items: [] }],
      },
      command: (frame) => frame.type === "persistence_control" && frame.expectedRunId === "stale"
        ? { type: "command_result", ok: false, error: { code: "conflict", reason: "stale_run", message: "Run changed", retryable: false } }
        : { type: "command_result", ok: true },
    });
    await Effect.runPromise(Effect.scoped(Effect.gen(function* () {
      const session = yield* makeGoat2RpcSession(prepared, host.socket, { recordIdentity: false });
      const client = session.client as unknown as Record<string, (input: unknown) => Effect.Effect<void, Error>>;
      const control = client["goat2.persistenceControl"]!;
      const snapshot = yield* session.client[ORCHESTRATION_V2_WS_METHODS.subscribeShell]({}).pipe(
        Stream.filter((item) => item.kind === "snapshot"), Stream.runHead, Effect.map(Option.getOrThrow),
      );
      if (snapshot.kind !== "snapshot") throw new Error("expected snapshot");
      const rows = snapshot.snapshot.threads.map((row) => presentThreadShell(target.environmentId, row));
      const local = rows.find((row) => row.id === "same")!;
      const remote = rows.find((row) => row.id === "goat2-remote:peer:same")!;
      yield* control({ threadId: local.id, action: "pause", expectedRunId: local.runtime?.activeRunId });
      const resume = { threadId: remote.id, action: "resume", expectedRunId: remote.persistencePausedRunId };
      host.push({ type: "host_status", remoteThreadCommands: true });
      expect((yield* Effect.flip(control(resume))).message).toContain("Desk");
      host.push({ type: "host_status", remoteMoreThreadCommands: true });
      yield* control(resume);
      const stale = yield* Effect.flip(control({ ...resume, expectedRunId: "stale" }));
      expect(stale.message).toBe("Run changed");
      yield* Effect.flip(control({ ...resume, expectedRunId: "" }));
      yield* Effect.flip(control({ ...resume, action: "clear" }));
      yield* Effect.flip(control({ ...resume, threadId: "goat2-remote:broken" }));
      yield* Effect.flip(control({ ...resume, machine: { nodeId: "other", name: "Other" } }));
    })).pipe(Effect.timeout("10 seconds")));
    const sent = host.sent.filter((frame) => "clientRequestId" in frame);
    const ids = { reqId: expect.any(String), clientRequestId: expect.any(String) };
    expect(sent).toEqual([
      { ...ids, type: "persistence_control", threadId: "same", action: "pause", expectedRunId: "local-run" },
      { ...ids, type: "persistence_control", threadId: "same", machine, action: "resume", expectedRunId: "peer-run" },
      { ...ids, type: "persistence_control", threadId: "same", machine, action: "resume", expectedRunId: "stale" },
    ]);
  });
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
  it("keeps a bot's work kind on a card from another machine", async () => {
    const machine = { nodeId: "peer-1", name: "Mac Studio" };
    const host = makeHostDouble({ subscriptions: {
      subscribe_cards: [
        { type: "card_changed", card: { ...card("coding"), machine, status: "running", activeRunId: "run", botWorkKind: "coding" } },
        { type: "card_changed", card: { ...card("plain"), machine } },
        { type: "cards_caught_up", cursor: { epoch: "e", cardSeq: 1 } },
      ],
      subscribe_projects: [{ type: "projects", projects: [] }],
      subscribe_inbox: [{ type: "inbox", items: [] }],
    } });
    const snapshot = await Effect.runPromise(Effect.scoped(Effect.gen(function* () {
      const wire = yield* makeGoat2Wire(host.socket);
      return yield* subscribeGoat2Shell(wire, {}, { includeRemote: true }).pipe(
        Stream.filter((entry) => entry.kind === "snapshot"), Stream.runHead, Effect.map(Option.getOrThrow),
      );
    })));
    if (snapshot.kind !== "snapshot") throw new Error("expected snapshot");
    const byId = new Map(snapshot.snapshot.threads.map((thread) => [String(thread.id), thread]));
    expect(byId.get("goat2-remote:peer-1:coding")).toMatchObject({ botWorkKind: "coding", activeRunId: "run", remoteMachine: machine });
    expect(byId.get("goat2-remote:peer-1:plain")).toBeDefined();
    expect(byId.get("goat2-remote:peer-1:plain")).not.toHaveProperty("botWorkKind");
  });
  it("includes remote held messages in the inbox hint", async () => {
    const machine = { nodeId: "peer-1", name: "Mac Studio" };
    const host = makeHostDouble({ subscriptions: {
      subscribe_cards: [
        { type: "card_changed", card: { ...card("held"), machine, status: "needs_you", openAsks: 0, openResends: 2, needsYou: { kind: "resend", summary: "Held" } } },
        { type: "card_changed", card: { ...card("failed"), machine, status: "needs_you", openResends: 1, latestRunOutcome: "failed", needsYou: { kind: "resend", summary: "The engine could not start. Retry or drop?" } } },
        { type: "cards_caught_up", cursor: { epoch: "e", cardSeq: 2 } },
      ],
      subscribe_projects: [{ type: "projects", projects: [] }], subscribe_inbox: [{ type: "inbox", items: [] }],
    } });
    const snapshot = await Effect.runPromise(Effect.scoped(Effect.gen(function* () {
      const wire = yield* makeGoat2Wire(host.socket);
      return yield* subscribeGoat2Shell(wire, {}, { includeRemote: true }).pipe(Stream.filter((entry) => entry.kind === "snapshot"), Stream.runHead, Effect.map(Option.getOrThrow));
    })));
    if (snapshot.kind !== "snapshot") throw new Error("expected snapshot");
    const [held] = snapshot.snapshot.threads.filter((t) => t.id.endsWith(":held"));
    const [failed] = snapshot.snapshot.threads.filter((t) => t.id.endsWith(":failed"));
    expect(held).toMatchObject({ remoteNeedsYou: true, remoteOpenAsks: 2 });
    expect(failed).toBeDefined();
    expect(failed?.remoteNeedsYou).toBeFalsy();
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
    expect(snap.projects[0]).toMatchObject({ title: "No project", workspaceRoot: "~" });
  });
  it("waits for all initial data and delivers live changes, folders and resets", async () => {
    const host = hostWithSnapshot();
    const result = await Effect.runPromise(Effect.scoped(Effect.gen(function* () {
      const wire = yield* makeGoat2Wire(host.socket);
      const items = yield* Queue.unbounded<import("@goat2/contracts").OrchestrationV2ShellStreamItem>();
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
      const items = yield* Queue.unbounded<import("@goat2/contracts").OrchestrationV2ShellStreamItem>();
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
  it("re-files a worktree thread under a host project registered at its main checkout", async () => {
    const worktree = { ...card("wt"), engine: { ...card("wt").engine, cwd: "/data/worktrees/repo/lane-1" }, checkout: { mainRoot: "/repo" } } as ThreadCard;
    const host = makeHostDouble({ subscriptions: {
      subscribe_cards: [{ type: "card_changed", card: worktree }, { type: "cards_caught_up", cursor: { epoch: "e", cardSeq: 1 } }],
      subscribe_projects: [{ type: "projects", projects: [] }], subscribe_inbox: [{ type: "inbox", items: [] }],
    } });
    const live = await Effect.runPromise(Effect.scoped(Effect.gen(function* () {
      const wire = yield* makeGoat2Wire(host.socket);
      const items = yield* Queue.unbounded<import("@goat2/contracts").OrchestrationV2ShellStreamItem>();
      const fiber = yield* Effect.forkChild(Stream.runForEach(subscribeGoat2Shell(wire, {}), item => Queue.offer(items, item)));
      const first = yield* Queue.take(items); yield* Queue.take(items);
      const projects = host.sent.find(f => f.type === "subscribe_projects");
      if (!projects || projects.type !== "subscribe_projects") throw new Error("missing projects subscription");
      host.push({ type: "projects", subId: projects.subId, projects: [{ id: "real", title: "Repo", workspaceRoot: "/repo", defaultModelSelection: null, scripts: [], createdAt: at, updatedAt: at, deletedAt: null }] } as never);
      const after = [yield* Queue.take(items), yield* Queue.take(items), yield* Queue.take(items)];
      yield* Fiber.interrupt(fiber);
      return { first, after };
    })).pipe(Effect.timeout("10 seconds")));
    expect(live.first).toMatchObject({ kind: "snapshot", snapshot: { projects: [expect.objectContaining({ id: "goat2-folder:/repo", title: "repo" })], threads: [expect.objectContaining({ id: "wt", projectId: "goat2-folder:/repo" })] } });
    expect(live.after).toMatchObject([
      { kind: "project.updated", project: { id: "real" } },
      { kind: "thread.updated", thread: { id: "wt", projectId: "real" } },
      { kind: "project.removed", projectId: "goat2-folder:/repo" },
    ]);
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
      const items = yield* Queue.unbounded<import("@goat2/contracts").OrchestrationV2ShellStreamItem>();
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
  it("survives a malformed inbox frame and shows a split inbox only once its last part arrives", async () => {
    const host = hostWithSnapshot();
    const result = await Effect.runPromise(Effect.scoped(Effect.gen(function* () {
      const wire = yield* makeGoat2Wire(host.socket);
      const items = yield* Queue.unbounded<import("@goat2/contracts").OrchestrationV2ShellStreamItem>();
      yield* Effect.forkChild(Stream.runForEach(subscribeGoat2Shell(wire, {}), item => Queue.offer(items, item)));
      yield* Queue.take(items); yield* Queue.take(items);
      const inbox = host.sent.find(f => f.type === "subscribe_inbox");
      if (!inbox || inbox.type !== "subscribe_inbox") throw new Error("inbox subscription missing");
      host.push({ type: "inbox", subId: inbox.subId, items: null as never });
      host.push({ type: "inbox", subId: inbox.subId, items: [], part: { snapshotId: "s", index: 0, last: false } });
      host.push({ type: "inbox", subId: inbox.subId, items: [{ status: "open", dock: { threadId: "one", requestId: "request-2" }, createdAt: at } as never], part: { snapshotId: "s", index: 1, last: true } });
      const first = yield* Queue.take(items);
      host.push({ type: "inbox", subId: inbox.subId, items: [] });
      const cleared = yield* Queue.take(items);
      return { first, cleared };
    })).pipe(Effect.timeout("10 seconds")));
    // Before the last part nothing changes; a part shown as a whole list would have cleared the request first.
    expect(result.first).toMatchObject({ kind: "thread.updated", thread: { id: "one" } });
    expect(result.first.kind === "thread.updated" && result.first.thread.pendingRuntimeRequest).not.toBeNull();
    expect(result.cleared).toMatchObject({ kind: "thread.updated", thread: { id: "one", pendingRuntimeRequest: null } });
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
      const pausedCard = { ...card("one"), persistencePausedRunId: "confirmed" };
      host.push({ type: "card_changed", subId: sub.subId, card: pausedCard });
      const paused = yield* SubscriptionRef.changes(state).pipe(
        Stream.filter(s => Option.isSome(s.snapshot) && s.snapshot.value.threads[0]?.persistencePausedRunId === "confirmed"),
        Stream.runHead, Effect.map(Option.getOrThrow),
      );
      host.push({ type: "card_changed", subId: sub.subId, card: { ...pausedCard, fenced: { at, reason: "write_failed" } } });
      return { first, paused, updated: yield* Fiber.join(changed) };
    })).pipe(Effect.timeout("10 seconds")));
    expect(Option.getOrThrow(result.first.snapshot).threads).toEqual([expect.objectContaining({ id: "one" })]);
    expect(Option.getOrThrow(result.paused.snapshot).threads[0]).toMatchObject({ persistencePausedRunId: "confirmed" });
    expect(Option.getOrThrow(result.updated.snapshot).threads[0]).toMatchObject({ status: "interrupted", persistencePausedRunId: null });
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
          const q = yield* Queue.unbounded<import("@goat2/contracts").OrchestrationV2ShellStreamItem>();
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
          const q = yield* Queue.unbounded<import("@goat2/contracts").OrchestrationV2ShellStreamItem>();
          const fiber = yield* Effect.forkChild(
            Effect.flip(
              Stream.runForEach(subscribeGoat2Shell(wire, { afterSequence: afterLiveSeq }, { cursorStore }), (item) => Queue.offer(q, item)),
            ),
          );
          const p = yield* Queue.take(q);
          const t = yield* Queue.take(q);
          const s = yield* Queue.take(q);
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

    // 4. Reconnect with afterSequence: undefined after the drop -> STILL sends after: { epoch: "ep-1", cardSeq: 6 } over wire
    //    and emits local snapshot (combining retained cards + wire delta) + synchronized! (A clean close resumes
    //    the same way: apps/mobile/src/connection/shell-reconnect.test.ts, PERF-P0-08.)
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
          const emitted: Array<import("@goat2/contracts").OrchestrationV2ShellStreamItem> = [];
          const q = yield* Queue.unbounded<import("@goat2/contracts").OrchestrationV2ShellStreamItem>();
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
            // discipline-allow: test-fixed-sleep lifted GOAT 1 test moved unchanged from packages/v1 (Stage 3 PR-4)
            yield* Effect.sleep("30 millis");
          }
          // Wait one final batch window for the trailing update
          // discipline-allow: test-fixed-sleep lifted GOAT 1 test moved unchanged from packages/v1 (Stage 3 PR-4)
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
          const q = yield* Queue.unbounded<import("@goat2/contracts").OrchestrationV2ShellStreamItem>();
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
          const q = yield* Queue.unbounded<import("@goat2/contracts").OrchestrationV2ShellStreamItem>();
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
      { ...card("cold-1"), title: "Cold One", cardSeq: 1, persistencePausedRunId: "paused-run" },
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
        const cold = session2.items[0].snapshot.threads.find((t) => t.id === "cold-1")!;
        expect(presentThreadShell(EnvironmentId.make("env-cold-shell"), cold).persistencePausedRunId).toBe("paused-run");
        expect(session2.items[0].snapshot.threads.map((t) => t.id).sort()).toEqual([
          "cold-1",
          "cold-2",
          "cold-3",
        ]);
      }
      expect(savedCursors.get("env-cold-shell")).toEqual({ epoch: "ep-cold", cardSeq: 3 });

      // Mismatched cursor vs baseline on a cold start safely falls back to after: null (full snapshot, never drops
      // prior cards). A process that still holds its cards resumes from them instead (PERF-P0-08).
      clearDefaultGoat2ShellCursorStoreForTests();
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

      // Missing baseline on a cold start safely falls back to after: null.
      clearDefaultGoat2ShellCursorStoreForTests();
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

  it("folds remote threads under the phone's host when their launcher names the host by another node id", async () => {
    // Field P0 (IMG_3257): the phone holds the host by one node id, remote cards name it by its Pen 2 id.
    const cc05 = { nodeId: "uuid-cc05", name: "cc-05" };
    const lidge = { nodeId: "uuid-lidge", name: "lidge" };
    const parent = { ...card("thr_parent"), title: "Parent", status: "idle" };
    const launched = {
      ...card("thr_launched"),
      machine: cc05,
      status: "running",
      launchedBy: { kind: "launch", threadId: "thr_parent", environmentId: "mbp-pen-base32-id", environmentLabel: "MBP", threadTitle: "Parent", via: "thread_launch" },
    } as ThreadCard;
    const delegated = {
      ...card("thr_delegated"),
      machine: cc05,
      status: "running",
      launchedBy: { kind: "launch", threadId: "thr_parent", environmentId: "mbp-pen-base32-id", environmentLabel: "MBP", threadTitle: "Parent", via: "delegate_task" },
    } as ThreadCard;
    const lidgeLauncher = { ...card("thr_lidge_lane"), machine: lidge, title: "Lane on lidge" } as ThreadCard;
    // lidge launched this one, naming itself by its Pen 2 id (the phone knows lidge by uuid-lidge).
    const lidgeChild = {
      ...card("thr_from_lidge"),
      machine: cc05,
      status: "running",
      launchedBy: { kind: "launch", threadId: "thr_lidge_lane", environmentId: "lidge-pen-base32-id", environmentLabel: "lidge", threadTitle: "Lane on lidge", via: "delegate_task" },
    } as ThreadCard;
    const host = makeHostDouble({
      subscriptions: {
        subscribe_cards: [
          { type: "card_changed", card: parent },
          { type: "card_changed", card: launched },
          { type: "card_changed", card: delegated },
          { type: "card_changed", card: lidgeLauncher },
          { type: "card_changed", card: lidgeChild },
          { type: "cards_caught_up", cursor: { epoch: "e", cardSeq: 1 } },
        ],
        subscribe_projects: [{ type: "projects", projects: [] }],
        subscribe_inbox: [{ type: "inbox", items: [] }],
      },
    });
    const target = new Goat2PenConnectionTarget({
      environmentId: EnvironmentId.make("env-uuid-mbp"),
      label: "jun's MacBook Pro",
      connectionId: "pen",
      nodeId: "uuid-mbp",
      noisePub: "key",
      relays: [],
      phoneKeyRef: "ref",
    });
    const snapshot = await Effect.runPromise(
      Effect.scoped(
        Effect.gen(function* () {
          const session = yield* makeGoat2RpcSession(
            { environmentId: target.environmentId, label: target.label, target, httpBaseUrl: "http://pen.invalid", socketUrl: "ws://pen.invalid/ws", httpAuthorization: null },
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
    expect(byId.get(encodeRemoteMachineThreadId("uuid-cc05", "thr_launched"))?.launchedBy).toMatchObject({
      threadId: "thr_parent",
    });
    expect(byId.get(encodeRemoteMachineThreadId("uuid-cc05", "thr_delegated"))?.launchedBy).toMatchObject({
      threadId: "thr_parent",
    });
    expect(byId.get(encodeRemoteMachineThreadId("uuid-cc05", "thr_from_lidge"))?.launchedBy).toMatchObject({
      threadId: encodeRemoteMachineThreadId("uuid-lidge", "thr_lidge_lane"),
    });
    expect(byId.get("thr_parent")?.pendingBackgroundTasks?.map((task) => task.taskId)).toEqual([
      encodeRemoteMachineThreadId("uuid-cc05", "thr_delegated"),
    ]);
    expect(
      byId.get(encodeRemoteMachineThreadId("uuid-lidge", "thr_lidge_lane"))?.pendingBackgroundTasks?.map((task) => task.taskId),
    ).toEqual([encodeRemoteMachineThreadId("uuid-cc05", "thr_from_lidge")]);
  });

  it("re-maps a remote card's launcher when the launcher's card arrives after it", async () => {
    // After a per-machine reset the launcher's machine can come back after a child it launched on another machine.
    const cc05 = { nodeId: "uuid-cc05", name: "cc-05" };
    const lidge = { nodeId: "uuid-lidge", name: "lidge" };
    const host = makeHostDouble({
      subscriptions: {
        subscribe_cards: [{ type: "cards_caught_up", cursor: { epoch: "e", cardSeq: 0 } }],
        subscribe_projects: [{ type: "projects", projects: [] }],
        subscribe_inbox: [{ type: "inbox", items: [] }],
      },
    });
    const child = {
      ...card("thr_from_lidge"),
      machine: cc05,
      status: "running",
      launchedBy: { kind: "launch", threadId: "thr_lidge_lane", environmentId: "lidge-pen-base32-id", environmentLabel: "lidge", threadTitle: "Lane", via: "thread_launch" },
    } as ThreadCard;
    const childKey = encodeRemoteMachineThreadId("uuid-cc05", "thr_from_lidge");
    const launchedByOf = (item: import("@goat2/contracts").OrchestrationV2ShellStreamItem) =>
      item.kind === "thread.updated" && item.thread.id === childKey ? item.thread.launchedBy : undefined;
    const result = await Effect.runPromise(Effect.scoped(Effect.gen(function* () {
      const wire = yield* makeGoat2Wire(host.socket, { hostNodeId: "uuid-mbp" });
      const items = yield* Queue.unbounded<import("@goat2/contracts").OrchestrationV2ShellStreamItem>();
      const fiber = yield* Effect.forkChild(Stream.runForEach(subscribeGoat2Shell(wire, {}, { includeRemote: true }), (item) => Queue.offer(items, item)));
      yield* Queue.take(items);
      yield* Queue.take(items);
      const sub = host.sent.find((f) => f.type === "subscribe_cards");
      if (!sub || sub.type !== "subscribe_cards") throw new Error("missing cards subscription");
      host.push({ type: "card_changed", subId: sub.subId, card: { ...child, cardSeq: 1 } });
      let before: unknown;
      while (before === undefined) before = launchedByOf(yield* Queue.take(items));
      host.push({ type: "card_changed", subId: sub.subId, card: { ...card("thr_lidge_lane"), machine: lidge, cardSeq: 2 } });
      let after: unknown;
      while (after === undefined) after = launchedByOf(yield* Queue.take(items));
      yield* Fiber.interrupt(fiber);
      return { before, after };
    })).pipe(Effect.timeout("3 seconds")));
    // Before the launcher's card arrives its unknown id is unplaced: it keeps the id the host sent, naming no row here
    // (never this host's thread).
    expect(result.before).toMatchObject({ threadId: encodeRemoteMachineThreadId("lidge-pen-base32-id", "thr_lidge_lane") });
    expect(result.after).toMatchObject({ threadId: encodeRemoteMachineThreadId("uuid-lidge", "thr_lidge_lane") });
  });

  it("re-keys a held child when its launcher's machine arrives inside one cards_changed batch, a card sent twice included", async () => {
    // The batch is checked for moved launchers once, after all its cards are held (not once per added card).
    const worker05 = { nodeId: "uuid-worker-05", name: "worker-05" };
    const launcherHost = { nodeId: "uuid-launcher-host", name: "launcher-host" };
    const host = makeHostDouble({
      subscriptions: {
        subscribe_cards: [{ type: "cards_caught_up", cursor: { epoch: "e", cardSeq: 0 } }],
        subscribe_projects: [{ type: "projects", projects: [] }],
        subscribe_inbox: [{ type: "inbox", items: [] }],
      },
    });
    const child = {
      ...card("thr_from_launcher"),
      machine: worker05,
      status: "running",
      launchedBy: { kind: "launch", threadId: "thr_launcher_parent", environmentId: "launcher-pen-base32-id", environmentLabel: "launcher-host", threadTitle: "Parent", via: "thread_launch" },
    } as ThreadCard;
    const childKey = encodeRemoteMachineThreadId("uuid-worker-05", "thr_from_launcher");
    const result = await Effect.runPromise(Effect.scoped(Effect.gen(function* () {
      const wire = yield* makeGoat2Wire(host.socket, { hostNodeId: "uuid-hub" });
      const items = yield* Queue.unbounded<import("@goat2/contracts").OrchestrationV2ShellStreamItem>();
      const fiber = yield* Effect.forkChild(Stream.runForEach(subscribeGoat2Shell(wire, {}, { includeRemote: true }), (item) => Queue.offer(items, item)));
      yield* Queue.take(items);
      yield* Queue.take(items);
      const sub = host.sent.find((f) => f.type === "subscribe_cards");
      if (!sub || sub.type !== "subscribe_cards") throw new Error("missing cards subscription");
      const updates = Effect.gen(function* () {
        const seen = new Map<string, import("@goat2/contracts").OrchestrationV2ThreadShell>();
        // The moved child is the last card of its flush: it joins the batch after the cards that arrived.
        while (!seen.has(childKey)) {
          const item = yield* Queue.take(items);
          if (item.kind === "thread.updated") seen.set(item.thread.id, item.thread);
        }
        return seen;
      });
      host.push({ type: "card_changed", subId: sub.subId, card: { ...child, cardSeq: 1 } });
      const before = yield* updates;
      host.push({
        type: "cards_changed",
        subId: sub.subId,
        cards: [
          { ...card("thr_other"), machine: launcherHost, title: "first", cardSeq: 2 },
          { ...card("thr_launcher_parent"), machine: launcherHost, cardSeq: 3 },
          { ...card("thr_other"), machine: launcherHost, title: "second", cardSeq: 4 },
        ] as Array<ThreadCard>,
      });
      const after = yield* updates;
      yield* Fiber.interrupt(fiber);
      return { before, after };
    })).pipe(Effect.timeout("3 seconds")));
    expect(result.before.get(childKey)?.launchedBy).toMatchObject({ threadId: encodeRemoteMachineThreadId("launcher-pen-base32-id", "thr_launcher_parent") });
    expect(result.after.get(childKey)?.launchedBy).toMatchObject({ threadId: encodeRemoteMachineThreadId("uuid-launcher-host", "thr_launcher_parent") });
    expect(result.after.get(encodeRemoteMachineThreadId("uuid-launcher-host", "thr_other"))?.title).toBe("second");
    expect([...result.after.keys()].sort()).toEqual([
      childKey,
      encodeRemoteMachineThreadId("uuid-launcher-host", "thr_launcher_parent"),
      encodeRemoteMachineThreadId("uuid-launcher-host", "thr_other"),
    ].sort());
  });

  it("refreshes a remote launcher's running work when a child names its machine by another node id", async () => {
    const cc05 = { nodeId: "uuid-cc05", name: "cc-05" };
    const lidge = { nodeId: "uuid-lidge", name: "lidge" };
    const host = makeHostDouble({
      subscriptions: {
        subscribe_cards: [
          { type: "card_changed", card: { ...card("thr_lidge_lane"), machine: lidge } },
          { type: "cards_caught_up", cursor: { epoch: "e", cardSeq: 1 } },
        ],
        subscribe_projects: [{ type: "projects", projects: [] }],
        subscribe_inbox: [{ type: "inbox", items: [] }],
      },
    });
    const laneKey = encodeRemoteMachineThreadId("uuid-lidge", "thr_lidge_lane");
    const childKey = encodeRemoteMachineThreadId("uuid-cc05", "thr_task");
    const tasks = await Effect.runPromise(Effect.scoped(Effect.gen(function* () {
      const wire = yield* makeGoat2Wire(host.socket, { hostNodeId: "uuid-mbp" });
      const items = yield* Queue.unbounded<import("@goat2/contracts").OrchestrationV2ShellStreamItem>();
      const fiber = yield* Effect.forkChild(Stream.runForEach(subscribeGoat2Shell(wire, {}, { includeRemote: true }), (item) => Queue.offer(items, item)));
      yield* Queue.take(items);
      yield* Queue.take(items);
      const sub = host.sent.find((f) => f.type === "subscribe_cards");
      if (!sub || sub.type !== "subscribe_cards") throw new Error("missing cards subscription");
      host.push({
        type: "card_changed",
        subId: sub.subId,
        card: {
          ...card("thr_task"),
          machine: cc05,
          status: "running",
          cardSeq: 2,
          launchedBy: { kind: "launch", threadId: "thr_lidge_lane", environmentId: "lidge-pen-base32-id", environmentLabel: "lidge", threadTitle: "Lane", via: "delegate_task" },
        },
      });
      for (;;) {
        const item = yield* Queue.take(items);
        if (item.kind === "thread.updated" && item.thread.id === laneKey) {
          yield* Fiber.interrupt(fiber);
          return (item.thread.pendingBackgroundTasks ?? []).map((task) => task.taskId);
        }
      }
    })).pipe(Effect.timeout("3 seconds")));
    expect(tasks).toEqual([childKey]);
  });

  it("places a remote card again when the launcher card its machine came from leaves", async () => {
    const cc05 = { nodeId: "uuid-cc05", name: "cc-05" };
    const lidge = { nodeId: "uuid-lidge", name: "lidge" };
    const child = {
      ...card("thr_from_lidge"),
      machine: cc05,
      status: "running",
      launchedBy: { kind: "launch", threadId: "thr_lidge_lane", environmentId: "lidge-pen-base32-id", environmentLabel: "lidge", threadTitle: "Lane", via: "thread_launch" },
    } as ThreadCard;
    const host = makeHostDouble({
      subscriptions: {
        subscribe_cards: [
          { type: "card_changed", card: { ...card("thr_lidge_lane"), machine: lidge } },
          { type: "card_changed", card: child },
          { type: "cards_caught_up", cursor: { epoch: "e", cardSeq: 1 } },
        ],
        subscribe_projects: [{ type: "projects", projects: [] }],
        subscribe_inbox: [{ type: "inbox", items: [] }],
      },
    });
    const childKey = encodeRemoteMachineThreadId("uuid-cc05", "thr_from_lidge");
    const result = await Effect.runPromise(Effect.scoped(Effect.gen(function* () {
      const wire = yield* makeGoat2Wire(host.socket, { hostNodeId: "uuid-mbp" });
      const items = yield* Queue.unbounded<import("@goat2/contracts").OrchestrationV2ShellStreamItem>();
      const fiber = yield* Effect.forkChild(Stream.runForEach(subscribeGoat2Shell(wire, {}, { includeRemote: true }), (item) => Queue.offer(items, item)));
      const initial = yield* Queue.take(items);
      yield* Queue.take(items);
      const sub = host.sent.find((f) => f.type === "subscribe_cards");
      if (!sub || sub.type !== "subscribe_cards") throw new Error("missing cards subscription");
      host.push({ type: "card_removed", subId: sub.subId, threadId: "thr_lidge_lane", machine: lidge, cardSeq: 2 });
      for (;;) {
        const item = yield* Queue.take(items);
        if (item.kind === "thread.updated" && item.thread.id === childKey) {
          yield* Fiber.interrupt(fiber);
          const before = initial.kind === "snapshot" ? initial.snapshot.threads.find((t) => t.id === childKey)?.launchedBy : undefined;
          return { before, after: item.thread.launchedBy };
        }
      }
    })).pipe(Effect.timeout("3 seconds")));
    expect(result.before).toMatchObject({ threadId: encodeRemoteMachineThreadId("uuid-lidge", "thr_lidge_lane") });
    // Once the launcher's card leaves, its unknown id is unplaced again: the id the host sent, never this host's thread.
    expect(result.after).toMatchObject({ threadId: encodeRemoteMachineThreadId("lidge-pen-base32-id", "thr_lidge_lane") });
  });

  it("folds a remote card nowhere when its unknown launcher id is held here and on another machine", () => {
    const lidge = { nodeId: "uuid-lidge", name: "lidge" };
    const cc05 = { nodeId: "uuid-cc05", name: "cc-05" };
    const snapshot = projectShellSnapshot(
      [
        card("thr_same"),
        { ...card("thr_same"), machine: lidge } as ThreadCard,
        {
          ...card("thr_task"),
          machine: cc05,
          status: "running",
          launchedBy: { kind: "launch", threadId: "thr_same", environmentId: "some-pen-id", environmentLabel: null, threadTitle: null, via: "delegate_task" },
        } as ThreadCard,
      ],
      [],
      "host",
      [],
      "uuid-mbp",
    );
    expect(snapshot.threads.find((t) => t.id === "thr_same")?.pendingBackgroundTasks).toEqual([]);
  });

  it("refreshes the launcher row a remote task leaves when its launcher id becomes ambiguous or its machine unknown", async () => {
    const cc05 = { nodeId: "uuid-cc05", name: "cc-05" };
    const lidge = { nodeId: "uuid-lidge", name: "lidge" };
    const task = (id: string, threadId: string, environmentId: string) =>
      ({
        ...card(id),
        machine: cc05,
        status: "running",
        launchedBy: { kind: "launch", threadId, environmentId, environmentLabel: null, threadTitle: null, via: "delegate_task" },
      }) as ThreadCard;
    const host = makeHostDouble({
      subscriptions: {
        subscribe_cards: [
          { type: "card_changed", card: { ...card("thr_t"), machine: lidge } },
          { type: "card_changed", card: { ...card("thr_other"), machine: lidge } },
          { type: "card_changed", card: card("thr_x") },
          // Unknown launcher machine: placed by where thr_t is held (lidge only, for now).
          { type: "card_changed", card: task("thr_c", "thr_t", "lidge-pen-base32-id") },
          // Names lidge by the id the phone holds it under, with a launcher id lidge does not hold.
          { type: "card_changed", card: task("thr_d", "thr_x", "uuid-lidge") },
          { type: "cards_caught_up", cursor: { epoch: "e", cardSeq: 1 } },
        ],
        subscribe_projects: [{ type: "projects", projects: [] }],
        subscribe_inbox: [{ type: "inbox", items: [] }],
      },
    });
    const laneKey = encodeRemoteMachineThreadId("uuid-lidge", "thr_t");
    const tasksOf = (thread: { readonly pendingBackgroundTasks?: ReadonlyArray<{ readonly taskId: string }> | undefined } | undefined) =>
      (thread?.pendingBackgroundTasks ?? []).map((t) => t.taskId);
    const result = await Effect.runPromise(Effect.scoped(Effect.gen(function* () {
      const wire = yield* makeGoat2Wire(host.socket, { hostNodeId: "uuid-mbp" });
      const items = yield* Queue.unbounded<import("@goat2/contracts").OrchestrationV2ShellStreamItem>();
      const fiber = yield* Effect.forkChild(Stream.runForEach(subscribeGoat2Shell(wire, {}, { includeRemote: true }), (item) => Queue.offer(items, item)));
      const initial = yield* Queue.take(items);
      yield* Queue.take(items);
      const sub = host.sent.find((f) => f.type === "subscribe_cards");
      if (!sub || sub.type !== "subscribe_cards") throw new Error("missing cards subscription");
      const updated = (id: string) =>
        Effect.gen(function* () {
          for (;;) {
            const item = yield* Queue.take(items);
            if (item.kind === "thread.updated" && item.thread.id === id) return item.thread;
          }
        });
      // A thread with the same id arrives here: thr_c's launcher is now ambiguous, and lidge's row lets it go.
      host.push({ type: "card_changed", subId: sub.subId, card: { ...card("thr_t"), cardSeq: 2 } });
      const lane = yield* updated(laneKey);
      // lidge's cards leave: thr_d's launcher machine is unknown now, so it falls back to thr_x here.
      host.push({ type: "card_removed", subId: sub.subId, threadId: "thr_t", machine: lidge, cardSeq: 3 });
      host.push({ type: "card_removed", subId: sub.subId, threadId: "thr_other", machine: lidge, cardSeq: 4 });
      let local = yield* updated("thr_x");
      while (tasksOf(local).length === 0) local = yield* updated("thr_x");
      yield* Fiber.interrupt(fiber);
      const snapshot = initial.kind === "snapshot" ? initial.snapshot.threads : [];
      return {
        laneBefore: tasksOf(snapshot.find((t) => t.id === laneKey)),
        localBefore: tasksOf(snapshot.find((t) => t.id === "thr_x")),
        laneAfter: tasksOf(lane),
        localAfter: tasksOf(local),
      };
    })).pipe(Effect.timeout("3 seconds")));
    expect(result.laneBefore).toEqual([encodeRemoteMachineThreadId("uuid-cc05", "thr_c")]);
    expect(result.localBefore).toEqual([]);
    expect(result.laneAfter).toEqual([]);
    expect(result.localAfter).toEqual([encodeRemoteMachineThreadId("uuid-cc05", "thr_d")]);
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

  it("projects remote host wokeAt, clears on host mark_read refresh, keeps cleared across cards_reset and a second client, and ignores manual unsnooze", async () => {
    const cc02 = { nodeId: "cc-02", name: "cc-02" };
    const wokeAt = "2026-12-03T12:04:00.000Z";
    const now = "2026-12-03T12:05:00.000Z";
    const remoteWokeId = encodeRemoteMachineThreadId("cc-02", "thr-remote-woke");
    const remoteManualId = encodeRemoteMachineThreadId("cc-02", "thr-remote-manual");

    let dismissedOnHost = false;
    let refuseNextMarkRead = true;
    let cardsSubId: string | null = null;
    const currentRemoteWokeCard = (): ThreadCard =>
      ({
        ...card("thr-remote-woke"),
        machine: cc02,
        appliedSeq: 42,
        cardSeq: 3,
        unread: false,
        lastSnoozeWakeAt: wokeAt,
        ...(dismissedOnHost ? {} : { wokeAt }),
        updatedAt: "2026-12-03T12:04:00.050Z",
      }) as ThreadCard;
    const manualUnsnoozeCard: ThreadCard = {
      ...card("thr-remote-manual"),
      machine: cc02,
      appliedSeq: 19,
      cardSeq: 4,
      unread: false,
      lastSnoozeWakeAt: wokeAt,
      updatedAt: "2026-12-03T12:04:10.000Z",
    } as ThreadCard;

    let hostStatusDelivered!: () => void;
    const hostStatusReady = new Promise<void>((resolve) => {
      hostStatusDelivered = resolve;
    });

    const makeClientHost = () => {
      let pushFrame: ((frame: Record<string, unknown>) => void) | null = null;
      const double = makeHostDouble({
        subscriptions: {
          subscribe_projects: [{ type: "projects", projects: [] }],
          subscribe_inbox: [{ type: "inbox", items: [] }],
        },
        onSend: (frame, { push }) => {
          pushFrame = push;
          if (frame.type === "subscribe_host_status") {
            push({ type: "host_status", subId: frame.subId, remoteMarkRead: true });
            hostStatusDelivered();
          }
          if (frame.type === "subscribe_cards") {
            cardsSubId = String(frame.subId);
            push({ type: "card_changed", subId: frame.subId, card: currentRemoteWokeCard() });
            push({ type: "card_changed", subId: frame.subId, card: manualUnsnoozeCard });
            push({ type: "cards_caught_up", subId: frame.subId, cursor: { epoch: "e", cardSeq: 4 } });
          }
          if (frame.type === "mark_read") {
            if (refuseNextMarkRead) {
              refuseNextMarkRead = false;
              push({
                type: "command_result",
                reqId: frame.reqId,
                ok: false,
                error: { code: "failed_precondition", reason: "remote_outdated", message: "Update remote host" },
              });
              return;
            }
            dismissedOnHost = true;
            push({ type: "command_result", reqId: frame.reqId, ok: true, value: {} });
            if (cardsSubId) {
              push({ type: "card_changed", subId: cardsSubId, card: currentRemoteWokeCard() });
            }
          }
        },
      });
      return { double, push: (frame: Record<string, unknown>) => pushFrame?.(frame) };
    };

    const target = new Goat2PenConnectionTarget({
      environmentId: EnvironmentId.make("machine"),
      label: "Machine",
      connectionId: "pen",
      nodeId: "pen-node-mac",
      noisePub: "key",
      relays: [],
      phoneKeyRef: "ref",
    });
    const wokeOf = (shell: ReturnType<typeof presentThreadShell> | undefined) => {
      if (!shell) return null;
      const candidate = threadWokeAt(shell, { now });
      return isThreadWoke(candidate, shell.lastVisitedAt ?? undefined) ? candidate : null;
    };

    // First client: observes Woke, refuses first mark_read (Woke stays), accepts second (Woke clears),
    // and survives a subsequent cards_reset with Woke still cleared.
    const client1 = makeClientHost();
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
            client1.double.socket,
            { subscribeProvidersOnConnect: false },
          );
          yield* session.ready;
          yield* Effect.promise(() => hostStatusReady);
          const events = yield* Queue.unbounded<unknown>();
          const fiber = yield* session.client[ORCHESTRATION_V2_WS_METHODS.subscribeShell]({}).pipe(
            Stream.runForEach((item) => Queue.offer(events, item)),
            Effect.forkScoped,
          );
          const takeKind = <T extends { kind: string }>(kind: T["kind"]) =>
            Effect.gen(function* () {
              while (true) {
                const item = (yield* Queue.take(events)) as { kind: string };
                if (item.kind === kind) return item as T;
              }
            });
          const snap = yield* takeKind<{
            kind: "snapshot";
            snapshot: { threads: ReadonlyArray<Parameters<typeof presentThreadShell>[1]> };
          }>("snapshot");
          const initialWoke = snap.snapshot.threads.find((t) => t.id === remoteWokeId);
          const initialManual = snap.snapshot.threads.find((t) => t.id === remoteManualId);
          expect(wokeOf(initialWoke ? presentThreadShell(target.environmentId, initialWoke) : undefined)).toBe(wokeAt);
          expect(wokeOf(initialManual ? presentThreadShell(target.environmentId, initialManual) : undefined)).toBeNull();

          // Refused mark_read fails and does not clear Woke.
          const refused = yield* session.client[ORCHESTRATION_V2_WS_METHODS.dispatchCommand]({
            type: "thread.visit",
            commandId: "cmd-woke-refused" as never,
            threadId: remoteWokeId as never,
            visitedAt: wokeAt,
          }).pipe(Effect.exit);
          expect(refused._tag).toBe("Failure");

          // Accepted mark_read triggers host card_changed refresh with wokeAt omitted.
          yield* session.client[ORCHESTRATION_V2_WS_METHODS.dispatchCommand]({
            type: "thread.visit",
            commandId: "cmd-woke-ok" as never,
            threadId: remoteWokeId as never,
            visitedAt: wokeAt,
          });
          const updated = yield* takeKind<{
            kind: "thread.updated";
            thread: Parameters<typeof presentThreadShell>[1];
          }>("thread.updated");
          expect(updated.thread.id).toBe(remoteWokeId);
          expect(wokeOf(presentThreadShell(target.environmentId, updated.thread))).toBeNull();

          // Reconnect/cards_reset from host keeps Woke cleared and manual unsnooze clear.
          client1.push({ type: "cards_reset", subId: cardsSubId, epoch: "e2", reason: "resync" });
          client1.push({ type: "card_changed", subId: cardsSubId, card: currentRemoteWokeCard() });
          client1.push({ type: "card_changed", subId: cardsSubId, card: manualUnsnoozeCard });
          client1.push({ type: "cards_caught_up", subId: cardsSubId, cursor: { epoch: "e2", cardSeq: 4 } });
          const resetSnap = yield* takeKind<{
            kind: "snapshot";
            snapshot: { threads: ReadonlyArray<Parameters<typeof presentThreadShell>[1]> };
          }>("snapshot");
          const afterResetWoke = resetSnap.snapshot.threads.find((t) => t.id === remoteWokeId);
          const afterResetManual = resetSnap.snapshot.threads.find((t) => t.id === remoteManualId);
          expect(wokeOf(afterResetWoke ? presentThreadShell(target.environmentId, afterResetWoke) : undefined)).toBeNull();
          expect(wokeOf(afterResetManual ? presentThreadShell(target.environmentId, afterResetManual) : undefined)).toBeNull();
          yield* Fiber.interrupt(fiber);
        }),
      ),
    );

    // Second client (or app restart): fresh wire connects to host and sees Woke already cleared.
    const client2 = makeClientHost();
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
            client2.double.socket,
            { subscribeProvidersOnConnect: false },
          );
          yield* session.ready;
          const snap = yield* session.client[ORCHESTRATION_V2_WS_METHODS.subscribeShell]({}).pipe(
            Stream.filter((item) => item.kind === "snapshot"),
            Stream.runHead,
            Effect.map(Option.getOrThrow),
          );
          if (snap.kind !== "snapshot") throw new Error("expected snapshot");
          const secondWoke = snap.snapshot.threads.find((t) => t.id === remoteWokeId);
          const secondManual = snap.snapshot.threads.find((t) => t.id === remoteManualId);
          expect(wokeOf(secondWoke ? presentThreadShell(target.environmentId, secondWoke) : undefined)).toBeNull();
          expect(wokeOf(secondManual ? presentThreadShell(target.environmentId, secondManual) : undefined)).toBeNull();
        }),
      ),
    );
  });

  it("P1-13: clears ghost pendingBackgroundTasks on local and other-peer launchers on live machine cards_reset", async () => {
    const cc05 = { nodeId: "uuid-cc05", name: "cc-05" };
    const lidge = { nodeId: "uuid-lidge", name: "lidge" };
    const localChild: ThreadCard = {
      ...card("thr_child_local"),
      machine: cc05,
      status: "running",
      launchedBy: { kind: "launch", threadId: "thr_parent", environmentId: "mbp-pen-base32-id", environmentLabel: null, threadTitle: null, via: "delegate_task" },
    } as ThreadCard;
    const lidgeChild: ThreadCard = {
      ...card("thr_child_lidge"),
      machine: cc05,
      status: "running",
      launchedBy: { kind: "launch", threadId: "thr_lidge_lane", environmentId: "lidge-pen-base32-id", environmentLabel: null, threadTitle: null, via: "delegate_task" },
    } as ThreadCard;
    const host = makeHostDouble({
      subscriptions: {
        subscribe_cards: [
          { type: "card_changed", card: card("thr_parent") },
          { type: "card_changed", card: { ...card("thr_lidge_lane"), machine: lidge } },
          { type: "card_changed", card: localChild },
          { type: "card_changed", card: lidgeChild },
          { type: "cards_caught_up", cursor: { epoch: "e", cardSeq: 1 } },
        ],
        subscribe_projects: [{ type: "projects", projects: [] }],
        subscribe_inbox: [{ type: "inbox", items: [] }],
      },
    });
    const laneKey = encodeRemoteMachineThreadId("uuid-lidge", "thr_lidge_lane");
    const tasksOf = (thread: { readonly pendingBackgroundTasks?: ReadonlyArray<{ readonly taskId: string }> | undefined } | undefined) =>
      (thread?.pendingBackgroundTasks ?? []).map((t) => t.taskId);

    const result = await Effect.runPromise(Effect.scoped(Effect.gen(function* () {
      const wire = yield* makeGoat2Wire(host.socket, { hostNodeId: "uuid-mbp" });
      const items = yield* Queue.unbounded<import("@goat2/contracts").OrchestrationV2ShellStreamItem>();
      const fiber = yield* Effect.forkChild(
        Stream.runForEach(subscribeGoat2Shell(wire, {}, { includeRemote: true, cardUpdateBatchMs: 0 }), (item) => Queue.offer(items, item)),
      );
      const initial = yield* Queue.take(items);
      yield* Queue.take(items); // synchronized
      const sub = host.sent.find((f) => f.type === "subscribe_cards");
      if (!sub || sub.type !== "subscribe_cards") throw new Error("missing cards subscription");
      host.push({ type: "cards_reset", subId: sub.subId, machine: cc05, epoch: "e2", reason: "epoch_changed" });
      let localAfter: ReadonlyArray<string> | undefined;
      let laneAfter: ReadonlyArray<string> | undefined;
      while (localAfter === undefined || laneAfter === undefined) {
        const item = yield* Queue.take(items);
        if (item.kind === "thread.updated" && item.thread.id === "thr_parent") localAfter = tasksOf(item.thread);
        if (item.kind === "thread.updated" && item.thread.id === laneKey) laneAfter = tasksOf(item.thread);
      }
      yield* Fiber.interrupt(fiber);
      const threads = initial.kind === "snapshot" ? initial.snapshot.threads : [];
      return {
        localBefore: tasksOf(threads.find((t) => t.id === "thr_parent")),
        laneBefore: tasksOf(threads.find((t) => t.id === laneKey)),
        localAfter,
        laneAfter,
      };
    })).pipe(Effect.timeout("1 second")));

    expect(result.localBefore).toEqual([encodeRemoteMachineThreadId("uuid-cc05", "thr_child_local")]);
    expect(result.laneBefore).toEqual([encodeRemoteMachineThreadId("uuid-cc05", "thr_child_lidge")]);
    expect(result.localAfter).toEqual([]);
    expect(result.laneAfter).toEqual([]);
  });

  it("P1-13: clears ghost pendingBackgroundTasks on exactResume machine cards_reset", async () => {
    const cc05 = { nodeId: "uuid-cc05", name: "cc-05" };
    const parentCard = card("thr_parent");
    const childCard: ThreadCard = {
      ...card("thr_child_local"),
      machine: cc05,
      status: "running",
      launchedBy: { kind: "launch", threadId: "thr_parent", environmentId: "mbp-pen-base32-id", environmentLabel: null, threadTitle: null, via: "delegate_task" },
    } as ThreadCard;
    const cursorStore = createGoat2ShellCursorStore();
    cursorStore.set("machine", {
      cursor: { epoch: "e", cardSeq: 1, remotes: [{ nodeId: "uuid-cc05", epoch: "rc1", cardSeq: 1 }] },
      cards: new Map<string, ThreadCard>([
        ["thr_parent", parentCard],
        ["uuid-cc05\0thr_child_local", childCard],
      ]),
      realProjects: new Map(),
      inbox: [],
      lastSequence: 5,
    });
    const host = makeHostDouble({
      subscriptions: {
        subscribe_cards: [
          { type: "cards_reset", machine: cc05, epoch: "rc2", reason: "epoch_changed" },
          { type: "cards_caught_up", delta: true, cursor: { epoch: "e", cardSeq: 1 } },
        ],
        subscribe_projects: [{ type: "projects", projects: [] }],
        subscribe_inbox: [{ type: "inbox", items: [] }],
      },
    });
    const emitted = await Effect.runPromise(Effect.scoped(Effect.gen(function* () {
      const wire = yield* makeGoat2Wire(host.socket, { hostNodeId: "uuid-mbp" });
      const items = yield* Queue.unbounded<import("@goat2/contracts").OrchestrationV2ShellStreamItem>();
      const fiber = yield* Effect.forkChild(
        Stream.runForEach(
          subscribeGoat2Shell(wire, { afterSequence: 5 }, { cursorStore, includeRemote: true, cardUpdateBatchMs: 0 }),
          (item) => Queue.offer(items, item),
        ),
      );
      const collected: Array<import("@goat2/contracts").OrchestrationV2ShellStreamItem> = [];
      for (;;) {
        const item = yield* Queue.take(items);
        collected.push(item);
        if (item.kind === "synchronized") break;
      }
      yield* Fiber.interrupt(fiber);
      return collected;
    })).pipe(Effect.timeout("1 second")));

    const parentUpdate = emitted.find(
      (item): item is Extract<typeof item, { kind: "thread.updated" }> =>
        item.kind === "thread.updated" && item.thread.id === "thr_parent",
    );
    expect(parentUpdate).toBeDefined();
    expect(parentUpdate?.thread.pendingBackgroundTasks).toEqual([]);
  });

  it("P1-14: refreshes a remote launcher when a local delegated child's launcher id becomes ambiguous", async () => {
    const lidge = { nodeId: "uuid-lidge", name: "lidge" };
    const localDelegated: ThreadCard = {
      ...card("thr_local_task"),
      status: "running",
      launchedBy: { kind: "launch", threadId: "thr_lidge_lane", environmentId: "lidge-pen-base32-id", environmentLabel: null, threadTitle: null, via: "delegate_task" },
    } as ThreadCard;
    const host = makeHostDouble({
      subscriptions: {
        subscribe_cards: [
          { type: "card_changed", card: { ...card("thr_lidge_lane"), machine: lidge } },
          { type: "card_changed", card: localDelegated },
          { type: "cards_caught_up", cursor: { epoch: "e", cardSeq: 1 } },
        ],
        subscribe_projects: [{ type: "projects", projects: [] }],
        subscribe_inbox: [{ type: "inbox", items: [] }],
      },
    });
    const laneKey = encodeRemoteMachineThreadId("uuid-lidge", "thr_lidge_lane");
    const tasksOf = (thread: { readonly pendingBackgroundTasks?: ReadonlyArray<{ readonly taskId: string }> | undefined } | undefined) =>
      (thread?.pendingBackgroundTasks ?? []).map((t) => t.taskId);

    const result = await Effect.runPromise(Effect.scoped(Effect.gen(function* () {
      const wire = yield* makeGoat2Wire(host.socket, { hostNodeId: "uuid-mbp" });
      const items = yield* Queue.unbounded<import("@goat2/contracts").OrchestrationV2ShellStreamItem>();
      const fiber = yield* Effect.forkChild(
        Stream.runForEach(subscribeGoat2Shell(wire, {}, { includeRemote: true, cardUpdateBatchMs: 0 }), (item) => Queue.offer(items, item)),
      );
      const initial = yield* Queue.take(items);
      yield* Queue.take(items); // synchronized
      const sub = host.sent.find((f) => f.type === "subscribe_cards");
      if (!sub || sub.type !== "subscribe_cards") throw new Error("missing cards subscription");
      // Local thread with colliding id arrives -> localDelegated's launcher is now ambiguous, lidge lane must drop it.
      host.push({ type: "card_changed", subId: sub.subId, card: { ...card("thr_lidge_lane"), cardSeq: 2 } });
      for (;;) {
        const item = yield* Queue.take(items);
        if (item.kind === "thread.updated" && item.thread.id === laneKey) {
          yield* Fiber.interrupt(fiber);
          const threads = initial.kind === "snapshot" ? initial.snapshot.threads : [];
          return {
            before: tasksOf(threads.find((t) => t.id === laneKey)),
            after: tasksOf(item.thread),
          };
        }
      }
    })).pipe(Effect.timeout("1 second")));

    expect(result.before).toEqual(["thr_local_task"]);
    expect(result.after).toEqual([]);
  });

  it("P2-10: resolves launchedBy.environmentId === environmentId !== hostNodeId consistently in shellProjection and threadRegistry", async () => {
    const lidge = { nodeId: "uuid-lidge", name: "lidge" };
    const cc05 = { nodeId: "uuid-cc05", name: "cc-05" };
    const localParent = card("thr_same");
    const remoteColliding: ThreadCard = { ...card("thr_same"), machine: lidge } as ThreadCard;
    const delegatedChild: ThreadCard = {
      ...card("thr_task"),
      machine: cc05,
      status: "running",
      launchedBy: { kind: "launch", threadId: "thr_same", environmentId: "env-uuid-mbp", environmentLabel: null, threadTitle: null, via: "delegate_task" },
    } as ThreadCard;

    // shellProjection.projectShellSnapshot must pass environmentId to makeLauncherOwnerIndex.
    const snap = projectShellSnapshot(
      [localParent, remoteColliding, delegatedChild],
      [],
      "env-uuid-mbp",
      [],
      "uuid-mbp",
    );
    expect(snap.threads.find((t) => t.id === "thr_same")?.pendingBackgroundTasks?.map((t) => t.taskId)).toEqual([
      encodeRemoteMachineThreadId("uuid-cc05", "thr_task"),
    ]);

    // Direct projectThreadShell fallback (without pre-indexed activeChildrenByParent) must also honor environmentId.
    const byId = new Map<string, ThreadCard>([
      ["thr_same", localParent],
      ["uuid-lidge\0thr_same", remoteColliding],
      ["uuid-cc05\0thr_task", delegatedChild],
    ]);
    const directShell = projectThreadShell(localParent, byId, [], undefined, "uuid-mbp", [], "env-uuid-mbp");
    expect(directShell?.pendingBackgroundTasks?.map((t) => t.taskId)).toEqual([
      encodeRemoteMachineThreadId("uuid-cc05", "thr_task"),
    ]);

    // subscribeGoat2Shell must record environmentId on threadRegistry so getGoat2ChildCards agrees with shellProjection.
    const host = makeHostDouble({
      hello: {
        type: "phone_hello",
        hello: { protocolVersion: 1, minProtocolVersion: 1, capabilities: [], hostVersion: "test" },
        environmentId: "env-uuid-mbp",
        label: "Machine",
        phoneId: "abcdefghijklmnopqrstuvwxyz",
      },
      subscriptions: {
        subscribe_cards: [
          { type: "card_changed", card: localParent },
          { type: "card_changed", card: remoteColliding },
          { type: "card_changed", card: delegatedChild },
          { type: "cards_caught_up", cursor: { epoch: "e", cardSeq: 1 } },
        ],
        subscribe_projects: [{ type: "projects", projects: [] }],
        subscribe_inbox: [{ type: "inbox", items: [] }],
      },
    });
    const childIds = await Effect.runPromise(Effect.scoped(Effect.gen(function* () {
      const wire = yield* makeGoat2Wire(host.socket, { hostNodeId: "uuid-mbp" });
      const items = yield* Queue.unbounded<import("@goat2/contracts").OrchestrationV2ShellStreamItem>();
      const fiber = yield* Effect.forkChild(
        Stream.runForEach(subscribeGoat2Shell(wire, {}, { includeRemote: true, cardUpdateBatchMs: 0 }), (item) => Queue.offer(items, item)),
      );
      yield* Queue.take(items); // snapshot
      yield* Queue.take(items); // synchronized
      const ids = getGoat2ChildCards(wire, "thr_same").map((c) => c.id);
      yield* Fiber.interrupt(fiber);
      return ids;
    })).pipe(Effect.timeout("1 second")));

    expect(childIds).toEqual(["thr_task"]);
  });

  it("scopes sideChatOf and forkedFrom thread ids to the remote machine on projected remote shells", async () => {
    const remoteMachine = { nodeId: "studio-1", name: "Mac Studio" };
    const remoteParent = { ...card("thr_parent"), machine: remoteMachine, cardSeq: 1 };
    const remoteSide = { ...card("thr_side"), machine: remoteMachine, sideChatOf: "thr_parent", cardSeq: 2 };
    const remoteFork = {
      ...card("thr_fork"),
      machine: remoteMachine,
      forkedFrom: { threadId: "thr_parent", runId: "run_1", seq: 1, epoch: "ep-1" },
      cardSeq: 3,
    };
    const host = makeHostDouble({
      subscriptions: {
        subscribe_cards: [
          { type: "card_changed", card: remoteParent },
          { type: "card_changed", card: remoteSide },
          { type: "card_changed", card: remoteFork },
          { type: "cards_caught_up", cursor: { epoch: "e", cardSeq: 3 } },
        ],
        subscribe_projects: [{ type: "projects", projects: [] }],
        subscribe_inbox: [{ type: "inbox", items: [] }],
      },
    });
    const snapshot = await Effect.runPromise(Effect.scoped(Effect.gen(function* () {
      const wire = yield* makeGoat2Wire(host.socket);
      const items = yield* Queue.unbounded<import("@goat2/contracts").OrchestrationV2ShellStreamItem>();
      const fiber = yield* Effect.forkChild(
        Stream.runForEach(subscribeGoat2Shell(wire, {}, { includeRemote: true, cardUpdateBatchMs: 0 }), (item) => Queue.offer(items, item)),
      );
      const first = yield* Queue.take(items);
      yield* Fiber.interrupt(fiber);
      return first;
    })).pipe(Effect.timeout("1 second")));

    expect(snapshot.kind).toBe("snapshot");
    if (snapshot.kind !== "snapshot") return;
    const byId = new Map<string, (typeof snapshot.snapshot.threads)[number]>(
      snapshot.snapshot.threads.map((t) => [t.id, t]),
    );
    const scopedParent = encodeRemoteMachineThreadId("studio-1", "thr_parent");
    const scopedSide = encodeRemoteMachineThreadId("studio-1", "thr_side");
    const scopedFork = encodeRemoteMachineThreadId("studio-1", "thr_fork");
    expect(byId.get(scopedSide)?.sideChatOf).toBe(scopedParent);
    expect(byId.get(scopedFork)?.forkedFrom).toEqual({
      type: "run",
      threadId: scopedParent,
      runId: "run_1",
    });
  });
});

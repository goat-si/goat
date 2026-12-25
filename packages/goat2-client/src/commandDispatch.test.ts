// Command dispatch core (Part 3 Wave 6A): thread target resolution, the command preflight after the capability gates,
// the outbox send gate and thread subscribe planning, as the web host client ran them.
import { describe, expect, it } from "vitest";
import type { MachineRef, ThreadCard } from "@goat2/contracts-rs";
import {
  outboxSendTarget,
  planCommand,
  planThreadSubscribe,
  rememberUnfencedWatched,
  resolveTerminalScope,
  resolveThreadTarget,
  workspaceScope,
  type CommandPlanContext,
  type OutboxSendTargetInput,
} from "./commandDispatch.ts";
import { emptyState, emptyThread } from "./hostStore.ts";
import { threadKey } from "./threadIdentity.ts";

const studio: MachineRef = { nodeId: "n1", name: "Studio" };
const card = (id: string, extra: Record<string, unknown> = {}): ThreadCard => ({ id, kind: "bot", title: id, status: "idle", cardSeq: 1, ...extra }) as unknown as ThreadCard;
const remoteKey = threadKey("t1", studio);
const cards = { local: card("local"), [remoteKey]: card("t1", { machine: studio }) };
const ctx = (extra: Partial<CommandPlanContext> = {}): CommandPlanContext => ({
  cards, remoteCaps: undefined, remoteDeleteArchiveSupported: true, commandTimeoutMs: 15000, defaultCommandTimeoutMs: 15000, ...extra,
});

describe("resolveThreadTarget", () => {
  it("resolves a machine-scoped key to the raw id and machine, and a local id to itself", () => {
    expect(resolveThreadTarget(cards, remoteKey)).toEqual({ threadId: "t1", machine: studio });
    expect(resolveThreadTarget({}, threadKey("t9", { nodeId: "n9" }))).toEqual({ threadId: "t9", machine: { nodeId: "n9", name: "n9" } });
    expect(resolveThreadTarget(cards, "local")).toEqual({ threadId: "local" });
    expect(resolveThreadTarget(cards, "local", studio)).toEqual({ threadId: "local", machine: studio });
  });

  it("scopes workspace frames: remote always, local thread only when the host takes it", () => {
    expect(workspaceScope(cards, { threadId: remoteKey }, false)).toEqual({ threadId: "t1", machine: studio });
    expect(workspaceScope(cards, { threadId: "local" }, false)).toEqual({});
    expect(workspaceScope(cards, { threadId: "local" }, true)).toEqual({ threadId: "local" });
    expect(workspaceScope(cards, undefined, true)).toEqual({});
  });

  it("finds a terminal's machine from the explicit scope, then the recorded open, then a watch", () => {
    const recorded = new Map([["term-a", { threadId: "t1", machine: studio }]]);
    const watch = { terminalId: "term-b", grid: { cols: 1, rows: 1 }, subId: null, scope: { threadId: remoteKey }, receive: () => {} };
    expect(resolveTerminalScope(cards, "term-a", undefined, recorded, [])).toEqual({ threadId: "t1", machine: studio });
    expect(resolveTerminalScope(cards, "term-b", undefined, recorded, [watch])).toEqual({ threadId: "t1", machine: studio });
    expect(resolveTerminalScope(cards, "term-c", { threadId: "local" }, recorded, [watch])).toEqual({});
    // Explicit local thread scope never falls through to a remote terminal that shares the same terminalId (e.g. t1).
    expect(resolveTerminalScope(cards, "term-a", { threadId: "local" }, recorded, [watch])).toEqual({});
    expect(resolveTerminalScope(cards, "term-b", { threadId: "local" }, recorded, [watch])).toEqual({});
  });
});

describe("planCommand", () => {
  it("keeps merge-back and memory receipts on one machine", () => {
    const cross = planCommand({ type: "merge_back", threadId: remoteKey, targetThreadId: threadKey("o", { nodeId: "n2" }) }, ctx());
    expect(cross).toMatchObject({ ok: false, error: { reason: "cross_machine_merge" } });
    const merges = { remoteMergeAndReceipts: true } as unknown as CommandPlanContext["remoteCaps"];
    const same = planCommand({ type: "merge_back", threadId: remoteKey, targetThreadId: threadKey("origin", studio) }, ctx({ remoteCaps: merges }));
    expect(same).toMatchObject({ ok: true, body: { threadId: "t1", machine: studio, targetThreadId: "origin" } });
    // The guard comes before the remote thread op gate: an older host refuses the merge itself.
    expect(planCommand({ type: "merge_back", threadId: remoteKey, targetThreadId: "origin" }, ctx())).toMatchObject({ ok: false, error: { reason: "remote_unsupported" } });
    const receipt = planCommand({ type: "memory_turn_receipt", threadId: remoteKey, machine: { nodeId: "n2", name: "x" } }, ctx());
    expect(receipt).toMatchObject({ ok: false, error: { reason: "conflicting_machine" } });
    expect(planCommand({ type: "memory_turn_receipt", threadId: remoteKey }, ctx({ remoteCaps: merges }))).toMatchObject({ ok: true, readOnly: true, body: { threadId: "t1", machine: studio } });
  });

  it("refuses a thread op the host does not forward for another machine, and scopes one it does", () => {
    const refused = planCommand({ type: "artifact_list", threadId: remoteKey }, ctx());
    expect(refused).toMatchObject({ ok: false, error: { reason: "remote_unsupported", message: expect.stringContaining("Studio") } });
    const caps = { remoteArtifacts: true } as unknown as CommandPlanContext["remoteCaps"];
    expect(planCommand({ type: "artifact_list", threadId: remoteKey }, ctx({ remoteCaps: caps }))).toMatchObject({ ok: true, body: { threadId: "t1", machine: studio } });
    expect(planCommand({ type: "artifact_list", threadId: "local" }, ctx())).toMatchObject({ ok: true, body: { threadId: "local" } });
    // An older connected host forwards artifact_list only: it would not know the library frames.
    expect(planCommand({ type: "artifact_query", threadId: remoteKey }, ctx({ remoteCaps: caps }))).toMatchObject({ ok: false, error: { reason: "remote_unsupported" } });
    const library = { remoteArtifacts: true, remoteArtifactLibrary: true } as unknown as CommandPlanContext["remoteCaps"];
    expect(planCommand({ type: "artifact_facets", threadId: remoteKey }, ctx({ remoteCaps: library }))).toMatchObject({ ok: true, body: { threadId: "t1", machine: studio } });
  });

  it("sends the thread's raw id when the command names its machine too", () => {
    const caps = { remoteThreadCommands: true, remoteSecretAnswers: true } as unknown as CommandPlanContext["remoteCaps"];
    for (const type of ["handoff_take_over", "answer_secret_request", "resolve_request"]) {
      expect(planCommand({ type, threadId: remoteKey, machine: studio }, ctx({ remoteCaps: caps })), type).toMatchObject({ ok: true, body: { type, threadId: "t1", machine: studio } });
      // The card may be gone or not loaded yet: the key itself names the thread.
      expect(planCommand({ type, threadId: remoteKey, machine: studio }, ctx({ cards: {}, remoteCaps: caps })), type).toMatchObject({ ok: true, body: { threadId: "t1", machine: studio } });
      const raw = { type, threadId: "t1", machine: studio };
      expect(planCommand(raw, ctx({ remoteCaps: caps })), type).toMatchObject({ ok: true, body: raw });
    }
  });

  it("never turns another machine's thread key into an id of the named machine", () => {
    const caps = { remoteThreadCommands: true } as unknown as CommandPlanContext["remoteCaps"];
    const other = { nodeId: "n2", name: "Laptop" };
    expect(planCommand({ type: "resolve_request", threadId: remoteKey, machine: other }, ctx({ remoteCaps: caps }))).toMatchObject({ ok: true, body: { threadId: remoteKey, machine: other } });
  });

  it("scopes remote delete/archive only on a host with remoteDeleteArchive", () => {
    expect(planCommand({ type: "archive_thread", threadId: remoteKey }, ctx({ remoteDeleteArchiveSupported: null }))).toMatchObject({ ok: false, error: { reason: "remote_outdated" } });
    expect(planCommand({ type: "delete_thread", threadId: remoteKey }, ctx())).toMatchObject({ ok: true, retain: true, body: { threadId: "t1", machine: studio } });
  });

  it("retains long commands, marks reads and honors a timeout override only at the default bound", () => {
    expect(planCommand({ type: "fork_thread", threadId: "local" }, ctx())).toMatchObject({ retain: true, readOnly: false, timeoutMs: 15000 });
    expect(planCommand({ type: "list_computer_use_apps" }, ctx())).toMatchObject({ retain: false, readOnly: true });
    expect(planCommand({ type: "git_status" }, ctx(), { timeoutMs: 40000, retainWhileConnected: true })).toMatchObject({ retain: true, timeoutMs: 40000 });
    expect(planCommand({ type: "git_status" }, ctx({ commandTimeoutMs: 50 }), { timeoutMs: 40000 })).toMatchObject({ timeoutMs: 50 });
  });
});

describe("outboxSendTarget", () => {
  const base = (extra: Partial<OutboxSendTargetInput> = {}): OutboxSendTargetInput => ({
    threadId: "local", resubscribing: false, watched: new Set(["local"]), replayKnownUnfenced: new Set(["local"]),
    state: { ...emptyState(), cardsCaughtUp: true, cards: { local: card("local") }, threads: { local: emptyThread("local", "s1") } }, ...extra,
  });

  it("sends to a caught-up unfenced thread and traces it resolved", () => {
    expect(outboxSendTarget(base())).toEqual({ threadId: "local", targetResolved: true, targetFenced: false });
  });

  it("waits while unresolved, resubscribing, fenced or its machine replays", () => {
    expect(outboxSendTarget(base({ threadId: null }))).toEqual({ threadId: null, targetResolved: false, targetFenced: false });
    expect(outboxSendTarget(base({ resubscribing: true }))).toEqual({ threadId: null, targetResolved: true, targetFenced: false });
    const fenced = base();
    expect(outboxSendTarget({ ...fenced, state: { ...fenced.state, cards: { local: card("local", { fenced: "x" }) } } })).toEqual({ threadId: null, targetResolved: true, targetFenced: true });
    const remote = base({ threadId: "t1", machine: studio });
    expect(outboxSendTarget({ ...remote, state: { ...remote.state, machinesReplaying: ["n1"] } }).threadId).toBeNull();
  });

  it("during a card replay sends only to a watched, subscribed local thread known unfenced", () => {
    const replay = base();
    const state = { ...replay.state, cardsCaughtUp: false };
    expect(outboxSendTarget({ ...replay, state }).threadId).toBe("local");
    expect(outboxSendTarget({ ...replay, state, replayKnownUnfenced: new Set() }).threadId).toBeNull();
    expect(outboxSendTarget({ ...replay, state, watched: new Set() }).threadId).toBeNull();
  });

  it("remembers which watched local threads were unfenced", () => {
    const known = new Set(["gone"]);
    rememberUnfencedWatched(["local", "gone", remoteKey], cards, known);
    expect([...known]).toEqual(["local"]);
  });
});

describe("planThreadSubscribe", () => {
  it("subscribes with the cursor and batches, naming a remote thread's machine", () => {
    const view = { ...emptyThread(remoteKey, "s1"), cursor: "c5" as never };
    const plan = planThreadSubscribe(view, cards);
    expect(plan.frame).toEqual({ type: "subscribe_thread", subId: "s1", threadId: "t1", after: "c5", includeInherited: true, acceptBatches: true, foldSettledTurns: true, machine: studio });
    expect(plan.resumed).toBe("s1");
  });

  it("pins an omitted card only on the machine matching the scoped key", () => {
    const view = emptyThread(remoteKey, "cold");
    expect(planThreadSubscribe(view, {}, { owner: studio }).frame).toMatchObject({ threadId: "t1", machine: studio });
    expect(planThreadSubscribe(view, {}, { owner: { ...studio, nodeId: "other" } }).frame).toBeNull();
  });

  it("starts a finished thread without a question over, and waits for a remote card's machine", () => {
    const finished = { ...cards, local: card("local", { latestRunOutcome: "completed" }) };
    const view = { ...emptyThread("local", "s2"), cursor: "c9" as never, lines: [{ type: "run.finished" } as never] };
    const plan = planThreadSubscribe(view, finished);
    expect(plan.view).toMatchObject({ cursor: null, lines: [], resetCount: 1 });
    expect(plan.resumed).toBeNull();
    const orphan = planThreadSubscribe(emptyThread(threadKey("x", { nodeId: "n7" }), "s3"), {});
    expect(orphan).toMatchObject({ frame: null, view: { subscriptionError: "Remote machine is unavailable." } });
    expect(planThreadSubscribe(emptyThread("local", null), cards).frame).toBeNull();
  });
});

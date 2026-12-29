import { describe, expect, it } from "vitest";
import {
  apply,
  botRows,
  deriveThread,
  emptyState,
  emptyThread,
  workerThreads,
  type HostState,
} from "./store.ts";
import { deriveThreadCached, shallowEqual, withThreadMeta } from "./HostProvider.tsx";
import { HostClient } from "./client.ts";
import { threadKey } from "./threadIdentity.ts";
import { memoryStorage } from "./outbox.ts";
import { blankCard, item, line } from "./fakeHost.ts";
import type { BotProfile, ClientFrame, ContentStreamKind, Fold, HostFrame, LogLine, ThreadCard } from "./wire.ts";
import type { ConnectionState, Transport } from "./transport.ts";

const AT = "2026-12-01T12:00:00.000Z";

function makeCard(id: string, seq: number, patch: Partial<ThreadCard> = {}): ThreadCard {
  return {
    ...blankCard(id, "thread", `Thread ${id}`, AT, { botId: null, parent: null, model: "gpt-6.1-sol", cwd: "/w" }),
    cardSeq: seq,
    ...patch,
  };
}

function makeBot(botId: string, sessionThreadId: string): BotProfile {
  return {
    botId,
    sessionThreadId,
    name: `Bot ${botId}`,
    purpose: "Test bot",
    role: botId === "main" ? "main" : "member",
    face: { shape: "circle", color: "#555", goat: botId === "main" },
    defaultModelSelection: { instanceId: "codex-default", model: "gpt-6.1-sol" },
  };
}

function textAppend(
  threadId: string,
  subId: string,
  itemId: string,
  text: string,
  { offset = 0, streamKind = "assistant_text" }: { offset?: number; streamKind?: ContentStreamKind } = {},
): HostFrame {
  return { type: "text_append", subId, threadId, itemId, offset, text, streamKind };
}

function threadState(): HostState {
  return { ...emptyState(), threads: { t: emptyThread("t", "s1") } };
}

function threadEvent(state: HostState, event: LogLine): HostState {
  return apply(state, { type: "thread_event", subId: "s1", threadId: "t", line: event }).state;
}

function startedRun() {
  return threadEvent(threadState(), line(1, AT, {
    type: "run.started", runId: "r1", inputIds: [], generation: 1, engineRef: null,
  }));
}

function completed(seq: number, at: string, runId: string, id: string, body: Parameters<typeof item>[4]) {
  return line(seq, at, { type: "item.completed", runId, engineLocator: null, item: item("t", runId, id, at, body) });
}

class ScriptedTransport implements Transport {
  state: ConnectionState = "connecting";
  sent: ClientFrame[] = [];
  private frameCbs = new Set<(f: HostFrame) => void>();
  private stateCbs = new Set<(s: ConnectionState) => void>();
  send(frame: ClientFrame) { this.sent.push(frame); }
  onFrame(cb: (f: HostFrame) => void) { this.frameCbs.add(cb); return () => { this.frameCbs.delete(cb); }; }
  onState(cb: (s: ConnectionState) => void) { this.stateCbs.add(cb); return () => { this.stateCbs.delete(cb); }; }
  open() { this.state = "open"; for (const cb of this.stateCbs) cb("open"); }
  emit(frame: HostFrame) { for (const cb of this.frameCbs) cb(frame); }
  close() { this.state = "closed"; for (const cb of this.stateCbs) cb("closed"); }
}

describe("streaming perf: structural sharing and zero reference churn", () => {
  it("text_append on thread T only replaces threads[T] and streaming; preserves cards, bots, toolOutput, other threads, lines, running, and streamKinds after first delta", () => {
    const tA = emptyThread("t-a", "sub-a");
    const tB = emptyThread("t-b", "sub-b");
    let state: HostState = {
      ...emptyState(),
      cardsSubId: "c1",
      cards: {
        "t-a": makeCard("t-a", 1, { status: "running" }),
        "t-b": makeCard("t-b", 2, { status: "idle" }),
      },
      bots: { main: makeBot("main", "t-a") },
      threads: { "t-a": tA, "t-b": tB },
      toolOutput: { "t-b": { cmd1: { kind: "command_output", text: "ok\n" } } },
    };

    // First delta sets streamKinds["m1"] = "assistant_text"
    state = apply(state, textAppend("t-a", "sub-a", "m1", "Hello")).state;
    expect(state.threads["t-a"]?.streaming["m1"]).toBe("Hello");
    expect(state.threads["t-a"]?.streamKinds["m1"]).toBe("assistant_text");

    const before = state;
    const beforeThreadA = before.threads["t-a"]!;
    const beforeThreadB = before.threads["t-b"]!;

    // Subsequent deltas must preserve streamKinds, lines, running, cards, bots, toolOutput, and threads["t-b"]
    for (let i = 0; i < 50; i++) {
      const offset = beforeThreadA.streaming["m1"]!.length + i * 2;
      const r = apply(state, textAppend("t-a", "sub-a", "m1", "xy", { offset }));
      state = r.state;
      expect(r.outgoing).toEqual([]);
      expect(state.cards).toBe(before.cards);
      expect(state.bots).toBe(before.bots);
      expect(state.toolOutput).toBe(before.toolOutput);
      expect(state.threads["t-b"]).toBe(beforeThreadB);
      expect(state.threads["t-a"]?.lines).toBe(beforeThreadA.lines);
      expect(state.threads["t-a"]?.running).toBe(beforeThreadA.running);
      expect(state.threads["t-a"]?.streamKinds).toBe(beforeThreadA.streamKinds);
      expect(state.threads["t-a"]).not.toBe(beforeThreadA);
    }
    expect(state.threads["t-a"]?.streaming["m1"]).toBe("Hello" + "xy".repeat(50));
  });

  it("text_append for command_output only replaces toolOutput[T][itemId]; preserves threads, cards, bots, and other threads' toolOutput", () => {
    const otherOutputs = { otherCmd: { kind: "command_output" as const, text: "keep" } };
    let state: HostState = {
      ...emptyState(),
      cardsSubId: "c1",
      cards: { "t-a": makeCard("t-a", 1, { status: "running" }) },
      bots: { main: makeBot("main", "t-a") },
      threads: { "t-a": emptyThread("t-a", "sub-a") },
      toolOutput: { "t-other": otherOutputs },
    };

    const before = state;
    for (const [text, offset] of [["line1\n", 0], ["line2\n", 6]] as const) {
      state = apply(state, textAppend("t-a", "sub-a", "cmd-1", text, { streamKind: "command_output", offset })).state;
      expect(state.threads).toBe(before.threads);
      expect(state.cards).toBe(before.cards);
      expect(state.bots).toBe(before.bots);
      expect(state.toolOutput["t-other"]).toBe(otherOutputs);
    }
    expect(state.toolOutput["t-a"]?.["cmd-1"]?.text).toBe("line1\nline2\n");
  });

  it("card_changed, card_removed (missing), bot_removed (missing), and machine cards_reset (0 cards) preserve exact untouched references", () => {
    const c1 = makeCard("t-1", 5, { status: "running", machine: { nodeId: "m1", name: "M1" } });
    const c2 = makeCard("t-2", 5, { status: "idle", machine: { nodeId: "m2", name: "M2" } });
    const key1 = threadKey(c1.id, c1.machine);
    const key2 = threadKey(c2.id, c2.machine);
    const b1 = makeBot("b1", "t-1");
    const state: HostState = {
      ...emptyState(),
      cardsSubId: "c1",
      cardsCaughtUp: true,
      cardCursor: { epoch: "e1", cardSeq: 5, remotes: [{ nodeId: "m1", epoch: "r1", cardSeq: 5 }] },
      cards: { [key1]: c1, [key2]: c2 },
      bots: { b1 },
      threads: { "t-1": emptyThread("t-1", "s1") },
    };

    // Stale cardSeq -> exact same state
    expect(apply(state, { type: "card_changed", subId: "c1", card: makeCard("t-1", 4, { machine: c1.machine! }) }).state).toBe(state);
    // Identical card object (active status) -> exact same state
    expect(apply(state, { type: "card_changed", subId: "c1", card: c1 }).state).toBe(state);
    // Removing missing card -> exact same state (no cards clone)
    expect(apply(state, { type: "card_removed", subId: "c1", threadId: "missing", cardSeq: 6 }).state).toBe(state);
    // Identical bot object -> exact same state
    expect(apply(state, { type: "bot_changed", subId: "c1", bot: b1 }).state).toBe(state);
    // Removing missing bot -> exact same state (no bots clone)
    expect(apply(state, { type: "bot_removed", subId: "c1", botId: "missing" }).state).toBe(state);

    // Machine-scoped cards_reset for a machine with 0 cards -> exact same state.cards and state.cardCursor
    const resetMachine = (epoch: string, machine: { nodeId: string; name: string }) =>
      apply(state, { type: "cards_reset", subId: "c1", reason: "epoch_changed", epoch, machine }).state;
    const resetEmpty = resetMachine("r99", { nodeId: "m99", name: "M99" });
    expect(resetEmpty.cards).toBe(state.cards);
    expect(resetEmpty.bots).toBe(state.bots);
    expect(resetEmpty.threads).toBe(state.threads);
    expect(resetEmpty.cardCursor).toBe(state.cardCursor);

    // Machine-scoped cards_reset for m1 -> drops t-1, keeps c2 reference, threads/bots unchanged
    const resetM1 = resetMachine("r1b", { nodeId: "m1", name: "M1" });
    expect(resetM1.cards[key1]).toBeUndefined();
    expect(resetM1.cards[key2]).toBe(c2);
    expect(resetM1.threads).toBe(state.threads);
    expect(resetM1.bots).toBe(state.bots);
  });

  it("run.finished with empty running keeps running reference intact", () => {
    let state = startedRun();
    const runningBefore = state.threads.t!.running;
    state = threadEvent(state, line(2, AT, { type: "run.finished", runId: "r1", outcome: "completed" }));
    expect(state.threads.t!.running).toBe(runningBefore);
  });
});

describe("deriveThread semantic parity & scaling", () => {
  it("preserves exact user-message ordering across run.started (multiple inputs), input.delivered, and checkpoint steeredInputs", () => {
    let state = threadState();
    const push = (event: LogLine) => {
      state = threadEvent(state, event);
    };
    const at = (seq: number) => `2026-12-01T00:00:${String(seq).padStart(2, "0")}Z`;
    const accept = (seq: number, id: number, mode: "followup" | "steer", text: string) =>
      push(line(seq, at(seq), {
        type: "input.accepted", inputId: `i${id}`, from: { kind: "user" }, mode, text, clientRequestId: `c${id}`,
      }));

    // Accept i1 then i2, then run.started lists ["i2", "i1"] in reversed order: accepted Map order (i1 then i2) must win.
    accept(1, 1, "followup", "first");
    accept(2, 2, "followup", "second");
    push(line(3, at(3), { type: "run.started", runId: "r1", inputIds: ["i2", "i1"], generation: 1, engineRef: null }));
    accept(4, 3, "steer", "steer msg");
    push(line(5, at(5), { type: "input.delivered", inputId: "i3", runId: "r1", as: "steer", outcome: "accepted" }));
    push(completed(6, at(6), "r1", "cmd1", { type: "command_execution", input: "ls", status: "completed" }));
    push(completed(7, at(7), "r1", "cmd2", { type: "command_execution", input: "pwd", status: "completed" }));
    push(completed(8, at(8), "r1", "msg1", {
      type: "assistant_message", messageId: "m1", text: "done", streaming: false,
    }));

    const d = deriveThread(state.threads.t);
    expect(d.entries.map((e) => (e.kind === "user" ? `u:${e.inputId}` : e.kind === "work" ? `w:${e.steps.length}` : `b:${e.kind}`))).toEqual([
      "u:i1",
      "u:i2",
      "u:i3",
      "w:2",
      "b:bot",
    ]);

    // Checkpoint carrying steeredInputs emits after the subsequent non-checkpoint line (exact parity).
    const fold: Fold = {
      activeRunId: "r2",
      activeRunInputIds: [],
      activeRunReachedEngine: true,
      heldInputs: [],
      runningChildIds: [],
      lastRunOutcome: null,
      counters: { inputs: 1, runs: 1, items: 0 },
      queuedInputs: [],
      steeredInputs: [{ inputId: "st-cp", text: "from checkpoint", mode: "steer", source: { kind: "user" } }],
      openRequests: [],
    };
    let s2 = threadEvent(threadState(), line(10, AT, { type: "checkpoint", card: makeCard("t", 1), fold }));
    expect(deriveThread(s2.threads.t).entries).toEqual([]);
    s2 = threadEvent(s2, completed(11, AT, "r2", "m2", {
      type: "assistant_message", messageId: "m2", text: "hi", streaming: false,
    }));
    expect(deriveThread(s2.threads.t).entries.map((e) => e.kind)).toEqual(["bot", "user"]);
  });

  it("deriveThreadCached avoids entries clone on non-assistant streaming and withThreadMeta caches wrapper references", () => {
    let state = startedRun();
    const baseDerived = deriveThreadCached(state.threads.t);
    const meta1 = withThreadMeta(baseDerived, false, false);
    const meta2 = withThreadMeta(baseDerived, false, false);
    const meta3 = withThreadMeta(baseDerived, true, false);
    expect(meta1).toBe(meta2);
    expect(meta3).not.toBe(meta1);
    expect(meta3.caughtUp).toBe(true);

    // Reasoning streaming delta must NOT clone base entries or churn DerivedThread reference.
    state = apply(state, textAppend("t", "s1", "reason-1", "thinking...", { streamKind: "reasoning_text" })).state;
    const afterReasoning = deriveThreadCached(state.threads.t);
    expect(afterReasoning).toBe(baseDerived);

    // Assistant text delta produces live entry and caches on repeat read.
    state = apply(state, textAppend("t", "s1", "ans-1", "Hello")).state;
    const live1 = deriveThreadCached(state.threads.t);
    const live2 = deriveThreadCached(state.threads.t);
    expect(live1).toBe(live2);
    expect(live1.entries.at(-1)).toMatchObject({ kind: "bot", text: "Hello", streaming: true });

    // shallowEqual correctness on arrays & objects
    expect(shallowEqual([1, 2, 3], [1, 2, 3])).toBe(true);
    expect(shallowEqual([1, 2], [1, 2, 3])).toBe(false);
    expect(shallowEqual({ a: 1, b: 2 }, { a: 1, b: 2 })).toBe(true);
    expect(shallowEqual({ a: 1 }, { a: 1, b: undefined })).toBe(false);
    expect(shallowEqual([], {})).toBe(false);
  });
});

describe("WeakMap card indexing for workerThreads & botRows across 30 machines / 1,200 cards", () => {
  it("caches repeated selector reads across streaming frames and invalidates cleanly when cards or bots change", () => {
    const cards: Record<string, ThreadCard> = {};
    const bots: Record<string, BotProfile> = {};
    for (let b = 0; b < 5; b++) {
      const botId = b === 0 ? "main" : `bot-${b}`;
      const tid = `t-bot-${b}`;
      bots[botId] = makeBot(botId, tid);
      cards[tid] = makeCard(tid, b + 1, { kind: "bot", botId, status: "idle" });
    }
    for (let i = 0; i < 1200; i++) {
      const parentId = i < 20 ? "t-bot-0" : null;
      cards[`t-${i}`] = makeCard(`t-${i}`, 10 + i, {
        status: i % 5 === 0 ? "running" : "idle",
        updatedAt: `2026-12-01T12:${String(Math.floor(i / 60) % 60).padStart(2, "0")}:${String(i % 60).padStart(2, "0")}Z`,
        ...(parentId && i % 2 === 0
          ? { parent: { threadId: parentId, byItemId: `sub-${i}` } }
          : {
              machine: { nodeId: `m-${i % 30}`, name: `Machine ${i % 30}` },
              ...(parentId
                ? {
                    launchedBy: {
                      kind: "launch",
                      threadId: parentId,
                      environmentId: "env-local",
                      environmentLabel: null,
                      threadTitle: null,
                      via: "delegate_task",
                    },
                  }
                : {}),
            }),
      });
    }
    let state: HostState = {
      ...emptyState(),
      cardsSubId: "c1",
      cards,
      bots,
      threads: { "t-0": emptyThread("t-0", "sub-0") },
    };

    const rows1 = botRows(state);
    const workers1 = workerThreads(state, "t-bot-0");
    const emptyWorkers1 = workerThreads(state, "t-no-children");
    expect(rows1).toHaveLength(5);
    expect(workers1).toHaveLength(20);
    expect(emptyWorkers1).toEqual([]);

    // Streaming delta replaces state and state.threads, NOT state.cards or state.bots -> exact === cache hits!
    state = apply(state, textAppend("t-0", "sub-0", "m1", "token")).state;
    expect(botRows(state)).toBe(rows1);
    expect(workerThreads(state, "t-bot-0")).toBe(workers1);
    expect(workerThreads(state, "t-no-children")).toBe(emptyWorkers1);

    // Updating a card invalidates the WeakMap index immediately (no stale data!)
    state = apply(state, {
      type: "card_changed",
      subId: "c1",
      card: makeCard("t-new-worker", 9999, {
        status: "running",
        parent: { threadId: "t-bot-0", byItemId: "sub-new" },
      }),
    }).state;
    const workers2 = workerThreads(state, "t-bot-0");
    expect(workers2).not.toBe(workers1);
    expect(workers2).toHaveLength(21);

    // Updating bots invalidates botRows cleanly
    state = apply(state, {
      type: "bot_changed",
      subId: "c1",
      bot: makeBot("bot-extra", "t-bot-extra"),
    }).state;
    expect(botRows(state)).toHaveLength(6);
  });

  it("HostClient copy-on-write never leaves WeakMap card index stale after resolveTarget or getSnapshot", () => {
    const transport = new ScriptedTransport();
    const client = new HostClient(transport, { outbox: memoryStorage(), cache: null, demo: null });
    transport.open();
    const sub = transport.sent.findLast((f) => f.type === "subscribe_cards") as Extract<ClientFrame, { type: "subscribe_cards" }>;
    transport.emit({ type: "card_changed", subId: sub.subId, card: makeCard("t-bot", 1, { kind: "bot", botId: "helper" }) });
    transport.emit({ type: "cards_caught_up", subId: sub.subId, cursor: { epoch: "e1", cardSeq: 1 } });

    // resolveTarget uses botRows fallback when bot profile is absent (card-only bot)
    expect(client.resolveTarget({ botId: "helper" })).toBe("t-bot");
    const rowsBefore = botRows(client.getSnapshot().state);
    expect(rowsBefore.find((r) => r.botId === "helper")?.threadId).toBe("t-bot");

    // Subsequent card_changed must copy cards and reflect new card in botRows
    transport.emit({ type: "card_changed", subId: sub.subId, card: makeCard("t-bot", 2, { kind: "bot", botId: "helper", title: "Updated Helper", status: "running" }) });
    transport.emit({ type: "cards_caught_up", subId: sub.subId, cursor: { epoch: "e1", cardSeq: 2 } });
    const rowsAfter = botRows(client.getSnapshot().state);
    expect(rowsAfter).not.toBe(rowsBefore);
    expect(rowsAfter.find((r) => r.botId === "helper")?.state).toBe("working");
    client.close();
  });
});

describe("scale structural invariants and review regression guards", () => {
  it("folds a checkpoint queue with a repeated input ID as the host's fold.rs does: a cancel takes one entry", () => {
    const dupInput = { inputId: "dup-1", text: "hello", mode: "followup" as const, source: { kind: "user" as const } };
    const fold: Fold = {
      activeRunId: null,
      activeRunInputIds: [],
      activeRunReachedEngine: false,
      heldInputs: [],
      runningChildIds: [],
      lastRunOutcome: "completed",
      counters: { inputs: 1, runs: 0, items: 0 },
      queuedInputs: [dupInput, dupInput],
      openRequests: [],
    };
    const view = emptyThread("t-dup", "s1");
    view.lines = [
      line(1, AT, { type: "checkpoint", card: makeCard("t-dup", 1), fold }),
      line(2, AT, { type: "input.changed", inputId: "dup-1", cancelled: true }),
    ];
    // The host never writes a repeated id (input.accepted skips known ids); the shared fold follows fold.rs take_queued.
    const derived = deriveThread(view);
    expect(derived.queued).toEqual([dupInput]);
  });

  it("clears live streaming state when a fenced card arrives with running status in store.apply", () => {
    let state: HostState = {
      ...emptyState(),
      cardsSubId: "c1",
      threads: { "t-fenced": emptyThread("t-fenced", "s1") },
    };
    state = apply(state, textAppend("t-fenced", "s1", "m1", "partial")).state;
    expect(state.threads["t-fenced"]?.streaming["m1"]).toBe("partial");
    state = apply(state, {
      type: "card_changed",
      subId: "c1",
      card: makeCard("t-fenced", 2, {
        status: "running",
        appliedSeq: 1,
        fenced: { at: AT, reason: "disk_full" },
      }),
    }).state;
    expect(state.cards["t-fenced"]?.status).toBe("failed");
    expect(state.threads["t-fenced"]?.streaming).toEqual({});
  });
});

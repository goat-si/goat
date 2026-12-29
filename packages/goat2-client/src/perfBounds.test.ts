import { describe, expect, it, vi } from "vitest";
import type { AgentCursorSnapshot, Fold, HostFrame, LogLine, MachineRef } from "@goat2/contracts-rs";
import { applyQueueFoldLine, emptyFold } from "./queueFold.ts";
import { mergeLines } from "./threadSync.ts";
import { createOscScanner, MAX_OSC_PAYLOAD } from "./terminalOsc.ts";
import {
  MAX_UNCERTAIN_MUTATIONS,
  MAX_UNCERTAIN_STARTS,
  startThreadOnce,
  trackedMutationOnce,
  type MutationAttempt,
  type StartThreadSlot,
} from "./feedCommands.ts";
import { agentCursorEvent, MAX_AGENT_CURSORS } from "./frameRouter.ts";
import { MAX_TERMINAL_SCOPES } from "./hostClient/commands.ts";
import { setup } from "./hostClient/coreSetup.test-utils.ts";
import type { AgentCursorFrameEvent } from "./clientSharedTypes.ts";

function makeLine(seq: number, type: "item.completed" | "thread.renamed" | "run.accepted", extra: Record<string, unknown> = {}): LogLine {
  if (type === "item.completed") {
    return {
      v: 1,
      seq,
      at: "2026-12-29T00:00:00.000Z",
      type: "item.completed",
      runId: "r1",
      item: { id: `i-${seq}`, type: "assistant_message", text: "ok" },
      ...extra,
    } as unknown as LogLine;
  }
  if (type === "run.accepted") {
    return {
      v: 1,
      seq,
      at: "2026-12-29T00:00:00.000Z",
      type: "run.accepted",
      runId: "r1",
      ...extra,
    } as unknown as LogLine;
  }
  return {
    v: 1,
    seq,
    at: "2026-12-29T00:00:00.000Z",
    type: "thread.renamed",
    title: `title-${seq}`,
    ...extra,
  } as unknown as LogLine;
}

describe("packages/goat2-client V8 GC & memory bounds", () => {
  it("applyQueueFoldLine preserves queue array references on item.completed, run.accepted, and non-queue lines", () => {
    const base: Fold = {
      ...emptyFold(),
      activeRunId: "r1",
      activeRunInputIds: ["in-1"],
      activeRunReachedEngine: false,
      queuedInputs: [
        {
          inputId: "in-2",
          text: "queued",
          mode: "followup",
          source: { kind: "human" },
        } as unknown as Fold["queuedInputs"][number],
      ],
      heldInputs: [],
      openRequests: [],
      counters: { runs: 1, items: 0, inputs: 2 },
    };

    const afterItem = applyQueueFoldLine(base, makeLine(2, "item.completed"));
    expect(afterItem.counters.items).toBe(1);
    expect(afterItem.activeRunReachedEngine).toBe(true);
    expect(afterItem.queuedInputs).toBe(base.queuedInputs);
    expect(afterItem.activeRunInputIds).toBe(base.activeRunInputIds);
    expect(afterItem.heldInputs).toBe(base.heldInputs);
    expect(afterItem.openRequests).toBe(base.openRequests);

    // Non-queue line returns exact same fold object (0 allocations).
    const afterRename = applyQueueFoldLine(afterItem, makeLine(3, "thread.renamed"));
    expect(afterRename).toBe(afterItem);

    // run.accepted when already reached returns exact same fold object.
    const afterAcceptedAgain = applyQueueFoldLine(afterItem, makeLine(4, "run.accepted"));
    expect(afterAcceptedAgain).toBe(afterItem);

    // run.accepted flipping reachedEngine preserves all array references.
    const afterAccepted = applyQueueFoldLine(base, makeLine(2, "run.accepted"));
    expect(afterAccepted.activeRunReachedEngine).toBe(true);
    expect(afterAccepted.queuedInputs).toBe(base.queuedInputs);
    expect(afterAccepted.activeRunInputIds).toBe(base.activeRunInputIds);

    // Synthetic fold with stale startingInputIds still normalizes accurately.
    const staleFold: Fold = { ...base, startingInputIds: ["in-1", "in-2"] };
    const normalized = applyQueueFoldLine(staleFold, makeLine(5, "thread.renamed"));
    expect(normalized.startingInputIds).toEqual(["in-2"]);
  });

  it("mergeLines fast-path merges sorted inputs in O(N) with b winning on ties, and falls back on unsorted inputs", () => {
    const a1 = makeLine(1, "thread.renamed", { title: "a1" });
    const a3 = makeLine(3, "thread.renamed", { title: "a3" });
    const a5 = makeLine(5, "thread.renamed", { title: "a5" });
    const b2 = makeLine(2, "thread.renamed", { title: "b2" });
    const b3 = makeLine(3, "thread.renamed", { title: "b3-wins" });
    const b6 = makeLine(6, "thread.renamed", { title: "b6" });

    const merged = mergeLines([a1, a3, a5], [b2, b3, b6]);
    expect(merged.map((l) => l.seq)).toEqual([1, 2, 3, 5, 6]);
    expect(merged[2]).toBe(b3);

    // Unsorted / duplicate seq inputs fall back to Map + sort.
    const unsorted = mergeLines([a5, a1, a3], [b3, b2]);
    expect(unsorted.map((l) => l.seq)).toEqual([1, 2, 3, 5]);
    expect(unsorted[2]).toBe(b3);
  });

  it("createOscScanner fast-skips plain text and handles split, C1, ESC-aborted, and overflow sequences", () => {
    const scanner = createOscScanner();
    expect(scanner.scan("plain terminal output without escapes 1234567890")).toEqual([]);
    // Split ESC ] ... BEL across chunks
    expect(scanner.scan("hello \x1b")).toEqual([]);
    expect(scanner.scan("]2;my ")).toEqual([]);
    expect(scanner.scan("title\x07trailing")).toEqual([{ kind: "title", text: "my title" }]);
    // Split ST terminator (\x1b\\) + C1 0x9d / 0x9c
    expect(scanner.scan("\x1b]7;file://box/tmp/dir\x1b")).toEqual([]);
    expect(scanner.scan("\\\x9d2;c1title\x9c")).toEqual([
      { kind: "cwd", host: "box", path: "/tmp/dir" },
      { kind: "title", text: "c1title" },
    ]);
    // ESC ] inside an unterminated OSC aborts the first and parses the second
    expect(scanner.scan("\x1b]2;aborted\x1b]2;kept\x07")).toEqual([{ kind: "title", text: "kept" }]);
    // Exact MAX_OSC_PAYLOAD succeeds; MAX_OSC_PAYLOAD + 1 overflows and is dropped
    const exactTitle = "x".repeat(MAX_OSC_PAYLOAD - 2); // "2;" + exactTitle === MAX_OSC_PAYLOAD
    expect(scanner.scan(`\x1b]2;${exactTitle}\x07`)).toEqual([{ kind: "title", text: exactTitle }]);
    expect(scanner.scan(`\x1b]2;${exactTitle}y\x07`)).toEqual([]);
  });

  it("caps uncertain start_thread and mutation fingerprints while never evicting active pending mutations", async () => {
    const slot: StartThreadSlot = { attempt: null, uncertain: new Map(), listeners: new Set() };
    let seq = 0;
    const unknownResult = (id: string) => ({
      type: "command_result" as const,
      reqId: id,
      ok: false as const,
      error: { code: "unknown_outcome" as const, reason: "unknown_outcome", message: "timed out", retryable: false },
    });

    for (let i = 0; i < MAX_UNCERTAIN_STARTS + 12; i += 1) {
      await startThreadOnce(slot, { draft: i }, {
        command: async (_b, id) => unknownResult(id),
        newId: () => `s-${++seq}`,
        refusal: () => null,
      });
    }
    expect(slot.uncertain.size).toBe(MAX_UNCERTAIN_STARTS);
    expect(slot.uncertain.has(JSON.stringify({ draft: 0 }))).toBe(false);
    expect(slot.uncertain.has(JSON.stringify({ draft: MAX_UNCERTAIN_STARTS + 11 }))).toBe(true);

    const attempts = new Map<string, MutationAttempt>();
    let releasePending!: (r: { type: "command_result"; reqId: string; ok: true; value: Record<string, never> }) => void;
    const activePending = trackedMutationOnce(attempts, { action: "inflight" }, "m-inflight", {
      command: () => new Promise((resolve) => { releasePending = resolve; }),
      newId: () => `m-${++seq}`,
    });

    for (let i = 0; i < MAX_UNCERTAIN_MUTATIONS + 10; i += 1) {
      await trackedMutationOnce(attempts, { action: i }, undefined, {
        command: async (_b, id) => unknownResult(id),
        newId: () => `m-${++seq}`,
      });
    }

    // Active pending mutation is still tracked alongside MAX_UNCERTAIN_MUTATIONS uncertain entries.
    expect(attempts.has(JSON.stringify({ action: "inflight" }))).toBe(true);
    let uncertainCount = 0;
    for (const entry of attempts.values()) if (entry.uncertain) uncertainCount += 1;
    expect(uncertainCount).toBe(MAX_UNCERTAIN_MUTATIONS);
    expect(attempts.has(JSON.stringify({ action: 0 }))).toBe(false);
    expect(attempts.has(JSON.stringify({ action: MAX_UNCERTAIN_MUTATIONS + 9 }))).toBe(true);

    releasePending({ type: "command_result", reqId: "m-inflight", ok: true, value: {} });
    await activePending;
    expect(attempts.has(JSON.stringify({ action: "inflight" }))).toBe(false);
  });

  it("caps visible agent cursor cache to MAX_AGENT_CURSORS", () => {
    const lastCursors = new Map<string, AgentCursorFrameEvent>();
    for (let i = 0; i < MAX_AGENT_CURSORS + 15; i += 1) {
      agentCursorEvent(
        {
          type: "agent_cursor",
          subId: "s1",
          threadId: `t-${i}`,
          snapshot: {
            identity: { targetId: `target-${i}` },
            phase: "moving",
          } as unknown as AgentCursorSnapshot,
        },
        lastCursors,
      );
    }
    expect(lastCursors.size).toBe(MAX_AGENT_CURSORS);
    expect(lastCursors.has("t-0\u0000target-0")).toBe(false);
    expect(lastCursors.has(`t-${MAX_AGENT_CURSORS + 14}\u0000target-${MAX_AGENT_CURSORS + 14}`)).toBe(true);
  });

  it("bounds remote terminalScopes and avoids cross-thread/cards/connection wakes during text_append streaming", () => {
    const { client, deliver } = setup();

    // Open two threads so we can verify thread-scoped streaming wakes.
    const unwatchA = client.watchThread("t-a");
    const unwatchB = client.watchThread("t-b");
    const subA = client.getSnapshot().state.threads["t-a"]?.subId;
    expect(subA).toBeTruthy();

    const onA = vi.fn();
    const onB = vi.fn();
    const onCards = vi.fn();
    const onConn = vi.fn();
    client.subscribeThread("t-a", onA);
    client.subscribeThread("t-b", onB);
    client.subscribeCards(onCards);
    client.subscribeConnection(onConn);

    deliver({
      type: "text_append",
      subId: subA!,
      threadId: "t-a",
      itemId: "i1",
      offset: 0,
      text: "hello ",
    });
    deliver({
      type: "text_append",
      subId: subA!,
      threadId: "t-a",
      itemId: "i1",
      offset: 6,
      text: "world",
    });

    expect(onA).toHaveBeenCalledTimes(2);
    expect(onB).toHaveBeenCalledTimes(0);
    expect(onCards).toHaveBeenCalledTimes(0);
    expect(onConn).toHaveBeenCalledTimes(0);

    // Bound terminalScopes via protected recordTerminalScope
    const internal = client as unknown as {
      recordTerminalScope(id: string, target: { readonly threadId: string; readonly machine?: MachineRef }): void;
      terminalScopes: Map<string, unknown>;
    };
    const remote: MachineRef = { nodeId: "node-1", name: "Box" };
    for (let i = 0; i < MAX_TERMINAL_SCOPES + 25; i += 1) {
      internal.recordTerminalScope(`term-${i}`, { threadId: `t-${i}`, machine: remote });
    }
    expect(internal.terminalScopes.size).toBe(MAX_TERMINAL_SCOPES);

    unwatchA();
    unwatchB();
    client.close();
  });

  it("handles re-entrant sole listeners without infinite loops or spurious sibling wakes and syncs hydrated thread removal", () => {
    const { client, deliver } = setup({
      cache: {
        load: () => ({
          cards: {},
          bots: {},
          lines: {
            "t-cached": [makeLine(1, "thread.renamed")],
          },
        }),
        save: () => {},
      },
    });

    // Hydrated thread eviction on the very first state mutation wakes subscribeThread (threadChunksSyncedRef seeded).
    const onCachedRemoved = vi.fn();
    const unsubCached = client.subscribeThread("t-cached", onCachedRemoved);
    const internal = client as unknown as {
      setState(next: ReturnType<typeof client.getSnapshot>["state"]): void;
    };
    const prevState = client.getSnapshot().state;
    expect(prevState.threads["t-cached"]).toBeDefined();
    internal.setState({ ...prevState, threads: {} });
    expect(onCachedRemoved).toHaveBeenCalledTimes(1);
    unsubCached();

    // Sole thread listener unsubscribes + re-subscribes itself and adds a sibling during notify(): must fire once,
    // never loop infinitely, and never spuriously notify the newly added sibling in the same tick.
    const unwatch = client.watchThread("t-reent");
    const subId = client.getSnapshot().state.threads["t-reent"]?.subId;
    expect(subId).toBeTruthy();
    const sibling = vi.fn();
    let calls = 0;
    let unsubSelf = () => {};
    const self = () => {
      calls += 1;
      if (calls === 1) {
        unsubSelf();
        unsubSelf = client.subscribeThread("t-reent", self);
        client.subscribeThread("t-reent", sibling);
      }
    };
    unsubSelf = client.subscribeThread("t-reent", self);

    deliver({
      type: "text_append",
      subId: subId!,
      threadId: "t-reent",
      itemId: "i1",
      offset: 0,
      text: "ping",
    });

    expect(calls).toBe(1);
    expect(sibling).toHaveBeenCalledTimes(0);

    // Same re-entrancy guard on sole cardsListeners callback.
    let cardCalls = 0;
    const cardSibling = vi.fn();
    let unsubCardSelf = () => {};
    const cardSelf = () => {
      cardCalls += 1;
      if (cardCalls === 1) {
        unsubCardSelf();
        unsubCardSelf = client.subscribeCards(cardSelf);
        client.subscribeCards(cardSibling);
      }
    };
    unsubCardSelf = client.subscribeCards(cardSelf);
    const s2 = client.getSnapshot().state;
    internal.setState({ ...s2, cards: { ...s2.cards } });
    expect(cardCalls).toBe(1);
    expect(cardSibling).toHaveBeenCalledTimes(0);

    unsubSelf();
    unsubCardSelf();
    unwatch();
    client.close();
  });
});

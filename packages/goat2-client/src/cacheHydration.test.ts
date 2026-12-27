// hydrateCachedState (Part 3 Wave 7): the cold-start state a host client rebuilds from its card cache.
import { describe, expect, it } from "vitest";
import type { LogLine, ThreadCard } from "@goat2/contracts-rs";
import { hydrateCachedState } from "./cacheHydration.ts";
import { threadKey } from "./threadIdentity.ts";
import type { CacheSnapshot } from "./clientSharedTypes.ts";

const card = (id: string, updatedAt: string, extra: Partial<ThreadCard> = {}) => ({ id, epoch: "e1", updatedAt, ...extra }) as unknown as ThreadCard;
const line = (seq: number, extra: Record<string, unknown> = {}) => ({ seq, type: "run.started", ...extra }) as unknown as LogLine;
const accepted = (seq: number, clientRequestId: string) => line(seq, { type: "input.accepted", clientRequestId });

describe("hydrateCachedState", () => {
  it("is empty without a cache", () => {
    const hydrated = hydrateCachedState(null, 8);
    expect(hydrated.state.cards).toEqual({});
    expect(hydrated.state.threads).toEqual({});
    expect(hydrated.acceptedIds.size).toBe(0);
    expect(hydrated.closedThreads).toEqual([]);
  });

  it("re-keys a remote card cached under its bare id, keeps already machine-keyed ones", () => {
    const machine = { nodeId: "n1", name: "Studio" };
    const cached: CacheSnapshot = {
      cards: { a: card("a", "1"), r: card("r", "2", { machine } as Partial<ThreadCard>), [threadKey("k", { nodeId: "n1" })]: card("k", "3", { machine } as Partial<ThreadCard>) },
      bots: {} as CacheSnapshot["bots"],
    };
    const { state } = hydrateCachedState(cached, 8);
    expect(Object.keys(state.cards).sort()).toEqual(["a", threadKey("k", machine), threadKey("r", machine)].sort());
    expect(state.bots).toBe(cached.bots);
  });

  it("rebuilds cached threads with their cursor, older-page flag and replay rule", () => {
    const cached: CacheSnapshot = {
      cards: { t1: card("t1", "1"), t2: card("t2", "2") },
      bots: {} as CacheSnapshot["bots"],
      lines: { t1: [line(1), line(2)], t2: [line(5), accepted(6, "c-1")], t3: [line(3)] },
      replayRules: { t2: 2 },
    };
    const { state, acceptedIds } = hydrateCachedState(cached, 8);
    expect(state.threads.t1).toMatchObject({ threadId: "t1", subId: null, hasOlder: false, cursor: { epoch: "e1", seq: 2 } });
    expect(state.threads.t1).not.toHaveProperty("replayRule");
    expect(state.threads.t2).toMatchObject({ hasOlder: true, cursor: { epoch: "e1", seq: 6 }, replayRule: 2 });
    // Lines without a card keep no cursor.
    expect(state.threads.t3).toMatchObject({ hasOlder: true, cursor: null });
    expect([...acceptedIds]).toEqual(["c-1"]);
  });

  it("gives a cached thread back the folded-turn digests saved with its lines (Perf-R6a)", () => {
    const digest = { turnIndex: 0, runId: "r1", fromSeq: 3, toSeq: 4, omittedItems: 2, omittedBytes: 10 };
    const cached: CacheSnapshot = {
      cards: { t1: card("t1", "1") },
      bots: {} as CacheSnapshot["bots"],
      lines: { t1: [line(2), line(5)] },
      foldedTurns: { t1: [digest] },
    };
    expect(hydrateCachedState(cached, 8).state.threads.t1?.foldedTurns).toEqual([digest]);
  });

  it("keeps the newest threads by card time and lists them oldest first as closed", () => {
    const cached: CacheSnapshot = {
      cards: { a: card("a", "2026-01-03"), b: card("b", "2026-01-01"), c: card("c", "2026-01-02") },
      bots: {} as CacheSnapshot["bots"],
      lines: { a: [line(1)], b: [line(1)], c: [line(1)], orphan: [line(1)] },
    };
    const hydrated = hydrateCachedState(cached, 2);
    // No card sorts first (""), then b < c < a: the two newest stay.
    expect(Object.keys(hydrated.state.threads).sort()).toEqual(["a", "c"]);
    expect(hydrated.closedThreads).toEqual(["c", "a"]);
  });

  it("still collects accepted ids from threads it drops", () => {
    const cached: CacheSnapshot = {
      cards: { a: card("a", "2"), b: card("b", "1") },
      bots: {} as CacheSnapshot["bots"],
      lines: { a: [accepted(1, "keep")], b: [accepted(1, "dropped")] },
    };
    const hydrated = hydrateCachedState(cached, 1);
    expect([...hydrated.acceptedIds].sort()).toEqual(["dropped", "keep"]);
    expect(Object.keys(hydrated.state.threads)).toEqual(["a"]);
  });
});


it("hydrates an older bot card from its last visible cached reply", () => {
  const cached: CacheSnapshot = {
    cards: { b: card("b", "3", { kind: "bot", latestAnswerExcerpt: "NO_REPLY" }) },
    bots: {},
    lines: { b: [
      line(1, { type: "user.notified", kind: "result", text: "Last result", at: "1" }),
      line(2, { type: "item.completed", item: {type: "assistant_message", phase: "commentary", text: "working"}, at: "2" }),
      line(3, { type: "user.notified", kind: "result", text: "`NO_REPLY`", at: "3" }),
    ] },
  };
  expect(hydrateCachedState(cached, 8).state.cards.b).toMatchObject({ latestAnswerExcerpt: "Last result", lastActivityAt: "1" });
});

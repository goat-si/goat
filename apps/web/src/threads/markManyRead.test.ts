// @vitest-environment jsdom
import { describe, expect, it } from "vitest";
import { markPriorityRead } from "@goat2/client/runtime/state/threadListPriority";
import type { ThreadCard } from "../host/wire.ts";
import type { UiState } from "../ui-state/uiState.ts";
import { markManyRead } from "./markManyRead.ts";
import { ReadVisits, type ReadPosition } from "./readState.ts";

const air = { nodeId: "air", name: "macbookair" };
const card = (id: string, machine?: typeof air) => ({ id, appliedSeq: 5, latestAnswerExcerpt: "a", unread: true, ...(machine ? { machine } : {}) }) as unknown as ThreadCard;
const gone = { code: "not_found", reason: "thread_not_found", message: "", retryable: false } as const;

function setup(cards: Record<string, ThreadCard>, answer: (id: string) => typeof gone | null) {
  let ui = { readPositions: { old: { seq: 1, excerpt: "" } }, firstSeenAnswers: { a: "x", far: "x" } } as unknown as UiState;
  const calls = { ui: 0, sent: [] as string[][] };
  const read = (ids: string[]) => markManyRead({
    ids, cards, visits: new ReadVisits<ReadPosition>(), ui: () => ui,
    setUi: (patch) => { calls.ui += 1; ui = { ...ui, ...patch(ui) }; },
    send: async (marks) => { calls.sent.push(marks.map((m) => m.threadId)); return marks.map((m) => answer(m.threadId)); },
  });
  return { read, calls, ui: () => ui };
}

describe("markManyRead", () => {
  it("marks many local threads with one send and two ui-state writes", async () => {
    const cards = Object.fromEntries(Array.from({ length: 300 }, (_, i) => ["t" + i, card("t" + i)]));
    const t = setup(cards, () => null);
    expect(await t.read(Object.keys(cards))).toEqual(Object.keys(cards).map(() => true));
    expect(t.calls.sent.map((ids) => ids.length)).toEqual([300]);
    expect(t.calls.ui).toBe(2);
    expect(Object.keys(t.ui().readPositions ?? {})).toHaveLength(301);
    expect(t.ui().hostReadState).toBe(true);
  });

  it("restores only the thread that failed", async () => {
    const t = setup({ a: card("a"), b: card("b") }, (id) => (id === "b" ? gone : null));
    expect(await t.read(["a", "b"])).toEqual([true, false]);
    expect(Object.keys(t.ui().readPositions ?? {}).sort()).toEqual(["a", "old"]);
    expect(t.ui().firstSeenAnswers).toEqual({ far: "x" });
  });

  it("leaves remote threads to the remote read sync and sends nothing for them", async () => {
    const t = setup({ far: card("far", air) }, () => null);
    expect(await t.read(["far", "missing"])).toEqual([true, true]);
    expect(t.calls.sent).toEqual([]);
    expect(t.ui().readPositions?.far?.seq).toBe(5);
    expect(t.ui().firstSeenAnswers).toEqual({ a: "x" });
  });

  it("Mark all as read visits every row at once and brings back only the failed one", async () => {
    const rows = ["a", "b", "c"].map((id) => ({ environmentId: "env", id }) as never);
    const visits: number[] = [];
    const restored: string[] = [];
    await markPriorityRead({
      plan: { markRead: rows, releaseKeys: [], restoreKeyByKey: new Map([["env:b", "env:parent"]]) },
      release: () => {}, restore: (key) => restored.push(key),
      visit: () => Promise.reject(new Error("one by one")),
      visitMany: async (threads) => { visits.push(threads.length); return [true, false, true]; },
    });
    expect(visits).toEqual([3]);
    expect(restored).toEqual(["env:parent"]);
  });
});

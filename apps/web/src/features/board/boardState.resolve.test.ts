import { describe, expect, it } from "vitest";
import type { BoardEvent, BoardMembership, BoardWsAction } from "@goat2/contracts-rs";
import type { BoardSource } from "./boardSource.ts";
import { BoardStore } from "./boardState.ts";

const boardId = "brd_owner", epoch = "ep";
const summary = { boardId, ownerThreadId: "owner", epoch, highWater: 3, retainedFromSeq: 1, activeMemberCount: 1, planRevision: 0, tombstoned: false, readOnly: false };
const membership = (memberId: string, active: boolean): BoardMembership => ({ memberId, threadKey: "t_" + memberId, origin: "implicit_child", membershipGeneration: 1, joinedAtSeq: 1, active, lastReadSeq: 0, trustPartition: "personal" });
const event = (seq: number, memberId: string, kind: BoardEvent["kind"], extra: Partial<BoardEvent> = {}): BoardEvent => ({ boardId, epoch, seq, eventId: "e" + seq, author: { kind: "member", memberId }, kind, text: "event " + seq, to: [], rootEventId: "e" + seq, hop: 0, membershipGeneration: 1, urgent: false, attachmentIds: [], provenance: { kind: "trusted" }, createdAt: "2026-01-01T00:00:00Z", ...extra });
const ok = (action: string, result: unknown) => ({ reqId: "r", ok: true, value: { boardAction: { action, result } } });
const flush = async () => { for (let i = 0; i < 40; i++) await Promise.resolve(); };

function fake(options: { resolve?: boolean; refuse?: string } = {}) {
  const calls: BoardWsAction[] = [];
  const events = [event(1, "gone", "blocked"), event(2, "gone", "done"), event(3, "live", "ask")];
  const source = {
    getSnapshot: () => ({ connection: "open" }),
    watchHostStatus: (cb: (status: { boardWsV2: boolean; boardResolve: boolean }) => void) => { cb({ boardWsV2: true, boardResolve: options.resolve ?? true }); return () => {}; },
    subscribeBoard: () => ({ answer: Promise.resolve({ reqId: "r", ok: true, value: { boardSubscription: { boardId, afterSeq: 3, summary } } }), close: () => {} }),
    boardAction: async (a: BoardWsAction) => {
      calls.push(a);
      if (a.action === "read") return ok("read", { boardId, epoch, events, highWater: 3, retainedFromSeq: 1, nextAfterSeq: 3, more: false });
      if (a.action === "members") return ok("members", { boardId, members: [membership("live", true), membership("gone", false)] });
      if (a.action === "plan_read") return ok("plan_read", { plan: { boardId, revision: 0, outcomes: [] } });
      if (a.action === "channel") return ok("channel", { boardId, channelsRevision: 0, channels: [] });
      if (a.action === "ack") {
        if (options.refuse) return { reqId: "r", ok: false, error: { code: "unavailable", reason: options.refuse, message: "", retryable: false } };
        return ok("ack", { receipt: { eventId: a.input.eventId, memberId: "owner", state: "resolved", updatedAt: "2026-12-18T00:00:00Z" } });
      }
      return { reqId: "r", ok: false, error: { code: "unavailable", reason: "io", message: "", retryable: false } };
    },
  } as unknown as BoardSource;
  return { source, calls };
}

async function started(f: ReturnType<typeof fake>) {
  const store = new BoardStore(f.source, boardId, { releaseGraceMs: 0 });
  const stop = store.subscribe(() => {});
  await flush();
  return { store, stop };
}

describe("BoardStore resolve", () => {
  it("loads departed members for names and leaves their stale items out of the count", async () => {
    const f = fake();
    const { store, stop } = await started(f);
    expect(f.calls).toContainEqual({ action: "members", input: { boardId, includeInactive: true } });
    const snapshot = store.getSnapshot();
    expect(snapshot.view.formerMembers.map(m => m.memberId)).toEqual(["gone"]);
    expect(snapshot.attention.map(item => [item.rootEventId, item.stale])).toEqual([["e1", true], ["e3", false]]);
    expect(snapshot.attentionCount).toBe(1);
    stop();
  });

  it("resolves with board ack, drops the item at once and clears only stale events on Clear all", async () => {
    const f = fake();
    const { store, stop } = await started(f);
    const stale = store.getSnapshot().attention.filter(item => item.stale);
    expect(await store.resolveItems(stale, "stale")).toBe(true);
    expect(f.calls.filter(a => a.action === "ack")).toEqual([{ action: "ack", input: { boardId, eventId: "e1", state: "resolved" } }]);
    const after = store.getSnapshot();
    expect(after.attention.map(item => item.rootEventId)).toEqual(["e3"]);
    expect(after.shownAttention.map(item => item.rootEventId)).toEqual(["e3"]);
    expect(after.resolve).toEqual({ pending: new Set(), error: null });
    stop();
  });

  it("keeps the item and reports the code when the host refuses, and offers nothing without the capability", async () => {
    const refused = fake({ refuse: "forbidden" });
    const { store, stop } = await started(refused);
    const items = store.getSnapshot().attention;
    expect(await store.resolveItems(items.slice(0, 1), "all")).toBe(false);
    expect(store.getSnapshot().attention).toHaveLength(2);
    expect(store.getSnapshot().resolve.error).toEqual({ rootEventIds: ["e1"], code: "forbidden" });
    stop();

    const old = fake({ resolve: false });
    const legacy = await started(old);
    expect(legacy.store.resolveLock()).toBe("unsupported");
    expect(await legacy.store.resolveItems(legacy.store.getSnapshot().attention, "all")).toBe(false);
    expect(old.calls.some(a => a.action === "ack")).toBe(false);
    legacy.stop();
  });
});

describe("BoardStore reconnect", () => {
  it("re-reads every unresolved item by seq after a reconnect and drops what was resolved meanwhile", async () => {
    let connection = "open"; let connectionCb = () => {};
    const many = Array.from({ length: 250 }, (_, i) => event(i + 1, "live", "ask"));
    const reads: unknown[] = [];
    const source = {
      getSnapshot: () => ({ connection }),
      subscribeConnection: (cb: () => void) => { connectionCb = cb; return () => {}; },
      watchHostStatus: (cb: (status: { boardWsV2: boolean; boardResolve: boolean }) => void) => { cb({ boardWsV2: true, boardResolve: true }); return () => {}; },
      subscribeBoard: () => ({ answer: Promise.resolve({ reqId: "r", ok: true, value: { boardSubscription: { boardId, afterSeq: 250, summary: { ...summary, highWater: 250 } } } }), close: () => {} }),
      boardAction: async (a: BoardWsAction) => {
        if (a.action === "read") {
          reads.push(a.input);
          if (a.input.seqs) {
            const resolvedReceipts = a.input.seqs.filter(seq => seq === 1 || seq === 240).map(seq => ({ eventId: "e" + seq, memberId: "owner", state: "resolved", updatedAt: "2026-12-18T00:00:00Z" }));
            return ok("read", { boardId, epoch, events: many.filter(e => a.input.seqs!.includes(e.seq)), highWater: 250, retainedFromSeq: 1, nextAfterSeq: 250, more: false, resolvedReceipts });
          }
          return ok("read", { boardId, epoch, events: a.input.afterSeq ? [] : many, highWater: 250, retainedFromSeq: 1, nextAfterSeq: 250, more: false });
        }
        if (a.action === "members") return ok("members", { boardId, members: [membership("live", true)] });
        if (a.action === "plan_read") return ok("plan_read", { plan: { boardId, revision: 0, outcomes: [] } });
        if (a.action === "channel") return ok("channel", { boardId, channelsRevision: 0, channels: [] });
        return { reqId: "r", ok: false, error: { code: "unavailable", reason: "io", message: "", retryable: false } };
      },
    } as unknown as BoardSource;
    const store = new BoardStore(source, boardId, { releaseGraceMs: 0 });
    const stop = store.subscribe(() => {});
    await flush();
    expect(store.getSnapshot().attentionCount).toBe(250);
    connection = "closed"; connectionCb(); connection = "open"; connectionCb();
    await flush();
    const batches = reads.filter((input): input is { seqs: number[] } => Array.isArray((input as { seqs?: unknown }).seqs));
    expect(batches.map(input => input.seqs.length)).toEqual([200, 50]);
    expect(store.getSnapshot().attentionCount).toBe(248);
    stop();
  });
});

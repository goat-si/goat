import { describe, expect, it } from "vitest";
import type { BoardEvent, BoardMembership, BoardUpdate, BoardWsAction } from "@goat2/contracts-rs";
import type { BoardSource } from "./boardSource.ts";
import { boardStoreFor, BoardStore } from "./boardState.ts";
const boardId = "brd_owner", epoch = "ep";
const summary = { boardId, ownerThreadId: "owner", epoch, highWater: 20, retainedFromSeq: 2, activeMemberCount: 1, planRevision: 1, tombstoned: false, readOnly: false };
const member: BoardMembership = { memberId: "m", threadKey: "t", origin: "explicit_join", membershipGeneration: 1, joinedAtSeq: 1, active: true, lastReadSeq: 0, trustPartition: "personal" };
const event = (seq: number): BoardEvent => ({ boardId, epoch, seq, eventId: `e${seq}`, author: { kind: "person" }, kind: "progress", text: `event ${seq}`, to: [], rootEventId: `e${seq}`, hop: 0, membershipGeneration: 1, urgent: false, attachmentIds: [], provenance: { kind: "trusted" }, createdAt: "2026-01-01T00:00:00Z" });
const ok = (action: string, result: unknown) => ({ reqId: "r", ok: true, value: { boardAction: { action, result } } });
const refusal = (reason: string) => ({ reqId: "r", ok: false, error: { code: "unavailable", reason, message: "", retryable: false, details: { code: reason, message: "", currentRevision: 3 } } });
const page = (events: BoardEvent[], more = false) => ({ boardId, epoch, events, highWater: 20, retainedFromSeq: 2, nextAfterSeq: events.at(-1)?.seq ?? 0, more });
const flush = async () => { for (let i = 0; i < 30; i++) await Promise.resolve(); };
function fake() {
  let connection = "open", currentSummary: typeof summary | null = summary, revision = 1;
  let connectionCb = () => {}; let updateCb: (u: BoardUpdate) => void = () => {};
  const calls: BoardWsAction[] = [], watches: unknown[] = [], subscriptions: unknown[] = [], reads: unknown[] = [];
  const source = {
    getSnapshot: () => ({ connection }),
    subscribeConnection: (cb: () => void) => { connectionCb = cb; return () => {}; },
    subscribeBoard: (_: string, cb: (u: BoardUpdate) => void, cursor?: unknown) => {
      updateCb = cb; watches.push(cursor);
      return { answer: Promise.resolve(subscriptions.shift() ?? { reqId: "r", ok: true, value: { boardSubscription: { boardId, afterSeq: 0, ...(currentSummary ? { summary: currentSummary } : {}) } } }), close: () => {} };
    },
    boardAction: async (a: BoardWsAction) => {
      calls.push(a);
      if (a.action === "read") return reads.shift() ?? ok("read", page([event(2)]));
      if (a.action === "members") return ok("members", { boardId, members: [member] });
      if (a.action === "plan_read") return ok("plan_read", { plan: { boardId, revision, outcomes: [] } });
      return refusal(a.action === "plan_update" ? "plan_conflict" : "io");
    },
  } as unknown as BoardSource;
  return { source, calls, watches, subscriptions, reads, update: (u: BoardUpdate) => updateCb(u), connect: (v: string) => { connection = v; connectionCb(); }, missing: () => { currentSummary = null; }, revision: (n: number) => { revision = n; } };
}
async function started(f: ReturnType<typeof fake>) { const store = new BoardStore(f.source, boardId, { releaseGraceMs: 0 }); const stop = store.subscribe(() => {}); await flush(); return { store, stop }; }
describe("BoardStore", () => {
  it("subscribes before the initial read, members and plan", async () => {
    const f = fake(); const store = new BoardStore(f.source, boardId, { releaseGraceMs: 0 }); const stop = store.subscribe(() => {});
    expect(f.watches).toEqual([undefined]); expect(f.calls).toEqual([]); await flush();
    expect(f.calls).toEqual([{ action: "read", input: { boardId, limit: 50 } }, { action: "members", input: { boardId, includeInactive: false } }, { action: "plan_read", input: { boardId } }]);
    expect(store.getSnapshot().view.status).toBe("ready"); stop();
  });
  it("loads after a missing board receives a summary", async () => {
    const f = fake(); f.missing(); const { store, stop } = await started(f);
    expect(store.getSnapshot().view.status).toBe("missing"); expect(f.calls).toHaveLength(0);
    f.update({ type: "summary", summary }); await flush(); expect(store.getSnapshot().view.events.map(e => e.seq)).toEqual([2]); stop();
  });
  it("reconnects with a cursor and catches up pages without duplicates", async () => {
    const f = fake(); const { store, stop } = await started(f); f.update({ type: "event", event: event(3) });
    f.reads.push(ok("read", page([event(3), event(4)], true)), ok("read", page([event(5)]))); f.connect("closed"); f.connect("open"); await flush();
    expect(f.watches[1]).toEqual({ afterSeq: 3, epoch });
    expect(f.calls.filter(a => a.action === "read").slice(1)).toEqual([{ action: "read", input: { boardId, afterSeq: 3, epoch, limit: 200 } }, { action: "read", input: { boardId, afterSeq: 4, epoch, limit: 200 } }]);
    expect(store.getSnapshot().view.events.map(e => e.seq)).toEqual([2, 3, 4, 5]); stop();
  });
  it.each(["update", "cursor_expired", "epoch_mismatch"])("starts over after %s", async cause => {
    const f = fake(); const { store, stop } = await started(f); f.update({ type: "event", event: event(3) }); f.reads.push(ok("read", page([event(8)])));
    if (cause === "update") f.update({ type: "resync", boardId, error: { code: "epoch_mismatch", message: "" } });
    else { if (cause === "cursor_expired") f.subscriptions.push(refusal(cause)); else f.reads.unshift(refusal(cause)); f.connect("closed"); f.connect("open"); }
    await flush(); expect(f.watches.at(-1)).toBeUndefined(); expect(store.getSnapshot().view.events.map(e => e.seq)).toEqual([8]);
    expect(f.calls.filter(a => a.action === "read").at(-1)).toEqual({ action: "read", input: { boardId, limit: 50 } }); stop();
  });
  it("retries failed steer with the same key, resets on edit and respects locks", async () => {
    const f = fake(); const { store, stop } = await started(f); store.setDraft("m", " hello "); await store.sendSteer(member); await store.sendSteer(member);
    const posts = f.calls.filter(a => a.action === "post"); expect(posts).toHaveLength(2);
    if (posts[0]?.action !== "post" || posts[1]?.action !== "post") throw new Error("missing posts");
    expect(posts[0].input).toMatchObject({ boardId, kind: "instruction", text: "hello", to: ["m"], broadcast: false }); expect(posts[0].input.clientRequestId).toBeTruthy(); expect(posts[1].input.clientRequestId).toBe(posts[0].input.clientRequestId);
    store.setDraft("m", "changed"); await store.sendSteer(member); const third = f.calls.filter(a => a.action === "post")[2]; expect(third?.action === "post" && third.input.clientRequestId).not.toBe(posts[0].input.clientRequestId);
    store.setHeld(true); await store.sendSteer(member); store.setHeld(false); f.connect("closed"); await store.sendSteer(member); f.connect("open"); await flush(); await store.sendSteer({ ...member, active: false });
    f.update({ type: "summary", summary: { ...summary, readOnly: true } }); await store.sendSteer(member); expect(f.calls.filter(a => a.action === "post")).toHaveLength(3); expect(store.draftFor("m").text).toBe("changed"); stop();
  });
  it("preserves the plan draft and retries the current revision after conflict", async () => {
    const f = fake(); const { store, stop } = await started(f); store.beginPlanEdit(); store.updatePlanDraft(d => ({ ...d, goal: { title: "Draft", line: "" } })); f.revision(3);
    expect(await store.savePlan()).toBe(false); expect(store.getSnapshot().plan).toMatchObject({ conflict: true, draft: { baseRevision: 3, goal: { title: "Draft" } } });
    expect(await store.savePlan()).toBe(false);
    expect(await store.savePlan(2)).toBe(false);
    expect(f.calls.filter(a => a.action === "plan_update")).toHaveLength(1);
    await store.savePlan(3); expect(f.calls.filter(a => a.action === "plan_update").map(a => a.action === "plan_update" && a.input.expectedRevision)).toEqual([1, 3]); stop();
  });
  it("looks up only exact retained sequences", async () => {
    const f = fake(); const { store, stop } = await started(f); const before = f.calls.length;
    expect(await store.lookupSeq(2)).toMatchObject({ state: "found" }); expect(await store.lookupSeq(1)).toEqual({ state: "unavailable" }); expect(f.calls).toHaveLength(before);
    f.reads.push(ok("read", page([event(6)]))); expect(await store.lookupSeq(5)).toEqual({ state: "unavailable" }); expect(f.calls.at(-1)).toEqual({ action: "read", input: { boardId, afterSeq: 4, epoch, limit: 1 } });
    f.update({ type: "summary", summary: { ...summary, tombstoned: true } }); const count = f.calls.length; expect(await store.lookupSeq(7)).toEqual({ state: "unavailable" }); expect(f.calls).toHaveLength(count); stop();
  });
});

it("opts in on host status, reads archives, and updates membership on live activity", async () => {
  const f = fake();
  const channels = [{ name: "old", archived: true, createdAt: "2026-01-01", subscribers: [] }];
  let done = false;
  const original = f.source.boardAction;
  Object.assign(f.source, {
    watchHostStatus: (cb: (status: { boardWsV2: boolean }) => void) => { cb({ boardWsV2: true }); return () => {}; },
    boardAction: async (a: BoardWsAction) => {
      if (a.action === "channel") {
        expect(a.input).toEqual({ boardId, op: "list", includeArchived: true });
        return ok("channel", { channels, channelsRevision: 2 });
      }
      if (a.action === "members") return ok("members", { members: [{ ...member, status: done ? "done" : "waiting" }], channels: [] });
      return original(a);
    },
  });
  const { store, stop } = await started(f);
  expect(f.watches).toEqual([{ v2: true }]);
  expect(store.getSnapshot().view.channels).toEqual(channels);
  done = true;
  f.update({ type: "event", event: { ...event(3), author: { kind: "member", memberId: "m" }, kind: "done" } });
  await flush();
  expect(store.getSnapshot().view.members[0]?.status).toBe("done");
  expect(store.getSnapshot().view.channels).toEqual(channels);
  const assigned = { id: "a", text: "Before", channel: "old", members: ["m"] };
  f.update({ type: "plan", plan: { boardId, revision: 2, outcomes: [assigned] } });
  store.beginPlanEdit();
  store.updatePlanDraft(draft => ({ ...draft, outcomes: [{ id: "a", text: "After" }] }));
  await store.savePlan();
  expect(f.calls.find(call => call.action === "plan_update")).toMatchObject({
    input: { expectedRevision: 2, outcomes: [{ ...assigned, text: "After" }] },
  });
  stop();
});

it("extends the window only on a sequence click, leaving the resume cursor untouched", async () => {
  const f = fake();
  f.reads.push(ok("read", page([event(20)])), ok("read", page([{ ...event(5), channel: "release" }])));
  const { store, stop } = await started(f);
  await store.lookupSeq(5);
  expect(store.getSnapshot().view.events.map(row => row.seq)).toEqual([20]);
  expect(await store.revealSeq(5)).toBe(true);
  expect(store.getSnapshot().view.events.map(row => row.seq)).toEqual([5, 20]);
  f.connect("closed");
  f.connect("open");
  expect(f.watches.at(-1)).toEqual({ epoch, afterSeq: 20 });
  stop();
});

it("resumes a retained remote board only when the reconnected host advertises forwarding", async () => {
  const f = fake();
  let status!: (value: { boardWs: boolean; remoteBoard?: boolean } | null) => void;
  const ready = { boardWs: true, remoteBoard: true };
  const store = boardStoreFor({
    ...f.source, watchHostStatus: cb => { status = cb; cb(ready); return () => {}; },
  }, { boardId, machine: { nodeId: "peer", name: "Studio" } }, { releaseGraceMs: 0 });
  const stop = store.subscribe(() => {});
  await flush();
  expect(f.watches).toHaveLength(1);
  status(null);
  status({ boardWs: true });
  expect(f.watches).toHaveLength(1);
  status(ready);
  expect(f.watches[1]).toEqual({ afterSeq: 2, epoch });
  stop();
});

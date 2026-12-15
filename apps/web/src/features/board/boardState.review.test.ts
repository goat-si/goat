// Review round 1 regressions for the board store (Cycle 06): a post answered during a reconnect catch-up must not move
// the catch-up cursor past pages not read yet, and edits typed while a plan save is in flight must survive its success.
import { describe, expect, it } from "vitest";
import type { BoardEvent, BoardSummary } from "@goat2/contracts-rs";
import type { BoardSource } from "./boardSource.ts";
import { BoardStore } from "./boardState.ts";

const boardId = "brd_owner";
const summary: BoardSummary = { boardId, ownerThreadId: "owner", epoch: "ep", highWater: 10, retainedFromSeq: 1, activeMemberCount: 2, planRevision: 1, tombstoned: false, readOnly: false };
const member = { memberId: "m1", threadKey: "t-worker", origin: "implicit_child" as const, membershipGeneration: 1, joinedAtSeq: 1, active: true, lastReadSeq: 0, trustPartition: "personal" as const };

const event = (seq: number): BoardEvent => ({
  boardId, epoch: "ep", seq, eventId: "e" + seq, author: { kind: "member", memberId: "m1" }, kind: "progress", text: "event " + seq,
  to: [], rootEventId: "e" + seq, hop: 0, membershipGeneration: 1, urgent: false, attachmentIds: [], provenance: { kind: "trusted" }, createdAt: "2026-12-15T00:00:00Z",
});
const range = (from: number, to: number) => Array.from({ length: to - from + 1 }, (_, i) => event(from + i));
const ok = (boardAction: unknown) => ({ reqId: "r", ok: true, value: { boardAction } });
const flush = async () => { for (let i = 0; i < 30; i += 1) await Promise.resolve(); };

type Pending = { readonly action: { action: string; input?: Record<string, unknown> }; readonly resolve: (answer: unknown) => void };

/** A source whose board actions stay pending until the test answers them, so replies can be reordered. */
function manualSource() {
  let connection = "open";
  const connectionListeners = new Set<() => void>();
  const pending: Pending[] = [];
  const subscribes: unknown[] = [];
  const source = {
    getSnapshot: () => ({ connection }),
    subscribeConnection: (cb: () => void) => { connectionListeners.add(cb); return () => connectionListeners.delete(cb); },
    subscribeBoard: (_id: string, _onUpdate: unknown, cursor?: unknown) => {
      subscribes.push(cursor);
      return { answer: Promise.resolve({ reqId: "s", ok: true, value: { boardSubscription: { boardId, summary, afterSeq: 10 } } }), close: () => {} };
    },
    boardAction: (action: Pending["action"]) => new Promise((resolve) => pending.push({ action, resolve })),
  };
  const take = (name: string) => {
    const at = pending.findIndex((p) => p.action.action === name);
    if (at === -1) throw new Error("no pending " + name);
    const [found] = pending.splice(at, 1);
    if (!found) throw new Error("no pending " + name);
    return found;
  };
  const setConnection = (next: string) => { connection = next; for (const cb of connectionListeners) cb(); };
  return { source: source as unknown as BoardSource, pending, subscribes, take, setConnection };
}

async function readyStore(fake: ReturnType<typeof manualSource>) {
  const store = new BoardStore(fake.source, boardId, { releaseGraceMs: 0 });
  const stop = store.subscribe(() => {});
  await flush();
  fake.take("read").resolve(ok({ action: "read", result: { boardId, epoch: "ep", events: range(1, 10), highWater: 10, retainedFromSeq: 1, nextAfterSeq: 10, more: false } }));
  fake.take("members").resolve(ok({ action: "members", result: { boardId, members: [member] } }));
  fake.take("plan_read").resolve(ok({ action: "plan_read", result: { plan: { boardId, revision: 1, goal: { title: "Goal", line: "" }, outcomes: [] } } }));
  await flush();
  return { store, stop };
}

describe("board store review round 1", () => {
  it("keeps its own catch-up cursor when a post answer arrives between catch-up pages", async () => {
    const fake = manualSource();
    const { store, stop } = await readyStore(fake);
    expect(store.getSnapshot().view.lastSeq).toBe(10);

    fake.setConnection("closed");
    fake.setConnection("open");
    await flush();
    const firstPage = fake.take("read");
    expect(firstPage.action.input).toMatchObject({ afterSeq: 10, epoch: "ep", limit: 200 });

    // While the first catch-up page is in flight, a Quick steer post is answered with a much newer seq.
    store.setDraft("m1", "keep going");
    const sent = store.sendSteer(member);
    await flush();
    fake.take("post").resolve(ok({ action: "post", result: { event: event(501), replayed: false } }));
    await sent;

    firstPage.resolve(ok({ action: "read", result: { boardId, epoch: "ep", events: range(11, 210), highWater: 501, retainedFromSeq: 1, nextAfterSeq: 210, more: true } }));
    await flush();
    const secondPage = fake.take("read");
    expect(secondPage.action.input).toMatchObject({ afterSeq: 210, epoch: "ep", limit: 200 });
    stop();
  });

  it("resumes from what it has read, not from a post's seq, after a second disconnect during catch-up", async () => {
    const fake = manualSource();
    const { store, stop } = await readyStore(fake);
    fake.setConnection("closed");
    fake.setConnection("open");
    await flush();
    const firstPage = fake.take("read");
    expect(firstPage.action.input).toMatchObject({ afterSeq: 10 });

    store.setDraft("m1", "keep going");
    const sent = store.sendSteer(member);
    await flush();
    fake.take("post").resolve(ok({ action: "post", result: { event: event(501), replayed: false } }));
    await sent;
    expect(store.getSnapshot().view.lastSeq).toBe(501);

    // The connection drops again before the catch-up page answered: the resume cursor is still 10.
    fake.setConnection("closed");
    fake.setConnection("open");
    await flush();
    expect(fake.subscribes.at(-1)).toMatchObject({ afterSeq: 10, epoch: "ep" });
    expect(fake.take("read").action.input).toMatchObject({ afterSeq: 10, epoch: "ep", limit: 200 });

    // Stopped and watched again before catch-up finished: still 10.
    stop();
    const again = store.subscribe(() => {});
    await flush();
    expect(fake.subscribes.at(-1)).toMatchObject({ afterSeq: 10, epoch: "ep" });
    again();
  });

  it("keeps plan edits typed while a save is in flight", async () => {
    const fake = manualSource();
    const { store, stop } = await readyStore(fake);
    store.beginPlanEdit();
    store.updatePlanDraft((draft) => ({ ...draft, outcomes: [{ id: "out_1", text: "First" }] }));
    const saving = store.savePlan();
    await flush();
    const update = fake.take("plan_update");
    expect(update.action.input).toMatchObject({ expectedRevision: 1, outcomes: [{ id: "out_1", text: "First" }] });

    // The person keeps typing before the answer comes back.
    store.updatePlanDraft((draft) => ({ ...draft, outcomes: [...draft.outcomes, { id: "out_2", text: "Second" }] }));
    update.resolve(ok({ action: "plan_update", result: { plan: { boardId, revision: 2, goal: { title: "Goal", line: "" }, outcomes: [{ id: "out_1", text: "First" }] } } }));
    await saving;

    const plan = store.getSnapshot().plan;
    expect(plan.draft?.outcomes.map((o) => o.text)).toEqual(["First", "Second"]);
    expect(plan.draft?.baseRevision).toBe(2);
    expect(store.getSnapshot().view.plan?.revision).toBe(2);
    stop();
  });

  it("notices a disconnect that happened while nobody watched the board", async () => {
    const fake = manualSource();
    const { store, stop } = await readyStore(fake);
    stop();
    fake.setConnection("closed");
    const again = store.subscribe(() => {});
    expect(store.getSnapshot().online).toBe(false);
    const before = fake.subscribes.length;
    fake.setConnection("open");
    await flush();
    expect(fake.subscribes.length).toBeGreaterThan(before);
    again();
  });
});


it("never adopts a conflict revision without reading the competing plan", async () => {
  const fake = manualSource();
  const { store, stop } = await readyStore(fake);
  store.beginPlanEdit();
  const saving = store.savePlan();
  fake.take("plan_update").resolve({ ok: false, error: { reason: "plan_conflict", details: { code: "plan_conflict", currentRevision: 2 } } });
  await flush();
  fake.take("plan_read").resolve({ ok: false, error: { reason: "io" } });
  expect(await saving).toBe(false);
  expect(store.getSnapshot().plan).toMatchObject({ draft: { baseRevision: 1 }, error: "io" });
  stop();
});

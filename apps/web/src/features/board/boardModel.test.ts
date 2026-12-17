import { describe, expect, it } from "vitest";
import type { BoardDeliveryState, BoardEvent, BoardMembership } from "@goat2/contracts-rs";
import { actionableAttention, applyRead, applyUpdate, attentionItems, deliveryOf, emptyBoardView, firstNewSeq, groupEvents, mergeEvents, splitSeqRefs } from "./boardModel.ts";

const event = (seq: number, extra: Partial<BoardEvent> = {}): BoardEvent => ({ boardId: "brd_a", epoch: "ep1", seq, eventId: `e${seq}`, author: { kind: "person" }, kind: "progress", text: `event ${seq}`, to: [], rootEventId: `e${seq}`, hop: 0, membershipGeneration: 1, urgent: false, attachmentIds: [], provenance: { kind: "trusted" }, createdAt: "2026-01-01T00:00:00Z", ...extra });
const member: BoardMembership = { memberId: "m", threadKey: "t", origin: "explicit_join", membershipGeneration: 1, joinedAtSeq: 1, active: true, lastReadSeq: 0, trustPartition: "personal" };

describe("board model", () => {
  it("merges in sequence order, deduplicates and filters epochs", () => {
    const first = [event(2)];
    expect(mergeEvents(first, [event(2), event(3, { epoch: "ep2" }), event(1)], "ep1").map(e => e.seq)).toEqual([1, 2]);
    expect(mergeEvents(first, [event(2)], "ep1")).toBe(first);
  });
  it("applies events, membership, monotonic receipts and plan revisions", () => {
    let view = emptyBoardView("brd_a");
    view = applyUpdate(view, { type: "event", event: event(1, { kind: "system", system: { type: "member_joined", membership: member } }) }).view;
    expect(view.members).toEqual([member]);
    view = applyUpdate(view, { type: "member", membership: { ...member, active: false } }).view;
    expect(view.members).toEqual([]);
    view = applyUpdate(view, { type: "event", event: event(2, { kind: "system", system: { type: "member_left", memberId: "m", membershipGeneration: 1 } }) }).view;
    const receipt = { eventId: "e1", memberId: "m", state: "read" as const, updatedAt: "2026-01-01T00:00:00Z" };
    view = applyUpdate(view, { type: "receipt", boardId: "brd_a", receipt }).view;
    view = applyUpdate(view, { type: "receipt", boardId: "brd_a", receipt: { ...receipt, state: "queued" } }).view;
    expect(deliveryOf(view, event(1))).toBe("read");
    view = applyUpdate(view, { type: "plan", plan: { boardId: "brd_a", revision: 3, outcomes: [] } }).view;
    view = applyUpdate(view, { type: "plan", plan: { boardId: "brd_a", revision: 2, outcomes: [] } }).view;
    expect(view.plan?.revision).toBe(3);
    expect(applyUpdate(view, { type: "summary", summary: { boardId: "brd_a", ownerThreadId: "a", epoch: "ep2", highWater: 0, retainedFromSeq: 1, activeMemberCount: 0, planRevision: 0, tombstoned: false, readOnly: false } }).resync).toBe(true);
    expect(applyUpdate(view, { type: "resync", boardId: "brd_a", error: { code: "epoch_mismatch", message: "" } }).resync).toBe(true);
  });
  it("groups attention by root and settles only on resolved receipt or settling reply", () => {
    const events = [event(1, { kind: "ask" }), event(2, { kind: "blocked", rootEventId: "e1" }), event(3, { kind: "emergency" }), event(4, { urgent: true }), event(5, { kind: "ask" })];
    const attentionEvents = events.map(e => ({ ...e, author: { kind: "member" as const, memberId: "m" } }));
    const receipts = new Map<string, Map<string, BoardDeliveryState>>([["e1", new Map([["m", "read"]])], ["e5", new Map([["m", "resolved"]])]]);
    expect(attentionItems({ events: attentionEvents, receipts }).map(x => [x.rootEventId, x.reason, x.count])).toEqual([["e3", "emergency", 1], ["e1", "blocked", 2], ["e4", "urgent", 1]]);
    for (const kind of ["answer", "done", "decision_ref"] as const) {
      expect(attentionItems({ events: [...attentionEvents, event(6, { kind, replyTo: "e1" })], receipts }).find(x => x.rootEventId === "e1")?.count).toBe(1);
    }
  });
  it("groups by author and time, respecting the frozen divider", () => {
    const events = [event(1), event(2), event(3), event(4, { author: { kind: "system" } }), event(5, { author: { kind: "system" }, createdAt: "2026-01-01T00:08:00Z" })];
    expect(groupEvents(events, 2).map(g => g.events.map(e => e.seq))).toEqual([[1, 2], [3], [4], [5]]);
    expect(firstNewSeq(events, 2)).toBe(3);
    expect(firstNewSeq(events, null)).toBeNull();
    expect(deliveryOf({ receipts: new Map() }, events[0]!)).toBe("posted");
  });
  it("parses only standalone sequence references", () => {
    expect(splitSeqRefs("see #3 and #12, not a#4")).toEqual(["see ", 3, " and ", 12, ", not a#4"]);
  });
});

it("ignores duplicate, regressive and foreign channel updates", () => {
  const update = { type: "channels" as const, boardId: "brd_a", revision: 3, channels: [{ name: "release", archived: false, subscribers: [], createdAt: "2026-12-01" }] };
  const { view } = applyUpdate(emptyBoardView("brd_a"), update);
  expect(view.channels).toEqual(update.channels);
  expect(view.channelsRevision).toBe(3);
  for (const revision of [2, 3]) expect(applyUpdate(view, { ...update, revision, channels: [] }).view).toBe(view);
  expect(applyUpdate(view, { ...update, revision: 4, boardId: "other" }).view).toBe(view);
});

describe("Needs-you resolution and stale items", () => {
  const worker = (memberId: string, active = true): BoardMembership => ({ ...member, memberId, threadKey: "t_" + memberId, active });
  const by = (memberId: string, seq: number, extra: Partial<BoardEvent> = {}) => event(seq, { author: { kind: "member", memberId }, ...extra });

  it("rehydrates resolutions a read carries so a reload never asks again", () => {
    const view = applyRead({ ...emptyBoardView("brd_a"), epoch: "ep1" }, {
      boardId: "brd_a", epoch: "ep1", events: [by("w", 1, { kind: "blocked" })], highWater: 1, retainedFromSeq: 1, nextAfterSeq: 1, more: false,
      resolvedReceipts: [{ eventId: "e1", memberId: "owner", state: "resolved", updatedAt: "2026-12-18T00:00:00Z" }],
    });
    expect(attentionItems(view)).toEqual([]);
  });

  it("marks items stale per event: a departed author or a later done, never an emergency or an unknown author", () => {
    const events = [
      by("gone", 1, { kind: "blocked" }),
      by("done", 2, { kind: "ask" }),
      by("done", 3, { kind: "done" }),
      by("gone", 4, { kind: "emergency" }),
      by("live", 5, { kind: "ask" }),
      by("stranger", 6, { kind: "ask" }),
    ];
    const items = attentionItems({ events, receipts: new Map(), members: [worker("done"), worker("live")], formerMembers: [worker("gone", false)] });
    const stale = Object.fromEntries(items.map(item => [item.rootEventId, item.stale]));
    expect(stale).toEqual({ e1: true, e2: true, e4: false, e5: false, e6: false });
    expect(actionableAttention(items).map(item => item.rootEventId)).toEqual(["e4", "e6", "e5"]);
  });

  it("keeps a conversation live while any of its events is live, and lists only stale ids for Clear all", () => {
    const events = [by("gone", 1, { kind: "blocked" }), by("live", 2, { kind: "ask", rootEventId: "e1" })];
    const [item] = attentionItems({ events, receipts: new Map(), members: [worker("live")], formerMembers: [worker("gone", false)] });
    expect(item?.stale).toBe(false);
    expect(item?.eventIds).toEqual(["e1", "e2"]);
    expect(item?.staleEventIds).toEqual(["e1"]);
  });

  it("moves a member that left to the former members so its posts keep a name", () => {
    let view = emptyBoardView("brd_a");
    view = applyUpdate(view, { type: "event", event: event(1, { kind: "system", system: { type: "member_joined", membership: member } }) }).view;
    view = applyUpdate(view, { type: "event", event: event(2, { kind: "system", system: { type: "member_left", memberId: "m", membershipGeneration: 1 } }) }).view;
    expect(view.members).toEqual([]);
    expect(view.formerMembers).toEqual([{ ...member, active: false }]);
    view = applyUpdate(view, { type: "member", membership: member }).view;
    expect(view.formerMembers).toEqual([]);
  });
});

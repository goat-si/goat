import { describe, expect, it } from "vite-plus/test";
import {
  mobileChannelTabs, mobileChannelForJump, mobileMemberStatus,
  boardReadOnly,
  boardSplit,
  memberDisplay,
  memberLabel,
  mobileAttention,
  actionableAttentionCount,
  seqLabel,
  visibleOutcomes,
} from "./boardPresentation";
import type { BoardPatch, BoardSummaryView } from "../../connection/board-core";

describe("mobile board presentation", () => {
  it("splits at the requested width and retains sorted outcome order", () => {
    expect(boardSplit(699)).toBe(false);
    expect(boardSplit(700)).toBe(true);
    const outcomes = [1, 2, 3, 4].map((index) => ({
      id: String(index),
      text: String(index),
      index,
    }));
    expect(visibleOutcomes(outcomes, false).map((item) => item.id)).toEqual(["1", "2", "3"]);
    expect(visibleOutcomes(outcomes, true)).toEqual(outcomes);
  });
  it("treats tombstones as read-only and formats fallback labels", () => {
    expect(boardReadOnly({ readOnly: false, tombstoned: true } as BoardSummaryView)).toBe(true);
    expect(boardReadOnly({ readOnly: false, tombstoned: false } as BoardSummaryView)).toBe(false);
    expect(memberDisplay("123456789012345")).toBe("123456789012");
    expect(seqLabel(42)).toBe("#42");
  });
});

it("orders the projected channels, handles main and exits the filter for a cross-channel link", () => {
  const patch = {
    summary: { attentionCount: 0 }, attention: [],
    channels: [{ name: "bugs", createdAt: "2026-12-02" }, { name: "release", createdAt: "2026-12-01" }],
    events: [{ seq: 1 }, { seq: 2, channel: "release" }],
  } as unknown as BoardPatch;
  expect(mobileChannelTabs(patch).map(tab => tab.name)).toEqual(["all", "main", "release", "bugs"]);
  expect(mobileChannelTabs(patch)[1]?.eventCount).toBe(1);
  expect(mobileChannelForJump(patch, "main", 1)).toBe("main");
  expect(mobileChannelForJump(patch, "main", 2)).toBe("all");
  expect(mobileMemberStatus({ muted: true, status: "done" } as BoardPatch["members"][number])).toBe("done");
});

describe("Needs-you items on the phone", () => {
  const member = (memberId: string, active: boolean, alias?: string) => ({ memberId, threadKey: "thr_" + memberId.padEnd(16, "0"), origin: "implicit_child" as const, membershipGeneration: 1, joinedAtSeq: 1, active, lastReadSeq: 0, trustPartition: "personal" as const, ...(alias ? { alias } : {}) });
  const entry = (seq: number, memberId: string, kind: "ask" | "blocked" | "emergency" = "blocked") => ({ eventId: "e" + seq, seq, kind, author: { type: "member" as const, memberId } });
  const group = (root: number, ...entries: ReturnType<typeof entry>[]) => ({ rootEventId: "e" + root, highest: entries[0]!.kind, firstSeq: root, latestSeq: entries.at(-1)!.seq, entries });
  const done = (seq: number, memberId: string) => ({ seq, eventId: "e" + seq, kind: "done", author: { type: "member", memberId } });

  it("judges each event like the web board: departed or later done is stale, emergencies and unknown authors stay", () => {
    const patch = {
      members: [member("gone", false), member("live", true), member("fin", true)],
      events: [done(9, "fin")],
      attention: [group(1, entry(1, "gone")), group(2, entry(2, "fin", "ask")), group(3, entry(3, "gone", "emergency")), group(4, entry(4, "stranger")), group(5, entry(5, "gone"), entry(6, "live", "ask"))],
    } as unknown as Parameters<typeof mobileAttention>[0];
    const items = mobileAttention(patch);
    expect(items.map(item => [item.item.rootEventId, item.stale, item.presence])).toEqual([
      ["e1", true, "departed"], ["e2", true, "active"], ["e3", false, "departed"], ["e4", false, "unknown"], ["e5", false, "active"],
    ]);
    expect(items[4]!.staleEventIds).toEqual(["e5"]);
    expect(items[4]!.eventIds).toEqual(["e5", "e6"]);
    expect(actionableAttentionCount(patch)).toBe(3);
  });

  it("names a departed member by title, then alias, then a short id", () => {
    const gone = member("gone", false, "release");
    expect(memberLabel(gone, gone.memberId, "Release lane")).toBe("Release lane");
    expect(memberLabel(gone, gone.memberId)).toBe("@release");
    expect(memberLabel(undefined, "bmb_e4c06824c9b146eb8fef53cfc8ea1f2a")).toBe("bmb_e4c0\u20261f2a");
  });
});

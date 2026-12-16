import { describe, expect, it } from "vitest";
import type { BoardEvent, BoardMembership, ThreadCard } from "@goat2/contracts-rs";
import type { ShownAttention } from "../features/board/index.ts";
import {
  formatMemberFallback,
  partitionAttentionItems,
  resolveMemberCard,
  resolveMemberLabel,
  sortBoardMembers,
  splitOutcomeTag,
} from "./boardPresentation.ts";

const makeEvent = (seq: number, memberId: string): BoardEvent => ({
  boardId: "brd_a",
  epoch: "ep",
  seq,
  eventId: `e${seq}`,
  author: { kind: "member", memberId },
  kind: "blocked",
  text: `blocked ${seq}`,
  to: [],
  rootEventId: `e${seq}`,
  hop: 0,
  membershipGeneration: 1,
  urgent: false,
  attachmentIds: [],
  provenance: { kind: "trusted" },
  createdAt: "2026-12-16T08:00:00Z",
});

const makeItem = (seq: number, memberId: string): ShownAttention => ({
  rootEventId: `e${seq}`,
  reason: "blocked",
  event: makeEvent(seq, memberId),
  count: 1,
  held: false,
});

const makeMember = (
  memberId: string,
  threadKey: string,
  origin: BoardMembership["origin"] = "explicit_join",
): BoardMembership => ({
  memberId,
  threadKey,
  origin,
  membershipGeneration: 1,
  joinedAtSeq: 1,
  active: true,
  lastReadSeq: 0,
  trustPartition: "personal",
});

describe("boardPresentation", () => {
  it("compacts raw 36-char thread ids while keeping short readable ids intact", () => {
    expect(formatMemberFallback("thr_04b140785ffd0b0d1d4732d02f274a64")).toBe("thr_04b1\u20264a64");
    expect(formatMemberFallback("child")).toBe("child");
    expect(formatMemberFallback("lane-a")).toBe("lane-a");
  });

  it("resolves cards by direct key and by scoped card.id", () => {
    const remoteCard = { id: "thr_04b140785ffd0b0d1d4732d02f274a64", title: "OpenCodex Release" } as ThreadCard;
    const cards = { "lidge:thr_04b140785ffd0b0d1d4732d02f274a64": remoteCard };
    expect(resolveMemberCard(cards, "thr_04b140785ffd0b0d1d4732d02f274a64")).toBe(remoteCard);
    expect(resolveMemberLabel(cards, { threadKey: "thr_04b140785ffd0b0d1d4732d02f274a64" })).toEqual({
      label: "OpenCodex Release",
      rawTitle: undefined,
      isFallbackId: false,
    });
    expect(resolveMemberLabel({}, { threadKey: "thr_04b140785ffd0b0d1d4732d02f274a64" })).toEqual({
      label: "thr_04b1\u20264a64",
      rawTitle: "thr_04b140785ffd0b0d1d4732d02f274a64",
      isFallbackId: true,
    });
  });

  it("splits leading outcome status tags cleanly", () => {
    expect(splitOutcomeTag("[완료·머지] PR #6136 — Codex shim fallback")).toEqual({
      tag: "완료·머지",
      body: "PR #6136 — Codex shim fallback",
    });
    expect(splitOutcomeTag("Outcome without tag")).toEqual({
      tag: null,
      body: "Outcome without tag",
    });
  });

  it("folds repeated attention items per author and caps primary rows", () => {
    const items = [
      makeItem(83, "m1"),
      makeItem(82, "m1"),
      makeItem(64, "m2"),
      makeItem(60, "m1"),
      makeItem(35, "m3"),
      makeItem(24, "m4"),
    ];
    const part = partitionAttentionItems(items, 3);
    expect(part.primary.map((item) => item.event.seq)).toEqual([83, 64, 35]);
    expect(part.overflow.map((item) => item.event.seq)).toEqual([24, 82, 60]);
    expect(part.extraByRoot.get("e83")).toBe(2);
    expect(part.extraByRoot.get("e64")).toBeUndefined();
  });

  it("sorts working members first, then owner, then idle in arrival order", () => {
    const mIdle = makeMember("m1", "t1");
    const mOwner = makeMember("m2", "t2", "owner");
    const mWork = makeMember("m3", "t3");
    const mIdle2 = makeMember("m4", "t4");
    const cards = {
      t3: { id: "t3", title: "Worker", activeRunId: "run_1" } as ThreadCard,
    };
    expect(sortBoardMembers([mIdle, mOwner, mWork, mIdle2], cards).map((m) => m.memberId)).toEqual([
      "m3",
      "m2",
      "m1",
      "m4",
    ]);
  });
});

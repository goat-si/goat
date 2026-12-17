import { describe, expect, it } from "vite-plus/test";
import {
  mobileChannelTabs, mobileChannelForJump, mobileMemberStatus,
  boardReadOnly,
  boardSplit,
  memberDisplay,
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

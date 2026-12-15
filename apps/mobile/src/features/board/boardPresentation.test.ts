import { describe, expect, it } from "vite-plus/test";
import {
  boardReadOnly,
  boardSplit,
  memberDisplay,
  seqLabel,
  visibleOutcomes,
} from "./boardPresentation";
import type { BoardSummaryView } from "../../connection/board-core";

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

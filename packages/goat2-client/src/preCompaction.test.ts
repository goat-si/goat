import { describe, expect, it } from "vitest";
import {
  PRE_COMPACTION_CONTEXT_RATIO_THRESHOLD,
  buildPreCompactForkCommand,
  isPreCompactionRecommended,
} from "./preCompaction.ts";

describe("preCompaction", () => {
  it("triggers pre-compaction recommendation at exactly 65%", () => {
    expect(PRE_COMPACTION_CONTEXT_RATIO_THRESHOLD).toBe(0.65);
    expect(isPreCompactionRecommended({ usedTokens: 64_999, maxTokens: 100_000 })).toBe(false);
    expect(isPreCompactionRecommended({ usedTokens: 65_000, maxTokens: 100_000 })).toBe(true);
    expect(
      isPreCompactionRecommended({ usedTokens: 10_000, lastUsedTokens: 70_000, maxTokens: 100_000 }),
    ).toBe(true);
    expect(isPreCompactionRecommended(null)).toBe(false);
  });

  it("builds pre_compact_fork commands", () => {
    expect(buildPreCompactForkCommand({ threadId: "t1" })).toEqual({
      type: "pre_compact_fork",
      threadId: "t1",
    });
    expect(buildPreCompactForkCommand({ threadId: "t1", force: true, title: "Clean fork" })).toEqual({
      type: "pre_compact_fork",
      threadId: "t1",
      force: true,
      title: "Clean fork",
    });
  });
});

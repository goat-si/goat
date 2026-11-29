// P3-D slice 4: the message a thread's line comments go out in (v1 legacy send, composerContextLegacySend.ts).
import { describe, expect, it } from "vitest";
import type { ReviewCommentContext } from "../../../reviewCommentContext";
import { joinReviewComments, messageWithReviewComments, reviewCommentChipLabel, reviewCommentsSummary, splitReviewComments } from "./threadReviewComments";

const comment = (id: string, over: Partial<ReviewCommentContext> = {}): ReviewCommentContext => ({
  id, sectionId: "turn:run-1", sectionTitle: "Turn 1", filePath: "src/a.ts", startIndex: 4, endIndex: 4,
  rangeLabel: "+4", text: "Rename this", diff: "+const a = 2;", ...over,
});

describe("messageWithReviewComments", () => {
  it("keeps the text alone without comments", () => {
    expect(messageWithReviewComments("Fix it", [])).toBe("Fix it");
  });
  it("puts one review_comment block per comment after the text, with file, range, comment and diff", () => {
    const text = messageWithReviewComments("Please address these", [comment("c1"), comment("c2", { filePath: "b.md", rangeLabel: "-2 to -3", startIndex: 2, endIndex: 3, text: "Keep", diff: "-old" })]);
    expect(text.startsWith("Please address these\n\n<review_comment")).toBe(true);
    const blocks = text.match(/<review_comment\b[^>]*>[\s\S]*?<\/review_comment>/g) ?? [];
    expect(blocks).toHaveLength(2);
    expect(blocks[0]).toContain('filePath="src/a.ts"');
    expect(blocks[0]).toContain("Rename this");
    expect(blocks[0]).toContain("+const a = 2;");
    expect(blocks[1]).toContain('filePath="b.md"');
    expect(blocks[1]).toContain("-old");
  });
  it("sends comments without typed text", () => {
    const text = messageWithReviewComments("", [comment("c1")]);
    expect(text.startsWith("<review_comment")).toBe(true);
  });
  it("labels a chip as v1 does", () => {
    expect(reviewCommentChipLabel(comment("c1"))).toBe("a.ts L4");
    expect(reviewCommentChipLabel(comment("c2", { rangeLabel: "-2 to -3" }))).toBe("a.ts L2 to L3 (before)");
  });
});

describe("splitReviewComments", () => {
  it("splits a sent message into its text and its comment blocks, and joins them back", () => {
    const message = messageWithReviewComments("Please fix", [comment("c1"), comment("c2")]);
    const parts = splitReviewComments(message);
    expect(parts.text).toBe("Please fix");
    expect(parts.count).toBe(2);
    expect(parts.blocks.startsWith("<review_comment")).toBe(true);
    expect(joinReviewComments(parts.text, parts.blocks)).toBe(message);
    expect(joinReviewComments("Please fix, now", parts.blocks)).toBe(messageWithReviewComments("Please fix, now", [comment("c1"), comment("c2")]));
  });
  it("splits a comments-only message and leaves plain text whole", () => {
    const only = splitReviewComments(messageWithReviewComments("", [comment("c1")]));
    expect(only.text).toBe("");
    expect(only.count).toBe(1);
    expect(splitReviewComments("Talk about <review_comment> tags")).toEqual({ text: "Talk about <review_comment> tags", blocks: "", count: 0 });
  });
  it("summarizes a sent message for the queue row and the outbox line", () => {
    expect(reviewCommentsSummary("Plain")).toBe("Plain");
    expect(reviewCommentsSummary(messageWithReviewComments("Fix", [comment("c1")]))).toBe("Fix · 1 line comment");
    expect(reviewCommentsSummary(messageWithReviewComments("", [comment("c1"), comment("c2")]))).toBe("2 line comments");
  });
});

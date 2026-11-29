// P3-D slice 4: the message a thread's line comments go out in (v1 legacy send, composerContextLegacySend.ts).
import { describe, expect, it } from "vitest";
import type { ReviewCommentContext } from "../../../reviewCommentContext";
import { messageWithReviewComments, reviewCommentChipLabel } from "./threadReviewComments";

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

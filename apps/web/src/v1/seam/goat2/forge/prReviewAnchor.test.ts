import { expect, it } from "vitest";
import { getRenderablePatch } from "../../../lib/diffRendering";
import { resolveDiffReviewAnchor } from "../../../reviewCommentContext";

it("refuses to reanchor a review comment outside the rendered diff", () => {
  const patch = "diff --git a/src/a.ts b/src/a.ts\n--- a/src/a.ts\n+++ b/src/a.ts\n@@ -1 +1 @@\n-old\n+new\n";
  const parsed = getRenderablePatch(patch, "review-anchor");
  if (!parsed || parsed.kind !== "files" || !parsed.sourceFiles[0]) throw new Error("missing parsed diff");
  expect(resolveDiffReviewAnchor(parsed.sourceFiles[0], { start: 99, end: 99, side: "additions" }, true)).toBeNull();
  expect(resolveDiffReviewAnchor(parsed.sourceFiles[0], { start: 1, end: 1, side: "additions" }, true)).toEqual({ position: { kind: "added", newLine: 1 } });
});

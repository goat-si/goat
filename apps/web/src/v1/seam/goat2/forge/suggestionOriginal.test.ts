import { describe, expect, it } from "vitest";
import { suggestionOriginal } from "./suggestionOriginal";

const hunk = "@@ -5,3 +5,3 @@\n context\n-old\n+new\n tail\n";
describe("suggestion original lines", () => {
  it("recovers a whole right-side range, including context and added lines", () => {
    expect(suggestionOriginal({ diffHunk: hunk, originalStartLine: 5, originalLine: 7 }, true)).toBe("context\nnew\ntail");
  });
  it("refuses missing, partial, malformed, and wrong-side data", () => {
    expect(suggestionOriginal({ diffHunk: hunk, originalLine: 6 }, true)).toBeUndefined();
    expect(suggestionOriginal({ diffHunk: hunk, originalStartLine: 4, originalLine: 6 }, true)).toBeUndefined();
    expect(suggestionOriginal({ diffHunk: hunk.replace("+new", "?new"), originalStartLine: 5, originalLine: 6 }, true)).toBeUndefined();
    expect(suggestionOriginal({ diffHunk: hunk, originalStartLine: 5, originalLine: 6 }, false)).toBeUndefined();
    expect(suggestionOriginal({ diffHunk: hunk.replace("+5,3", "+5,4"), originalStartLine: 5, originalLine: 6 }, true)).toBeUndefined();
    expect(suggestionOriginal({ diffHunk: hunk.replace("\n context", "\n\\ No newline at end of file\n context"), originalStartLine: 5, originalLine: 6 }, true)).toBeUndefined();
  });
});

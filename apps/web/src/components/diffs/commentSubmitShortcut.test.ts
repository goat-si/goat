import { describe, expect, it } from "vitest";

import { isCommentSubmitShortcut } from "./commentSubmitShortcut";

const cmdEnter = { key: "Enter", metaKey: true, ctrlKey: false } as const;

describe("isCommentSubmitShortcut", () => {
  it("submits on Cmd+Enter or Ctrl+Enter with text and nothing pending", () => {
    expect(isCommentSubmitShortcut({ ...cmdEnter, keyCode: 13 }, "LGTM", false)).toBe(true);
    expect(isCommentSubmitShortcut({ key: "Enter", metaKey: false, ctrlKey: true }, "LGTM", false)).toBe(true);
    expect(isCommentSubmitShortcut({ key: "Enter", metaKey: false, ctrlKey: false }, "LGTM", false)).toBe(false);
    expect(isCommentSubmitShortcut(cmdEnter, "  ", false)).toBe(false);
    expect(isCommentSubmitShortcut(cmdEnter, "LGTM", true)).toBe(false);
  });

  it("does not submit while an IME composition owns the Enter (isComposing or keyCode 229)", () => {
    expect(isCommentSubmitShortcut({ ...cmdEnter, isComposing: true }, "좋아요", false)).toBe(false);
    expect(isCommentSubmitShortcut({ ...cmdEnter, keyCode: 229 }, "좋아요", false)).toBe(false);
    expect(isCommentSubmitShortcut({ ...cmdEnter, nativeEvent: { isComposing: true } }, "좋아요", false)).toBe(false);
    expect(isCommentSubmitShortcut({ ...cmdEnter, nativeEvent: { keyCode: 229 } }, "좋아요", false)).toBe(false);
  });
});

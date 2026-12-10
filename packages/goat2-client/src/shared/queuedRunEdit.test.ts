import { describe, expect, it } from "vitest";
import { queuedRunEditBlockedReason, resolveQueuedEditExit } from "./queuedRunEdit.ts";

describe("queued run editing", () => {
  it("keeps changed edits only when the draft is empty", () => {
    expect(resolveQueuedEditExit({ editChanged: false, threadDraftEmpty: true })).toBe("clean");
    expect(resolveQueuedEditExit({ editChanged: true, threadDraftEmpty: true })).toBe("kept");
    expect(resolveQueuedEditExit({ editChanged: true, threadDraftEmpty: false })).toBe("discarded");
  });
  it("blocks editing while a question is open", () => {
    expect(queuedRunEditBlockedReason({ openQuestionCount: 0 })).toBeNull();
    expect(queuedRunEditBlockedReason({ openQuestionCount: 1 })).toBe(
      "Answer the question to edit queued messages",
    );
  });
});

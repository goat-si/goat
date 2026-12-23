import { describe, expect, it } from "vitest";

import { queuedRunEditBlockedReason, resolveQueuedEditExit } from "./queuedRunEdit.ts";

describe("resolveQueuedEditExit", () => {
  it("closes an unchanged edit without touching drafts", () => {
    expect(resolveQueuedEditExit({ editChanged: false, threadDraftEmpty: true })).toBe("clean");
  });

  it("keeps a changed edit only when the thread draft is empty", () => {
    expect(resolveQueuedEditExit({ editChanged: true, threadDraftEmpty: true })).toBe("kept");
    expect(resolveQueuedEditExit({ editChanged: true, threadDraftEmpty: false })).toBe("discarded");
  });
});

describe("queuedRunEditBlockedReason", () => {
  it("blocks edits only while a question holds the composer", () => {
    expect(queuedRunEditBlockedReason({ openQuestionCount: 0 })).toBeNull();
    expect(queuedRunEditBlockedReason({ openQuestionCount: 1 })).toBe(
      "Answer the question to edit queued messages",
    );
  });
});

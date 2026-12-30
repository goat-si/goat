import { describe, expect, it } from "vitest";
import {
  isQueueRevisionMismatch,
  withExpectedQueueRevision,
} from "./queueRpc.ts";

describe("queueRpc", () => {
  it("parses queue_revision_mismatch details", () => {
    expect(isQueueRevisionMismatch(null)).toBeNull();
    expect(isQueueRevisionMismatch({ reason: "not_queued" })).toBeNull();
    expect(
      isQueueRevisionMismatch({
        reason: "queue_revision_mismatch",
        details: { expectedQueueRevision: 3, currentQueueRevision: 5 },
      }),
    ).toEqual({ expectedQueueRevision: 3, currentQueueRevision: 5 });
  });

  it("attaches expectedQueueRevision only when a safe integer is provided", () => {
    expect(withExpectedQueueRevision({ type: "cancel_queued", threadId: "t1" })).toEqual({
      type: "cancel_queued",
      threadId: "t1",
    });
    expect(withExpectedQueueRevision({ type: "cancel_queued", threadId: "t1" }, 7)).toEqual({
      type: "cancel_queued",
      threadId: "t1",
      expectedQueueRevision: 7,
    });
  });
});

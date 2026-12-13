import { describe, expect, it } from "vitest";
import {
  buildHoldQueueCommand,
  buildListQueuedCommand,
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

  it("builds hold_queue and list_queued frames with optional CAS and machine scope", () => {
    expect(buildHoldQueueCommand({ threadId: "t1", held: true, expectedQueueRevision: 4 })).toEqual({
      type: "hold_queue",
      threadId: "t1",
      held: true,
      expectedQueueRevision: 4,
    });
    expect(buildListQueuedCommand({ threadId: "t1" })).toEqual({
      type: "list_queued",
      threadId: "t1",
    });
  });
});

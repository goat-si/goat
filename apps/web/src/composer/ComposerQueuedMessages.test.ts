import { describe, expect, it } from "vitest";
import type { QueuedInput } from "@goat2/contracts-rs";
import { computeQueuedReorderIds } from "./ComposerQueuedMessages.tsx";

const user = (inputId: string): QueuedInput => ({
  inputId,
  text: inputId,
  mode: "followup",
  source: { kind: "user" },
});
const child = (inputId: string): QueuedInput => ({
  inputId,
  text: inputId,
  mode: "followup",
  source: { kind: "child", threadId: `t-${inputId}` },
});

describe("computeQueuedReorderIds", () => {
  it("moves user rows forward and backward cleanly", () => {
    const list = [user("a"), user("b"), user("c")];
    expect(computeQueuedReorderIds(list, 0, 3)).toEqual(["b", "c", "a"]);
    expect(computeQueuedReorderIds(list, 0, 2)).toEqual(["b", "a", "c"]);
    expect(computeQueuedReorderIds(list, 2, 0)).toEqual(["c", "a", "b"]);
    expect(computeQueuedReorderIds(list, 2, 1)).toEqual(["a", "c", "b"]);
  });

  it("returns null for no-op drops and out-of-range indices", () => {
    const list = [user("a"), user("b")];
    expect(computeQueuedReorderIds(list, 0, 0)).toBeNull();
    expect(computeQueuedReorderIds(list, 0, 1)).toBeNull();
    expect(computeQueuedReorderIds(list, 1, 1)).toBeNull();
    expect(computeQueuedReorderIds(list, 1, 2)).toBeNull();
    expect(computeQueuedReorderIds(list, -1, 1)).toBeNull();
    expect(computeQueuedReorderIds(list, 0, 3)).toBeNull();
  });

  it("blocks moving child wake rows or dragging human rows across a child wake", () => {
    const list = [user("h1"), user("h2"), child("c1"), user("h3"), user("h4")];
    // Reorder inside the first human segment is allowed.
    expect(computeQueuedReorderIds(list, 0, 2)).toEqual(["h2", "h1", "c1", "h3", "h4"]);
    // Reorder inside the second human segment is allowed.
    expect(computeQueuedReorderIds(list, 4, 3)).toEqual(["h1", "h2", "c1", "h4", "h3"]);
    // Crossing c1 in either direction is refused.
    expect(computeQueuedReorderIds(list, 1, 3)).toBeNull();
    expect(computeQueuedReorderIds(list, 1, 4)).toBeNull();
    expect(computeQueuedReorderIds(list, 3, 2)).toBeNull();
    expect(computeQueuedReorderIds(list, 3, 0)).toBeNull();
    // Moving the child wake row itself is refused.
    expect(computeQueuedReorderIds(list, 2, 0)).toBeNull();
    expect(computeQueuedReorderIds(list, 2, 5)).toBeNull();
  });
});

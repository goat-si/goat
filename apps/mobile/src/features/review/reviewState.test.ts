import { describe, expect, it } from "vite-plus/test";

import { appAtomRegistry } from "../../state/atom-registry";
import { runMemoryWarningEvictions } from "../../lib/memoryWarningHooks";
import {
  MAX_REVIEW_THREAD_UI_STATES,
  reviewThreadUiStateCount,
  setReviewSelectedSectionId,
  trimReviewThreadUiStates,
  updateReviewExpandedFileIds,
  updateReviewViewedFileIds,
} from "./reviewState";

function reviewUiNodeCount(): number {
  let count = 0;
  for (const key of appAtomRegistry.getNodes().keys()) {
    if (typeof key === "string") continue;
    const label = (key as { readonly label?: readonly [string, ...unknown[]] }).label?.[0];
    if (label?.startsWith("mobile:review:") && label !== "mobile:review:parsed-diffs") count += 1;
  }
  return count;
}

describe("review UI state", () => {
  it("holds a bounded amount of per-thread state over a long session", () => {
    for (let index = 0; index < 100; index += 1) {
      const threadKey = `env:thread-${index}`;
      setReviewSelectedSectionId(threadKey, "turn:1");
      updateReviewExpandedFileIds(threadKey, "turn:1", () => ["a.ts"]);
      updateReviewViewedFileIds(threadKey, "turn:1", () => ["a.ts"]);
    }
    // One kept-alive store, not a kept-alive atom per thread and field (300 after 100 threads before).
    expect(reviewUiNodeCount()).toBeLessThanOrEqual(1);
    expect(reviewThreadUiStateCount()).toBe(MAX_REVIEW_THREAD_UI_STATES);
  });

  it("keeps the most recently used threads and their state", () => {
    trimReviewThreadUiStates(0);
    setReviewSelectedSectionId("env:kept", "turn:7");
    updateReviewViewedFileIds("env:kept", "turn:7", () => ["x.ts"]);
    for (let index = 0; index < MAX_REVIEW_THREAD_UI_STATES - 1; index += 1) {
      setReviewSelectedSectionId(`env:other-${index}`, "turn:1");
    }
    // Touching it again makes it the most recent, so the next 31 threads push out others first.
    updateReviewExpandedFileIds("env:kept", "turn:7", () => ["y.ts"]);
    for (let index = 0; index < MAX_REVIEW_THREAD_UI_STATES - 1; index += 1) {
      setReviewSelectedSectionId(`env:later-${index}`, "turn:1");
    }
    expect(reviewThreadUiStateCount()).toBe(MAX_REVIEW_THREAD_UI_STATES);
    // updateReviewViewedFileIds reads the current entry: the earlier value is still there.
    let viewed: ReadonlyArray<string> | undefined;
    updateReviewViewedFileIds("env:kept", "turn:7", (current) => (viewed = current));
    expect(viewed).toEqual(["x.ts"]);
  });

  it("keeps only the most recent thread after a memory warning", () => {
    for (let index = 0; index < 10; index += 1) {
      setReviewSelectedSectionId(`env:warn-${index}`, "turn:1");
    }
    runMemoryWarningEvictions();
    expect(reviewThreadUiStateCount()).toBe(1);
    let viewed: ReadonlyArray<string> | undefined = ["unset"];
    updateReviewViewedFileIds("env:warn-0", "turn:1", (current) => (viewed = current));
    expect(viewed).toBeUndefined();
  });
});

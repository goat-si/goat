// P3-D slice 4: a thread's line comments as chips above its composer input, each removable.
import { act } from "react";
import { createRoot } from "react-dom/client";
import { expect, it, vi } from "vitest";
import { userEvent } from "vitest/browser";
import type { ReviewCommentContext } from "../../../reviewCommentContext";
import { useComposerDraftStore } from "../../composerDraftStore";
import { V1Boundary } from "../../V1Boundary";
import { ReviewCommentChips, threadCommentTarget, useThreadReviewComments } from "./threadReviewComments";

// Load-tolerant waits (a full parallel suite on a loaded Mac took over 5 s for the lazy panel chunk; lane C report):
// every poll may wait 30 s and a test 90 s, so a slow machine only waits longer.
vi.setConfig({ testTimeout: 90_000, expect: { poll: { timeout: 30_000 } } });

const comment = (id: string, rangeLabel: string): ReviewCommentContext => ({
  id, sectionId: "turn:run-1", sectionTitle: "Turn 1", filePath: "src/a.ts", startIndex: 4, endIndex: 4,
  rangeLabel, text: "note " + id, diff: "+x",
});

it("shows a thread's comments as chips and removes one with its button", async () => {
  const threadId = "t-chips";
  function Composer() {
    const comments = useThreadReviewComments(threadId);
    return <ReviewCommentChips threadId={threadId} comments={comments} />;
  }
  const row = document.createElement("div");
  document.body.append(row);
  const root = createRoot(row);
  await act(async () => root.render(<V1Boundary><Composer /></V1Boundary>));
  expect(row.querySelector("[data-review-comment-chips]")).toBeNull();
  const store = useComposerDraftStore.getState();
  await act(async () => {
    store.addReviewComment(threadCommentTarget(threadId), comment("c1", "+4"));
    store.addReviewComment(threadCommentTarget(threadId), comment("c2", "-2 to -3"));
  });
  const chips = () => [...row.querySelectorAll<HTMLElement>("[data-review-comment-chip]")].map((n) => n.textContent?.replace("×", "").trim());
  expect(chips()).toEqual(["a.ts L4", "a.ts L2 to L3 (before)"]);
  await userEvent.click(row.querySelector<HTMLElement>('[aria-label="Remove comment on a.ts L4"]')!);
  await expect.poll(chips).toEqual(["a.ts L2 to L3 (before)"]);
  expect(useComposerDraftStore.getState().getComposerDraft(threadCommentTarget(threadId))?.reviewComments.map((c) => c.id)).toEqual(["c2"]);
  // Another thread's composer shows none of them.
  expect(useComposerDraftStore.getState().getComposerDraft(threadCommentTarget("t-other"))).toBeNull();
  await act(async () => root.unmount());
  row.remove();
});

// P3-D: a diff line comment saved into the composer draft store. The lifted AnnotatableCodeView reads
// getComposerDraft(target)?.reviewComments through useComposerDraftStore; the store must hand back the same draft
// between changes, or useSyncExternalStore re-renders forever (review r1 P1).
import { useRef } from "react";
import { act } from "react";
import { createRoot } from "react-dom/client";
import { expect, it, vi } from "vitest";
import { scopeThreadRef } from "~/runtime-overrides/client-runtime/environment/index.ts";
import type { EnvironmentId, ThreadId } from "@goat2/contracts";
import { useComposerDraftStore } from "./composerDraftStore";
import type { ReviewCommentContext } from "./reviewCommentContext";

// Load-tolerant waits (a full parallel suite on a loaded Mac took over 5 s for the lazy panel chunk; lane C report):
// every poll may wait 30 s and a test 90 s, so a slow machine only waits longer.
vi.setConfig({ testTimeout: 90_000, expect: { poll: { timeout: 30_000 } } });

const EMPTY: ReadonlyArray<ReviewCommentContext> = [];
const target = scopeThreadRef("env-1" as EnvironmentId, "t-comment" as ThreadId);
const comment = (id: string): ReviewCommentContext => ({
  id, sectionId: "s", sectionTitle: "src/a.ts", filePath: "src/a.ts", startIndex: 1, endIndex: 1, rangeLabel: "L1",
  text: "Rename this", diff: "+const a = 2;",
});

it("a saved comment renders once per change and getComposerDraft keeps its object", async () => {
  const counts = { renders: 0, last: EMPTY as ReadonlyArray<ReviewCommentContext> };
  function Reader() {
    const comments = useComposerDraftStore(
      (store) => store.getComposerDraft(target)?.reviewComments ?? EMPTY,
    );
    const renders = useRef(0);
    renders.current += 1;
    counts.renders = renders.current;
    counts.last = comments;
    return <span>{comments.length}</span>;
  }
  const errors: unknown[] = [];
  const onError = (event: ErrorEvent) => errors.push(event.error);
  window.addEventListener("error", onError);
  const row = document.createElement("div");
  document.body.append(row);
  const root = createRoot(row);
  await act(async () => root.render(<Reader />));
  expect(counts.renders).toBe(1);
  await act(async () => useComposerDraftStore.getState().addReviewComment(target, comment("c1")));
  expect(counts.last.map((c) => c.id)).toEqual(["c1"]);
  expect(counts.renders).toBeLessThanOrEqual(3);
  const store = useComposerDraftStore.getState();
  expect(store.getComposerDraft(target)).toBe(store.getComposerDraft(target));
  await act(async () => useComposerDraftStore.getState().addReviewComment(target, comment("c2")));
  expect(counts.last.map((c) => c.id)).toEqual(["c1", "c2"]);
  await act(async () => useComposerDraftStore.getState().removeReviewComment(target, "c1"));
  await act(async () => useComposerDraftStore.getState().removeReviewComment(target, "c2"));
  expect(counts.last).toBe(EMPTY);
  expect(useComposerDraftStore.getState().getComposerDraft(target)).toBeNull();
  expect(counts.renders).toBeLessThanOrEqual(8);
  expect(errors).toEqual([]);
  window.removeEventListener("error", onError);
  await act(async () => root.unmount());
  row.remove();
});

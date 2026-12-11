// @vitest-environment jsdom
import type { PreviewAnnotationPayload } from "@goat2/contracts";
import { act } from "react";
import { createRoot } from "react-dom/client";
import { afterEach, describe, expect, it } from "vitest";

import { useComposerDraftStore } from "../../composerDraftStore";
import { threadCommentTarget } from "../changes/threadReviewComments";
import {
  addThreadPreviewAnnotation,
  joinPreviewAnnotations,
  messageWithPreviewAnnotations,
  PreviewAnnotationChips,
  previewAnnotationChipLabel,
  previewAnnotationsSummary,
  removeThreadPreviewAnnotations,
  sanitizeAnnotationThumbnailUrl,
  splitPreviewAnnotations,
  useThreadPreviewAnnotations,
} from "./threadPreviewAnnotations";

(globalThis as { IS_REACT_ACT_ENVIRONMENT?: boolean }).IS_REACT_ACT_ENVIRONMENT = true;

const THREAD_ID = "thread-preview-annotations-test";
const cleanups: Array<() => void> = [];

function makeAnnotation(overrides: Partial<PreviewAnnotationPayload> = {}): PreviewAnnotationPayload {
  return {
    id: "ann-1",
    pageUrl: "https://app.example.test/dashboard",
    pageTitle: "Dashboard",
    comment: "Tighten card padding",
    elements: [
      {
        id: "el-1",
        rect: { x: 10, y: 20, width: 120, height: 40 },
        element: {
          pageUrl: "https://app.example.test/dashboard",
          pageTitle: "Dashboard",
          tagName: "button",
          selector: "button.cta",
          htmlPreview: '<button class="cta">Save</button>',
          componentName: null,
          source: null,
          stack: [],
          styles: "display: flex;",
          pickedAt: "2026-12-02T14:30:00.000Z",
        },
      },
    ],
    regions: [],
    strokes: [],
    styleChanges: [],
    screenshot: {
      dataUrl: "data:image/png;base64,iVBORw0KGgo=",
      width: 120,
      height: 40,
      cropRect: { x: 10, y: 20, width: 120, height: 40 },
    },
    createdAt: "2026-12-02T14:30:00.000Z",
    ...overrides,
  };
}

afterEach(() => {
  for (const cleanup of cleanups.splice(0)) cleanup();
  removeThreadPreviewAnnotations(THREAD_ID, ["ann-1", "ann-2", "ann-unsafe"]);
  useComposerDraftStore.getState().removeReviewComment(threadCommentTarget(THREAD_ID), "rc-1");
});

describe("threadPreviewAnnotations", () => {
  it("stores, updates, and removes annotations without clobbering thread review comments", () => {
    const store = useComposerDraftStore.getState();
    store.addReviewComment(threadCommentTarget(THREAD_ID), {
      id: "rc-1",
      sectionId: "s1",
      sectionTitle: "Diff",
      filePath: "src/app.ts",
      startIndex: 1,
      endIndex: 2,
      rangeLabel: "+1 to +2",
      text: "Check null",
      diff: "+const a = 1;",
    });
    addThreadPreviewAnnotation(THREAD_ID, makeAnnotation({ id: "ann-1" }));

    const draft = useComposerDraftStore.getState().getComposerDraft(threadCommentTarget(THREAD_ID));
    expect(draft?.reviewComments.map((c) => c.id)).toEqual(["rc-1"]);
    expect(draft?.previewAnnotations.map((a) => a.id)).toEqual(["ann-1"]);

    removeThreadPreviewAnnotations(THREAD_ID, ["ann-1"]);
    const afterRemove = useComposerDraftStore.getState().getComposerDraft(threadCommentTarget(THREAD_ID));
    expect(afterRemove?.previewAnnotations).toEqual([]);
    expect(afterRemove?.reviewComments.map((c) => c.id)).toEqual(["rc-1"]);
  });

  it("serializes, splits, joins, and summarizes <preview_annotation> legacy message blocks", () => {
    const ann = makeAnnotation({ id: "ann-1", comment: "Fix alignment" });
    const serialized = messageWithPreviewAnnotations("Please check this button", [ann]);
    expect(serialized).toContain("Please check this button");
    expect(serialized).toContain("<preview_annotation>");
    expect(serialized).toContain("Id: ann-1");
    expect(serialized).toContain("Comment: Fix alignment");
    expect(serialized).toContain("selector: button.cta");

    const parts = splitPreviewAnnotations(serialized);
    expect(parts.text).toBe("Please check this button");
    expect(parts.count).toBe(1);
    expect(parts.blocks.startsWith("<preview_annotation>")).toBe(true);

    expect(joinPreviewAnnotations("Updated prompt", parts.blocks)).toBe(
      `Updated prompt\n\n${parts.blocks}`,
    );
    expect(previewAnnotationsSummary(serialized)).toBe("Please check this button · 1 annotation");
    expect(previewAnnotationsSummary(messageWithPreviewAnnotations("", [ann]))).toBe("1 annotation");
  });

  it("sanitizes thumbnail data URLs strictly to base64 PNG/JPEG", () => {
    expect(sanitizeAnnotationThumbnailUrl("data:image/png;base64,iVBORw0KGgo=")).toBe(
      "data:image/png;base64,iVBORw0KGgo=",
    );
    expect(sanitizeAnnotationThumbnailUrl("data:image/jpeg;base64,/9j/4AAQ")).toBe(
      "data:image/jpeg;base64,/9j/4AAQ",
    );
    expect(sanitizeAnnotationThumbnailUrl("data:image/svg+xml;base64,PHN2Zz4=")).toBeNull();
    expect(sanitizeAnnotationThumbnailUrl("javascript:alert(1)")).toBeNull();
    expect(sanitizeAnnotationThumbnailUrl("https://evil.test/x.png")).toBeNull();
  });

  it("renders removable PreviewAnnotationChips with sanitized thumbnails and zero native title attributes", () => {
    addThreadPreviewAnnotation(THREAD_ID, makeAnnotation({ id: "ann-1", comment: "Fix contrast" }));
    addThreadPreviewAnnotation(
      THREAD_ID,
      makeAnnotation({
        id: "ann-unsafe",
        comment: "",
        screenshot: {
          dataUrl: "data:image/svg+xml;base64,PHN2Zz4=",
          width: 40,
          height: 40,
          cropRect: { x: 0, y: 0, width: 40, height: 40 },
        },
      }),
    );

    function Harness() {
      const annotations = useThreadPreviewAnnotations(THREAD_ID);
      return <PreviewAnnotationChips threadId={THREAD_ID} annotations={annotations} />;
    }

    const container = document.createElement("div");
    document.body.append(container);
    const root = createRoot(container);
    cleanups.push(() => {
      act(() => root.unmount());
      container.remove();
    });

    act(() => {
      root.render(<Harness />);
    });

    expect(container.querySelectorAll("[data-preview-annotation-chip]").length).toBe(2);
    expect(container.querySelector('[data-preview-annotation-thumb="ann-1"]')).not.toBeNull();
    expect(container.querySelector('[data-preview-annotation-thumb="ann-unsafe"]')).toBeNull();
    expect(container.querySelector("[title]")).toBeNull();
    expect(previewAnnotationChipLabel(makeAnnotation({ comment: "" }))).toBe("button.cta");

    const removeBtn = container.querySelector<HTMLButtonElement>(
      'button[aria-label="Remove preview annotation Fix contrast"]',
    );
    expect(removeBtn).not.toBeNull();
    act(() => {
      removeBtn!.click();
    });
    expect(container.querySelectorAll("[data-preview-annotation-chip]").length).toBe(1);
  });
});

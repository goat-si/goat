// @vitest-environment jsdom
import { afterEach, describe, expect, it, vi } from "vitest";
import { createProofTimelineController, type ProofTimelineRecord } from "./proofTimelineStore.ts";

const originalVisibility = Object.getOwnPropertyDescriptor(document, "visibilityState");

afterEach(() => {
  if (originalVisibility) Object.defineProperty(document, "visibilityState", originalVisibility);
  else delete (document as { visibilityState?: unknown }).visibilityState;
  vi.useRealTimers();
});

describe("createProofTimelineController visibility pause", () => {
  it("skips playback ticks while the document is hidden and resumes when visible", () => {
    vi.useFakeTimers();
    const record: ProofTimelineRecord = {
      proofId: "p1",
      threadId: "t1",
      cellId: "c1",
      status: "completed",
      createdAtMs: 0,
      totalDurationMs: 200,
      surfaces: ["browser"],
      chapters: [
        { chapterId: "ch-0", index: 0, surface: "browser", method: "click", verb: "click", outcome: "confirmed", durationMs: 100 },
        { chapterId: "ch-1", index: 1, surface: "browser", method: "type", verb: "type", outcome: "confirmed", durationMs: 100 },
      ],
    };
    const controller = createProofTimelineController("t1", "c1", record, { stepIntervalMs: 500 });
    const unsub = controller.subscribe(() => {});
    Object.defineProperty(document, "visibilityState", { configurable: true, value: "visible" });
    controller.togglePlay();
    expect(controller.getSnapshot().activeIndex).toBe(0);

    Object.defineProperty(document, "visibilityState", { configurable: true, value: "hidden" });
    vi.advanceTimersByTime(1500);
    expect(controller.getSnapshot().activeIndex).toBe(0);

    Object.defineProperty(document, "visibilityState", { configurable: true, value: "visible" });
    vi.advanceTimersByTime(500);
    expect(controller.getSnapshot().activeIndex).toBe(1);
    unsub();
  });
});

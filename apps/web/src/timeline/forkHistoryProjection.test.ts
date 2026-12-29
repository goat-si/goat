import type { InheritedHistory, LogLine } from "@goat2/contracts-rs";
import { describe, expect, it } from "vitest";
import { createForkHistoryProjection } from "./forkHistoryProjection.ts";
import { createTimelineProjection } from "./timelineProjection.ts";
import { screenCellImagesByToolItem } from "./screenCellThumbnails.tsx";
import { cachedToolRowDecorations } from "./toolRowDecorations.ts";

describe("createForkHistoryProjection streaming stability", () => {
  it("keeps decorationKeys, images, and decorations map identity stable across streaming text deltas", () => {
    const parentLines: LogLine[] = [
      {
        v: 1,
        seq: 1,
        at: "2026-12-29T00:00:00.000Z",
        type: "input.accepted",
        inputId: "in-parent",
        from: { kind: "user" },
        text: "Hello parent",
      } as LogLine,
      {
        v: 1,
        seq: 2,
        at: "2026-12-29T00:00:01.000Z",
        type: "run.started",
        runId: "r-parent",
        inputIds: ["in-parent"],
      } as LogLine,
      {
        v: 1,
        seq: 3,
        at: "2026-12-29T00:00:02.000Z",
        type: "run.finished",
        runId: "r-parent",
        outcome: "completed",
      } as LogLine,
    ];
    const childLines: LogLine[] = [
      {
        v: 1,
        seq: 1,
        at: "2026-12-29T00:01:00.000Z",
        type: "input.accepted",
        inputId: "in-child",
        from: { kind: "user" },
        text: "Continue",
      } as LogLine,
      {
        v: 1,
        seq: 2,
        at: "2026-12-29T00:01:01.000Z",
        type: "run.started",
        runId: "r-child",
        inputIds: ["in-child"],
      } as LogLine,
    ];
    const inherited: InheritedHistory = {
      segments: [{ threadId: "parent-thread", lines: parentLines, cutoffSeq: 3 }],
      complete: true,
    } as unknown as InheritedHistory;

    const timelineProj = createTimelineProjection();
    const forkProj = createForkHistoryProjection();
    const baseLines = timelineProj.lines("en", "child-thread", childLines, {}, undefined, false);
    const screenImages = screenCellImagesByToolItem(childLines);
    const toolDecorations = cachedToolRowDecorations(childLines, undefined);

    const step = (text: string) => {
      const streaming = { "stream-item": text };
      const streamKinds = { "stream-item": "assistant_text" as const };
      const childLive = timelineProj.live(baseLines, "child-thread", streaming, streamKinds, undefined);
      const inh = forkProj.inheritedProjection(inherited.segments, true);
      const ch = forkProj.childProjection(true, "child-thread", childLines, childLive, streaming, undefined);
      const composed = forkProj.combine(inh, ch);
      const decorationKeys = composed?.decorationKeys ?? null;
      return {
        decorationKeys,
        images: forkProj.images(decorationKeys, inherited, screenImages, "child-thread", childLines),
        decorations: forkProj.decorations(decorationKeys, inherited, toolDecorations, "child-thread"),
      };
    };

    const first = step("Streaming token 1");
    const second = step("Streaming token 1 token 2");
    expect(first.decorationKeys).not.toBeNull();
    expect(second.decorationKeys).toBe(first.decorationKeys);
    expect(second.images).toBe(first.images);
    expect(second.decorations).toBe(first.decorations);
  });
});

import { describe, expect, it } from "vitest";
import { workEntriesInlineToolImages } from "./messages-timeline/workGroupRows.ts";
import type { WorkLogEntry } from "../../../session-logic.ts";

function makeToolEntry(id: string, toolName: string, title: string): WorkLogEntry {
  return {
    id,
    createdAt: "2026-12-11T00:00:00Z",
    label: title,
    tone: "tool",
    projectedItem: {
      position: 0,
      visibility: "local",
      sourceThreadId: "thr-1" as never,
      sourceItemId: id as never,
      item: {
        id: id as never,
        threadId: "thr-1" as never,
        runId: "run-1" as never,
        type: "dynamic_tool",
        toolName,
        status: "completed",
        title,
        outputOmitted: true,
        ordinal: 1,
        startedAt: "2026-12-11T00:00:00Z" as never,
        completedAt: "2026-12-11T00:00:00Z" as never,
        updatedAt: "2026-12-11T00:00:00Z" as never,
        nodeId: null,
        providerThreadId: null,
        providerTurnId: null,
        nativeItemRef: null,
        parentItemId: null,
      },
    },
  } as unknown as WorkLogEntry;
}

describe("workEntriesInlineToolImages generated image tool matching", () => {
  it("matches Cursor generateImage and Antigravity image-generator alongside standard names", () => {
    const entries = [
      makeToolEntry("item-1", "generateImage", "Cursor Hero"),
      makeToolEntry("item-2", "image-generator", "Antigravity Diagram"),
      makeToolEntry("item-3", "generate_image", "Standard Image"),
      makeToolEntry("item-4", "read_file", "Ignored Read"),
    ];
    const promoted = workEntriesInlineToolImages(entries, new Set(), { generatedOnly: true });
    expect(promoted.map((r) => ({ id: r.itemId, label: r.label }))).toEqual([
      { id: "item-1", label: "Cursor Hero" },
      { id: "item-2", label: "Antigravity Diagram" },
      { id: "item-3", label: "Standard Image" },
    ]);
  });
});

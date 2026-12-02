import { MessageId, PlanId } from "@goat/contracts";
import { describe, expect, it } from "vite-plus/test";
import type { MessagesTimelineRow } from "./MessagesTimeline.logic";
import { getItemType } from "./timelineListItems";

const CREATED_AT = "2026-03-17T19:12:28.000Z";

function makeMessageRow(
  role: "user" | "assistant",
  textLength: number,
  attachmentCount = 0,
): MessagesTimelineRow {
  return {
    kind: "message",
    id: `msg-${role}-${textLength}-${attachmentCount}`,
    createdAt: CREATED_AT,
    durationStart: CREATED_AT,
    showAssistantMeta: false,
    showAssistantCopyButton: false,
    assistantCopyStreaming: false,
    message: {
      id: MessageId.make(`msg-${role}-${textLength}`),
      role,
      text: "x".repeat(textLength),
      runId: null,
      createdAt: CREATED_AT,
      updatedAt: CREATED_AT,
      streaming: false,
      ...(attachmentCount > 0
        ? {
            attachments: Array.from({ length: attachmentCount }, (_, index) => ({
              type: "image" as const,
              id: `att-${index}`,
              name: `img-${index}.png`,
              mimeType: "image/png",
              sizeBytes: 128,
            })),
          }
        : {}),
    },
  };
}

function makePlanRow(markdownLength: number): MessagesTimelineRow {
  return {
    kind: "proposed-plan",
    id: `plan-${markdownLength}`,
    createdAt: CREATED_AT,
    proposedPlan: {
      id: PlanId.make(`plan-${markdownLength}`),
      runId: null,
      planMarkdown: "p".repeat(markdownLength),
      status: "active",
      createdAt: CREATED_AT,
      updatedAt: CREATED_AT,
    },
  };
}

describe("getItemType", () => {
  it("buckets messages by role, short/medium/long length bands, and attachment presence", () => {
    expect(getItemType(makeMessageRow("user", 0))).toBe("message:user:short");
    expect(getItemType(makeMessageRow("user", 249))).toBe("message:user:short");
    expect(getItemType(makeMessageRow("user", 250))).toBe("message:user:0");
    expect(getItemType(makeMessageRow("assistant", 1999))).toBe("message:assistant:0");
    expect(getItemType(makeMessageRow("assistant", 2000))).toBe("message:assistant:1");
    expect(getItemType(makeMessageRow("assistant", 3999))).toBe("message:assistant:1");
    expect(getItemType(makeMessageRow("assistant", 4000))).toBe("message:assistant:2");
    expect(getItemType(makeMessageRow("user", 40, 1))).toBe("message:user:short:att");
    expect(getItemType(makeMessageRow("assistant", 2500, 2))).toBe("message:assistant:1:att");
  });

  it("separates expanded tool groups from compact work rows", () => {
    const baseWork: Extract<MessagesTimelineRow, { kind: "work" }> = {
      kind: "work",
      id: "work-1",
      createdAt: CREATED_AT,
      groupedEntries: [],
      isExpandedToolGroup: false,
    };
    expect(getItemType(baseWork)).toBe("work:compact");
    expect(getItemType({ ...baseWork, isExpandedToolGroup: true })).toBe("work:expanded");
  });

  it("buckets proposed plans by markdown length and keeps other kinds distinct", () => {
    expect(getItemType(makePlanRow(100))).toBe("proposed-plan:s");
    expect(getItemType(makePlanRow(799))).toBe("proposed-plan:s");
    expect(getItemType(makePlanRow(800))).toBe("proposed-plan:m");
    expect(getItemType(makePlanRow(2999))).toBe("proposed-plan:m");
    expect(getItemType(makePlanRow(3000))).toBe("proposed-plan:l");
    expect(
      getItemType({
        kind: "working",
        id: "working",
        createdAt: CREATED_AT,
      }),
    ).toBe("working");
  });
});

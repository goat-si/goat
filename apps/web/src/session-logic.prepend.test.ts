import {
  MessageId,
  PlanId,
  RunId,
  RuntimeRequestId,
  ThreadId,
  TurnItemId,
  type OrchestrationV2ProjectedTurnItem,
} from "@goat/contracts";
import * as DateTime from "effect/DateTime";
import { describe, expect, it } from "vite-plus/test";
import {
  deriveTimelineEntriesFromVisibleTurnItems,
  deriveTimelineEntriesFromVisibleTurnItemsWithState,
  sameProjectedItemPayload,
} from "./session-logic";
import { makeStreamingTimelineFixture } from "./test-fixtures";

function renumber(
  rows: ReadonlyArray<OrchestrationV2ProjectedTurnItem>,
): OrchestrationV2ProjectedTurnItem[] {
  return rows.map((row, position) => (row.position === position ? row : { ...row, position }));
}

describe("timeline prepend reuse across renumberVisible", () => {
  it("ignores projectedItem.position in sameProjectedItemPayload while detecting real payload changes", () => {
    const fixture = makeStreamingTimelineFixture("Partial");
    const row = fixture.visibleTurnItems[0]!;
    expect(sameProjectedItemPayload(row, row)).toBe(true);
    expect(sameProjectedItemPayload(row, { ...row, position: 42 })).toBe(true);
    expect(sameProjectedItemPayload(row, undefined)).toBe(false);
    expect(sameProjectedItemPayload(row, { ...row, visibility: "inherited" })).toBe(false);
    expect(
      sameProjectedItemPayload(row, { ...row, sourceThreadId: ThreadId.make("other-thread") }),
    ).toBe(false);
    expect(
      sameProjectedItemPayload(row, { ...row, sourceItemId: TurnItemId.make("other-item") }),
    ).toBe(false);
    expect(sameProjectedItemPayload(row, { ...row, item: { ...row.item } })).toBe(false);
  });

  it("reuses existing suffix payloads across a clean-seam Load earlier prepend and still applies subsequent streaming updates", () => {
    const fixture = makeStreamingTimelineFixture("Partial");
    const planItem: OrchestrationV2ProjectedTurnItem = {
      position: fixture.visibleTurnItems.length,
      visibility: "local",
      sourceThreadId: fixture.threadId,
      sourceItemId: TurnItemId.make("history-plan-item"),
      item: {
        ...fixture.base("history-plan-item", fixture.historyRunId, 2),
        type: "proposed_plan",
        planId: PlanId.make("history-plan"),
        markdown: "# Plan\n\n- step 1",
        streaming: false,
      },
    };
    const initialVisible = renumber([
      ...fixture.visibleTurnItems.slice(0, 2),
      planItem,
      ...fixture.visibleTurnItems.slice(2),
    ]);
    const initialInput = { visibleTurnItems: initialVisible, optimisticMessages: [] };
    const previous = deriveTimelineEntriesFromVisibleTurnItemsWithState(initialInput);

    const olderRunId = RunId.make("older-run");
    const olderPage: OrchestrationV2ProjectedTurnItem[] = [
      {
        position: 0,
        visibility: "local",
        sourceThreadId: fixture.threadId,
        sourceItemId: TurnItemId.make("older-user-item"),
        item: {
          ...fixture.base("older-user-item", olderRunId, -20),
          type: "user_message",
          messageId: MessageId.make("older-user"),
          text: "Earlier prompt",
          attachments: [],
          inputIntent: "turn_start",
          createdBy: "user",
          creationSource: "web",
        },
      },
      {
        position: 1,
        visibility: "local",
        sourceThreadId: fixture.threadId,
        sourceItemId: TurnItemId.make("older-assistant-item"),
        item: {
          ...fixture.base("older-assistant-item", olderRunId, -19),
          type: "assistant_message",
          messageId: MessageId.make("older-assistant"),
          text: "Earlier reply",
          streaming: false,
        },
      },
    ];

    const prependedInput = {
      ...initialInput,
      visibleTurnItems: renumber([...olderPage, ...initialVisible]),
    };
    const prepended = deriveTimelineEntriesFromVisibleTurnItemsWithState(prependedInput, previous);
    expect(prepended.entries).toEqual(deriveTimelineEntriesFromVisibleTurnItems(prependedInput));

    for (const [index, prevEntry] of previous.entries.entries()) {
      const nextEntry = prepended.entries[olderPage.length + index]!;
      expect(nextEntry.id).toBe(prevEntry.id);
      if (prevEntry.kind === "message" && nextEntry.kind === "message") {
        expect(nextEntry.message).toBe(prevEntry.message);
      } else if (prevEntry.kind === "work" && nextEntry.kind === "work") {
        expect(nextEntry.entry.toolData).toBe(prevEntry.entry.toolData);
        expect(nextEntry.entry.structuredPayload).toBe(prevEntry.entry.structuredPayload);
      } else if (prevEntry.kind === "proposed-plan") {
        expect(nextEntry).toBe(prevEntry);
      }
    }

    // A subsequent streaming text delta after the prepend still patches the live assistant entry.
    const liveRow = prependedInput.visibleTurnItems.at(-1)!;
    if (liveRow.item.type !== "assistant_message") throw new Error("Expected assistant item");
    const streamedInput = {
      ...prependedInput,
      visibleTurnItems: [
        ...prependedInput.visibleTurnItems.slice(0, -1),
        {
          ...liveRow,
          item: {
            ...liveRow.item,
            text: "Partial next token",
            updatedAt: DateTime.makeUnsafe(fixture.time(9)),
          },
        },
      ],
    };
    const streamed = deriveTimelineEntriesFromVisibleTurnItemsWithState(streamedInput, prepended);
    expect(streamed.entries).toEqual(deriveTimelineEntriesFromVisibleTurnItems(streamedInput));
    expect(streamed.entries.at(-1)).toMatchObject({
      kind: "message",
      message: { text: "Partial next token" },
    });
    for (const [index, entry] of prepended.entries.slice(0, -1).entries()) {
      expect(streamed.entries[index]).toBe(entry);
    }
  });

  it("falls back safely on a split run boundary while still preserving unchanged message identities", () => {
    const fixture = makeStreamingTimelineFixture("Partial");
    // Start visible window mid-run (missing history-user-item) so prepending splits historyRunId.
    const initialVisible = renumber(fixture.visibleTurnItems.slice(1));
    const initialInput = { visibleTurnItems: initialVisible, optimisticMessages: [] };
    const previous = deriveTimelineEntriesFromVisibleTurnItemsWithState(initialInput);

    const prependedInput = {
      ...initialInput,
      visibleTurnItems: renumber(fixture.visibleTurnItems),
    };
    const next = deriveTimelineEntriesFromVisibleTurnItemsWithState(prependedInput, previous);
    expect(next.entries).toEqual(deriveTimelineEntriesFromVisibleTurnItems(prependedInput));

    for (const [index, prevEntry] of previous.entries.entries()) {
      const nextEntry = next.entries[1 + index]!;
      if (prevEntry.kind === "message" && nextEntry.kind === "message") {
        expect(nextEntry.message).toBe(prevEntry.message);
      }
    }
  });

  it("does not reuse suffix across a prepended user_input_request that folds an async-answer message", () => {
    const fixture = makeStreamingTimelineFixture("Partial");
    const requestId = RuntimeRequestId.make("req-fold-1");
    const answerRow: OrchestrationV2ProjectedTurnItem = {
      position: 0,
      visibility: "local",
      sourceThreadId: fixture.threadId,
      sourceItemId: TurnItemId.make("async-answer-item"),
      item: {
        ...fixture.base("async-answer-item", fixture.runId, 2),
        type: "user_message",
        messageId: MessageId.make(`async-answer:${requestId}`),
        text: "Yes",
        attachments: [],
        inputIntent: "turn_start",
        createdBy: "user",
        creationSource: "web",
      },
    };
    const requestRow: OrchestrationV2ProjectedTurnItem = {
      position: 0,
      visibility: "local",
      sourceThreadId: fixture.threadId,
      sourceItemId: TurnItemId.make("question-item"),
      item: {
        ...fixture.base("question-item", fixture.runId, 1),
        type: "user_input_request",
        requestId,
        questions: [],
        questionAnswer: {
          requestId,
          answers: { q1: "Yes" },
          attachmentsByQuestionId: {},
        },
      },
    };

    const initialInput = {
      visibleTurnItems: renumber([answerRow]),
      optimisticMessages: [],
    };
    const previous = deriveTimelineEntriesFromVisibleTurnItemsWithState(initialInput);
    expect(previous.entries.map((entry) => entry.id)).toEqual([`async-answer:${requestId}`]);

    const prependedInput = {
      visibleTurnItems: renumber([requestRow, answerRow]),
      optimisticMessages: [],
    };
    const next = deriveTimelineEntriesFromVisibleTurnItemsWithState(prependedInput, previous);
    expect(next.entries).toEqual(deriveTimelineEntriesFromVisibleTurnItems(prependedInput));
    expect(next.entries.map((entry) => entry.id)).toEqual(["question-item"]);
  });
});

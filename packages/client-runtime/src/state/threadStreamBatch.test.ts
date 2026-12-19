import { describe, expect, it } from "@effect/vitest";
import {
  EventId,
  MessageId,
  RunId,
  TurnItemId,
  type OrchestrationV2ConversationMessage,
  type OrchestrationV2DomainEvent,
  type OrchestrationV2ResolvedThreadStreamItem,
  type OrchestrationV2TurnItem,
} from "@goat2/contracts";
import * as DateTime from "effect/DateTime";
import * as Option from "effect/Option";

import { getProjectionArrayReplacementIndex } from "./orchestrationV2Projection.ts";
import { v2Now, v2Projection, v2ThreadId } from "./orchestrationV2TestFixtures.ts";
import { EMPTY_ENVIRONMENT_THREAD_STATE, type EnvironmentThreadState } from "./threadState.ts";
import { foldThreadStreamBatch, prepareThreadStreamBatch } from "./threadStreamBatch.ts";

const t1 = DateTime.makeUnsafe("2026-06-20T00:00:01.000Z");
const t2 = DateTime.makeUnsafe("2026-06-20T00:00:02.000Z");
const t3 = DateTime.makeUnsafe("2026-06-20T00:00:03.000Z");

const baseAssistantItem = (
  id: string,
  messageId: string,
  text: string,
  overrides: Partial<Extract<OrchestrationV2TurnItem, { readonly type: "assistant_message" }>> = {},
): Extract<OrchestrationV2TurnItem, { readonly type: "assistant_message" }> => ({
  id: TurnItemId.make(id),
  threadId: v2ThreadId,
  runId: RunId.make("run-1"),
  nodeId: null,
  providerThreadId: null,
  providerTurnId: null,
  nativeItemRef: null,
  parentItemId: null,
  ordinal: 1,
  status: "running",
  title: null,
  startedAt: v2Now,
  completedAt: null,
  updatedAt: t1,
  type: "assistant_message",
  messageId: MessageId.make(messageId),
  text,
  streaming: true,
  ...overrides,
});

const baseAssistantMessage = (
  id: string,
  text: string,
  updatedAt = t1,
): OrchestrationV2ConversationMessage => ({
  id: MessageId.make(id),
  threadId: v2ThreadId,
  runId: RunId.make("run-1"),
  nodeId: null,
  role: "assistant",
  text,
  attachments: [],
  streaming: true,
  createdBy: "agent",
  creationSource: "provider",
  createdAt: v2Now,
  updatedAt,
});

const streamEvent = (
  sequence: number,
  event: OrchestrationV2DomainEvent,
): OrchestrationV2ResolvedThreadStreamItem => ({
  kind: "event",
  sequence,
  event,
});

const initialThreadState = (
  item: OrchestrationV2TurnItem,
  message?: OrchestrationV2ConversationMessage,
): EnvironmentThreadState => ({
  ...EMPTY_ENVIRONMENT_THREAD_STATE,
  status: "live",
  sequence: 1,
  data: Option.some({
    ...v2Projection,
    messages: message ? [message] : [],
    turnItems: [item],
    visibleTurnItems: [
      {
        position: 0,
        visibility: "local",
        sourceThreadId: v2ThreadId,
        sourceItemId: item.id,
        item,
      },
    ],
  }),
});

describe("threadStreamBatch delta coalescing", () => {
  it("coalesces adjacent streaming turn-item text deltas and preserves the O(1) array replacement hint", () => {
    const startItem = baseAssistantItem("item-1", "msg-1", "H", { updatedAt: v2Now });
    const initial = initialThreadState(startItem);
    const items: Array<OrchestrationV2ResolvedThreadStreamItem> = [];
    for (let i = 1; i <= 10; i += 1) {
      const occurredAt = i === 10 ? t3 : t1;
      items.push(
        streamEvent(1 + i, {
          id: EventId.make(`evt-${i}`),
          threadId: v2ThreadId,
          occurredAt,
          type: "turn-item.updated",
          payload: baseAssistantItem("item-1", "msg-1", `H${"e".repeat(i)}`, {
            updatedAt: occurredAt,
          }),
        }),
      );
    }

    const prepared = prepareThreadStreamBatch(items, 1);
    expect(prepared.sequence).toBe(11);
    expect(prepared.items).toHaveLength(1);

    const [result, nextStateOpt] = foldThreadStreamBatch(initial, prepared, false);
    expect(result._tag).toBe("applied");
    expect(Option.isSome(nextStateOpt)).toBe(true);
    const nextProj = Option.getOrNull(Option.getOrThrow(nextStateOpt).data)!;
    const prevProj = Option.getOrNull(initial.data)!;
    expect(nextProj.turnItems[0]).toMatchObject({ text: `H${"e".repeat(10)}` });
    expect(nextProj.updatedAt).toBe(t3);
    // Because 10 deltas coalesced to 1 replacement, the WeakMap replacement hint survives across the whole batch!
    expect(getProjectionArrayReplacementIndex(prevProj.turnItems, nextProj.turnItems)).toBe(0);
    expect(
      getProjectionArrayReplacementIndex(prevProj.visibleTurnItems, nextProj.visibleTurnItems),
    ).toBe(0);
  });

  it("coalesces interleaved (message.updated, turn-item.updated) pairs including textOmitted payloads", () => {
    const startMsg = baseAssistantMessage("msg-1", "A", v2Now);
    const startItem = baseAssistantItem("item-1", "msg-1", "A", { updatedAt: v2Now });
    const initial = initialThreadState(startItem, startMsg);

    const items: Array<OrchestrationV2ResolvedThreadStreamItem> = [];
    let seq = 2;
    for (const [text, at] of [
      ["AB", t1],
      ["ABC", t2],
      ["ABCD", t3],
    ] as const) {
      items.push(
        streamEvent(seq++, {
          id: EventId.make(`m-${seq}`),
          threadId: v2ThreadId,
          occurredAt: at,
          type: "message.updated",
          payload: baseAssistantMessage("msg-1", text, at),
        }),
      );
      items.push(
        streamEvent(seq++, {
          id: EventId.make(`t-${seq}`),
          threadId: v2ThreadId,
          occurredAt: at,
          type: "turn-item.updated",
          payload: {
            ...baseAssistantItem("item-1", "msg-1", "", { updatedAt: at }),
            textOmitted: true as const,
          },
        }),
      );
    }

    const prepared = prepareThreadStreamBatch(items, 1);
    expect(prepared.sequence).toBe(7);
    // 6 interleaved events collapse to [last message.updated, last turn-item.updated]
    expect(prepared.items).toHaveLength(2);

    const [, nextStateOpt] = foldThreadStreamBatch(initial, prepared, false);
    const nextProj = Option.getOrNull(Option.getOrThrow(nextStateOpt).data)!;
    expect(nextProj.messages[0]?.text).toBe("ABCD");
    expect(nextProj.turnItems[0]).toMatchObject({ text: "ABCD" });
    expect(nextProj.updatedAt).toBe(t3);
  });

  it("preserves ordering across non-delta lifecycle barriers, deferredWork, and pinned textOmitted messages", () => {
    const items: Array<OrchestrationV2ResolvedThreadStreamItem> = [
      // message.updated pinned by a kept textOmitted turn-item.updated when no later turn-item supersedes it
      streamEvent(2, {
        id: EventId.make("m-1"),
        threadId: v2ThreadId,
        occurredAt: t1,
        type: "message.updated",
        payload: baseAssistantMessage("msg-1", "First", t1),
      }),
      streamEvent(3, {
        id: EventId.make("t-1"),
        threadId: v2ThreadId,
        occurredAt: t1,
        type: "turn-item.updated",
        payload: {
          ...baseAssistantItem("item-1", "msg-1", "", { updatedAt: t1 }),
          textOmitted: true as const,
        },
      }),
      streamEvent(4, {
        id: EventId.make("m-2"),
        threadId: v2ThreadId,
        occurredAt: t2,
        type: "message.updated",
        payload: baseAssistantMessage("msg-1", "Second", t2),
      }),
      // Barrier: synchronized splits contiguous runs
      { kind: "synchronized" },
      // Earlier turn-item carrying deferredWork must not be dropped by a later update omitting deferredWork
      streamEvent(5, {
        id: EventId.make("t-def-1"),
        threadId: v2ThreadId,
        occurredAt: t2,
        type: "turn-item.updated",
        payload: {
          ...baseAssistantItem("item-2", "msg-2", "A", { ordinal: 2, updatedAt: t2 }),
          deferredWork: { cursor: "c1" as never, itemCount: 2 as never, lastOrdinal: 1 as never },
        },
      }),
      streamEvent(6, {
        id: EventId.make("t-def-2"),
        threadId: v2ThreadId,
        occurredAt: t3,
        type: "turn-item.updated",
        payload: baseAssistantItem("item-2", "msg-2", "AB", { ordinal: 2, updatedAt: t3 }),
      }),
    ];

    const prepared = prepareThreadStreamBatch(items, 1);
    // All 6 items must be preserved (m-1 pinned by t-1's textOmitted; t-def-1 carries deferredWork)
    expect(prepared.items).toHaveLength(6);
  });

  it("preserves first-insert order, partial-timeline watermarks across A->B->A, and first deferredWork cursor", () => {
    const emptyPartial: EnvironmentThreadState = {
      ...EMPTY_ENVIRONMENT_THREAD_STATE,
      status: "live",
      sequence: 1,
      history: {
        historyCursor: "cursor-0",
        hasMoreHistory: true,
        loading: false,
        error: null,
        expanded: false,
        latestLocalTurnOrdinal: 0,
      },
      data: Option.some({
        ...v2Projection,
        messages: [],
        turnItems: [],
        visibleTurnItems: [],
      }),
    };

    const a1 = baseAssistantItem("item-a", "msg-a", "A1", {
      runId: null,
      ordinal: 1,
      updatedAt: t1,
    });
    const b1 = baseAssistantItem("item-b", "msg-b", "B1", {
      runId: null,
      ordinal: 2,
      updatedAt: t2,
    });
    const a2 = baseAssistantItem("item-a", "msg-a", "A2", {
      runId: null,
      ordinal: 1,
      updatedAt: t3,
    });

    const partialPrepared = prepareThreadStreamBatch(
      [
        streamEvent(2, {
          id: EventId.make("e-a1"),
          threadId: v2ThreadId,
          occurredAt: t1,
          type: "turn-item.updated",
          payload: a1,
        }),
        streamEvent(3, {
          id: EventId.make("e-b1"),
          threadId: v2ThreadId,
          occurredAt: t2,
          type: "turn-item.updated",
          payload: b1,
        }),
        streamEvent(4, {
          id: EventId.make("e-a2"),
          threadId: v2ThreadId,
          occurredAt: t3,
          type: "turn-item.updated",
          payload: a2,
        }),
      ],
      1,
    );
    const [, partialNext] = foldThreadStreamBatch(emptyPartial, partialPrepared, false);
    const partialProj = Option.getOrNull(Option.getOrThrow(partialNext).data)!;
    expect(partialProj.turnItems.map((item) => [item.id, item.type === "assistant_message" ? item.text : null])).toEqual([
      ["item-a", "A2"],
      ["item-b", "B1"],
    ]);

    // Successive different deferredWork cursors keep the first cursor (matches sequential fold).
    const deferredPrepared = prepareThreadStreamBatch(
      [
        streamEvent(2, {
          id: EventId.make("d-1"),
          threadId: v2ThreadId,
          occurredAt: t1,
          type: "turn-item.updated",
          payload: {
            ...baseAssistantItem("item-d", "msg-d", "D1", { ordinal: 1, updatedAt: t1 }),
            deferredWork: { cursor: "first" as never, itemCount: 1 as never, lastOrdinal: 1 as never },
          },
        }),
        streamEvent(3, {
          id: EventId.make("d-2"),
          threadId: v2ThreadId,
          occurredAt: t2,
          type: "turn-item.updated",
          payload: {
            ...baseAssistantItem("item-d", "msg-d", "D2", { ordinal: 1, updatedAt: t2 }),
            deferredWork: { cursor: "second" as never, itemCount: 2 as never, lastOrdinal: 2 as never },
          },
        }),
      ],
      1,
    );
    const [, deferredNext] = foldThreadStreamBatch(
      { ...EMPTY_ENVIRONMENT_THREAD_STATE, status: "live", sequence: 1, data: Option.some(v2Projection) },
      deferredPrepared,
      false,
    );
    const deferredProj = Option.getOrNull(Option.getOrThrow(deferredNext).data)!;
    expect(deferredProj.turnItems[0]).toMatchObject({
      text: "D2",
      deferredWork: { cursor: "first", itemCount: 1, lastOrdinal: 1 },
    });
  });
});

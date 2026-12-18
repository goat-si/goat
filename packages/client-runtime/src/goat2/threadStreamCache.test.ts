import { describe, expect, it } from "@effect/vitest";
import { vi } from "vite-plus/test";
import * as Schema from "effect/Schema";
import {
  OrchestrationV2ConversationMessage,
  OrchestrationV2TurnItem,
} from "@goat2/contracts";
import type { LogLine, TurnItem } from "@goat2/contracts-rs";

const schemaSpy = vi.hoisted(() => ({
  syncCompileCount: 0,
  optionCompileCount: 0,
}));
vi.mock("effect/Schema", async (importOriginal) => {
  const actual = await importOriginal<typeof import("effect/Schema")>();
  return {
    ...actual,
    decodeUnknownSync: ((...args: Parameters<typeof actual.decodeUnknownSync>) => {
      schemaSpy.syncCompileCount += 1;
      return actual.decodeUnknownSync(...args);
    }) as typeof actual.decodeUnknownSync,
    decodeUnknownOption: ((...args: Parameters<typeof actual.decodeUnknownOption>) => {
      schemaSpy.optionCompileCount += 1;
      return actual.decodeUnknownOption(...args);
    }) as typeof actual.decodeUnknownOption,
  };
});
import {
  applyItemStarted,
  applyTextAppend,
  applyThreadCaughtUp,
  applyThreadEvent,
  applyThreadEvents,
  emptyThreadState,
  projectGoat2Thread,
  type Goat2ThreadState,
} from "./threadProjection.ts";
import {
  createIncrementalThreadStreamCache,
  findProjectedItem,
  findProjectedMessage,
} from "./threadStreamCache.ts";

const AT = "2026-11-01T00:00:00.000Z";
const AT2 = "2026-11-01T00:01:00.000Z";
const TID = "t-cache";

const baseItem = (id: string, ordinal: number, runId: string | null, status = "running") => ({
  id,
  threadId: TID,
  runId,
  providerThreadId: null,
  providerTurnId: null,
  nativeItemRef: null,
  parentItemId: null,
  ordinal,
  status,
  title: null,
  startedAt: AT,
  completedAt: status === "completed" ? AT2 : null,
  updatedAt: status === "completed" ? AT2 : AT,
});

const makeLine = <T extends LogLine["type"]>(
  seq: number,
  body: Extract<LogLine, { type: T }>,
): LogLine => ({ ...body, v: 1, seq, at: body.at ?? AT });

const assertEntryParity = (
  state: Goat2ThreadState,
  entry: ReturnType<ReturnType<typeof createIncrementalThreadStreamCache>["projectItemStarted"]>,
  rawId: string,
  runId: string | null,
) => {
  const full = projectGoat2Thread(state);
  const expectedItem = findProjectedItem(full.turnItems, rawId, runId);
  expect(entry).not.toBeNull();
  expect(entry!.item).toEqual(expectedItem);
  const expectedMsg =
    expectedItem !== undefined && expectedItem.type === "assistant_message"
      ? findProjectedMessage(full.messages, expectedItem)
      : undefined;
  expect(entry!.message).toEqual(expectedMsg);
};

describe("IncrementalThreadStreamCache parity with projectGoat2Thread", () => {
  it("matches projectGoat2Thread across item_started, text_append, toolOutput, item.completed, and cross-run ID reuse", () => {
    const cache = createIncrementalThreadStreamCache(TID);
    let state = applyThreadEvents(emptyThreadState(TID), TID, [
      makeLine(1, {
        type: "thread.created",
        kind: "human",
        title: "Parity Test",
        projectId: "proj-1",
        botId: null,
        parent: null,
        engine: {
          providerInstanceId: "codex",
          modelSelection: { instanceId: "codex", model: "gpt-5" },
          runtimeMode: "auto",
          cwd: "/repo/parity",
        },
        followUpMode: "steer",
        v: 1,
        seq: 1,
        at: AT,
      }),
      makeLine(2, { type: "run.started", runId: "run-1", generation: 1, engineRef: null, inputIds: [], v: 1, seq: 2, at: AT }),
    ]);
    state = applyThreadCaughtUp(state, {
      type: "thread_caught_up",
      subId: "s",
      threadId: TID,
      cursor: { epoch: "ep-1", seq: 2 },
    });
    cache.sync(state, projectGoat2Thread(state));

    // 1. Reasoning item: item_started -> text_append -> item.completed
    const r1Start: TurnItem = {
      ...baseItem("reason-1", 1, "run-1", "running"),
      type: "reasoning",
      text: "",
      streaming: true,
    } as TurnItem;
    state = applyItemStarted(state, { type: "item_started", subId: "s", threadId: TID, item: r1Start });
    assertEntryParity(state, cache.projectItemStarted(state, r1Start), "reason-1", "run-1");

    state = applyTextAppend(state, {
      type: "text_append",
      subId: "s",
      threadId: TID,
      itemId: "reason-1",
      offset: 0,
      streamKind: "reasoning_text",
      text: "Thinking...",
    }).state;
    const flushedReason = cache.flushDirty(state, new Set(["reason-1"]));
    expect(flushedReason).toHaveLength(1);
    assertEntryParity(state, flushedReason[0]!, "reason-1", "run-1");

    const r1Done: TurnItem = {
      ...baseItem("reason-1", 1, "run-1", "completed"),
      type: "reasoning",
      text: "Thinking complete.",
      streaming: false,
    } as TurnItem;
    state = applyThreadEvent(state, {
      type: "thread_event",
      subId: "s",
      threadId: TID,
      line: makeLine(3, { type: "item.completed", runId: "run-1", item: r1Done, engineLocator: null, v: 1, seq: 3, at: AT2 }),
    });
    assertEntryParity(state, cache.projectItemCompleted(state, "run-1", r1Done), "reason-1", "run-1");

    // 2. Command execution with streamed toolOutput before item.completed (output omitted on item -> overlay)
    const cmdStart: TurnItem = {
      ...baseItem("shared-id", 2, "run-1", "running"),
      type: "command_execution",
      input: "ls -la",
    } as TurnItem;
    state = applyItemStarted(state, { type: "item_started", subId: "s", threadId: TID, item: cmdStart });
    assertEntryParity(state, cache.projectItemStarted(state, cmdStart), "shared-id", "run-1");

    state = applyTextAppend(state, {
      type: "text_append",
      subId: "s",
      threadId: TID,
      itemId: "shared-id",
      offset: 0,
      streamKind: "command_output",
      text: "file1.ts\n",
    }).state;
    const flushedCmd = cache.flushDirty(state, new Set(["shared-id"]));
    expect(flushedCmd).toHaveLength(1);
    assertEntryParity(state, flushedCmd[0]!, "shared-id", "run-1");

    const cmdDone: TurnItem = {
      ...baseItem("shared-id", 2, "run-1", "completed"),
      type: "command_execution",
      input: "ls -la",
      exitCode: 0,
    } as TurnItem;
    state = applyThreadEvent(state, {
      type: "thread_event",
      subId: "s",
      threadId: TID,
      line: makeLine(4, { type: "item.completed", runId: "run-1", item: cmdDone, engineLocator: null, v: 1, seq: 4, at: AT2 }),
    });
    const cmdDoneEntry = cache.projectItemCompleted(state, "run-1", cmdDone);
    assertEntryParity(state, cmdDoneEntry, "shared-id", "run-1");
    expect(cmdDoneEntry!.item.type === "command_execution" ? cmdDoneEntry!.item.output : null).toBe("file1.ts\n");

    // 3. Dynamic tool: item_started -> repeated item_started -> item.completed
    const dtStart: TurnItem = {
      ...baseItem("dt-1", 3, "run-1", "running"),
      type: "dynamic_tool",
      toolName: "search",
      input: { q: "goat" },
    } as TurnItem;
    state = applyItemStarted(state, { type: "item_started", subId: "s", threadId: TID, item: dtStart });
    assertEntryParity(state, cache.projectItemStarted(state, dtStart), "dt-1", "run-1");

    const dtDone: TurnItem = {
      ...baseItem("dt-1", 3, "run-1", "completed"),
      type: "dynamic_tool",
      toolName: "search",
      input: { q: "goat" },
      output: { hits: 3 },
    } as TurnItem;
    state = applyThreadEvent(state, {
      type: "thread_event",
      subId: "s",
      threadId: TID,
      line: makeLine(5, { type: "item.completed", runId: "run-1", item: dtDone, engineLocator: null, v: 1, seq: 5, at: AT2 }),
    });
    assertEntryParity(state, cache.projectItemCompleted(state, "run-1", dtDone), "dt-1", "run-1");

    // 4. Assistant message with messageId !== id, pure text_append BEFORE item_started, then item_started, then item.completed
    state = applyTextAppend(state, {
      type: "text_append",
      subId: "s",
      threadId: TID,
      itemId: "ans-1",
      offset: 0,
      text: "Hello ",
    }).state;
    const pureFlush = cache.flushDirty(state, new Set(["ans-1"]));
    expect(pureFlush).toHaveLength(1);
    assertEntryParity(state, pureFlush[0]!, "ans-1", "run-1");

    const ansStart: TurnItem = {
      ...baseItem("ans-1", 4, "run-1", "running"),
      type: "assistant_message",
      messageId: "msg-custom-1",
      text: "",
      streaming: true,
    } as TurnItem;
    state = applyItemStarted(state, { type: "item_started", subId: "s", threadId: TID, item: ansStart });
    const ansStartEntry = cache.projectItemStarted(state, ansStart);
    assertEntryParity(state, ansStartEntry, "ans-1", "run-1");
    expect(ansStartEntry!.message?.id).toBe("msg-custom-1");

    const ansDone: TurnItem = {
      ...baseItem("ans-1", 4, "run-1", "completed"),
      type: "assistant_message",
      messageId: "msg-custom-1",
      text: "Hello world!",
      streaming: false,
    } as TurnItem;
    state = applyThreadEvent(state, {
      type: "thread_event",
      subId: "s",
      threadId: TID,
      line: makeLine(6, { type: "item.completed", runId: "run-1", item: ansDone, engineLocator: null, v: 1, seq: 6, at: AT2 }),
    });
    const ansDoneEntry = cache.projectItemCompleted(state, "run-1", ansDone);
    assertEntryParity(state, ansDoneEntry, "ans-1", "run-1");
    expect(ansDoneEntry!.message?.id).toBe("msg-custom-1");

    // 5. Run 2 starts and REUSES raw item IDs ("shared-id" and "ans-1" with same "msg-custom-1")!
    state = applyThreadEvents(state, TID, [
      makeLine(7, { type: "run.finished", runId: "run-1", outcome: "completed", v: 1, seq: 7, at: AT2 }),
      makeLine(8, { type: "run.started", runId: "run-2", generation: 2, engineRef: null, inputIds: [], v: 1, seq: 8, at: AT2 }),
    ]);
    cache.sync(state, projectGoat2Thread(state));

    const r2CmdStart: TurnItem = {
      ...baseItem("shared-id", 5, "run-2", "running"),
      type: "command_execution",
      input: "pwd",
    } as TurnItem;
    state = applyItemStarted(state, { type: "item_started", subId: "s", threadId: TID, item: r2CmdStart });
    const r2CmdStartEntry = cache.projectItemStarted(state, r2CmdStart);
    assertEntryParity(state, r2CmdStartEntry, "shared-id", "run-2");
    expect(r2CmdStartEntry!.item.id).toBe("goat2-run:run-2:shared-id");

    const r2CmdDone: TurnItem = {
      ...baseItem("shared-id", 5, "run-2", "completed"),
      type: "command_execution",
      input: "pwd",
      output: "/repo/parity\n",
      exitCode: 0,
    } as TurnItem;
    state = applyThreadEvent(state, {
      type: "thread_event",
      subId: "s",
      threadId: TID,
      line: makeLine(9, { type: "item.completed", runId: "run-2", item: r2CmdDone, engineLocator: null, v: 1, seq: 9, at: AT2 }),
    });
    const r2CmdDoneEntry = cache.projectItemCompleted(state, "run-2", r2CmdDone);
    assertEntryParity(state, r2CmdDoneEntry, "shared-id", "run-2");
    expect(r2CmdDoneEntry!.item.id).toBe("goat2-run:run-2:shared-id");

    const r2AnsStart: TurnItem = {
      ...baseItem("ans-1", 6, "run-2", "running"),
      type: "assistant_message",
      messageId: "msg-custom-1",
      text: "Run 2 partial",
      streaming: true,
    } as TurnItem;
    state = applyItemStarted(state, { type: "item_started", subId: "s", threadId: TID, item: r2AnsStart });
    const r2AnsStartEntry = cache.projectItemStarted(state, r2AnsStart);
    assertEntryParity(state, r2AnsStartEntry, "ans-1", "run-2");
    expect(r2AnsStartEntry!.item.id).toBe("goat2-run:run-2:ans-1");
    expect(r2AnsStartEntry!.message?.id).toBe("goat2-run:run-2:ans-1");

    // Re-sync mid-stream (e.g., reconnect / loadEarlier / child-card snapshot) when Run 2 reuses Run 1's messageId:
    // cache must stay bound to Run 2's scoped message ID, never Run 1's historical message ID.
    cache.sync(state, projectGoat2Thread(state));
    state = applyTextAppend(state, {
      type: "text_append",
      subId: "s",
      threadId: TID,
      itemId: "ans-1",
      offset: "Run 2 partial".length,
      streamKind: "assistant_text",
      text: " + delta",
    }).state;
    const r2ResyncedDelta = cache.flushDirty(state, new Set(["ans-1"]));
    expect(r2ResyncedDelta).toHaveLength(1);
    assertEntryParity(state, r2ResyncedDelta[0]!, "ans-1", "run-2");
    expect(r2ResyncedDelta[0]!.message?.id).toBe("goat2-run:run-2:ans-1");

    const r2AnsDone: TurnItem = {
      ...baseItem("ans-1", 6, "run-2", "completed"),
      type: "assistant_message",
      messageId: "msg-custom-1",
      text: "Run 2 final",
      streaming: false,
    } as TurnItem;
    state = applyThreadEvent(state, {
      type: "thread_event",
      subId: "s",
      threadId: TID,
      line: makeLine(10, { type: "item.completed", runId: "run-2", item: r2AnsDone, engineLocator: null, v: 1, seq: 10, at: AT2 }),
    });
    const r2AnsDoneEntry = cache.projectItemCompleted(state, "run-2", r2AnsDone);
    assertEntryParity(state, r2AnsDoneEntry, "ans-1", "run-2");
    expect(r2AnsDoneEntry!.item.id).toBe("goat2-run:run-2:ans-1");
    expect(r2AnsDoneEntry!.message?.id).toBe("goat2-run:run-2:ans-1");

    // Re-sync after completion must also map completedMsgIds to Run 2's scoped message ID.
    cache.sync(state, projectGoat2Thread(state));
    const r2AnsReplay = cache.projectItemCompleted(state, "run-2", r2AnsDone);
    expect(r2AnsReplay?.message?.id).toBe("goat2-run:run-2:ans-1");
  });

  it("never calls unhoisted Schema.decodeUnknownOption or Schema.decodeUnknownSync on hot streaming paths", () => {
    const cache = createIncrementalThreadStreamCache(TID);
    let state = applyThreadEvents(emptyThreadState(TID), TID, [
      makeLine(1, {
        type: "thread.created",
        kind: "human",
        title: "Hoist Test",
        projectId: "proj-1",
        botId: null,
        parent: null,
        engine: {
          providerInstanceId: "codex",
          modelSelection: { instanceId: "codex", model: "gpt-5" },
          runtimeMode: "auto",
          cwd: "/repo/hoist",
        },
        followUpMode: "steer",
        v: 1,
        seq: 1,
        at: AT,
      }),
      makeLine(2, {
        type: "run.started",
        runId: "run-1",
        generation: 1,
        engineRef: null,
        inputIds: [],
        v: 1,
        seq: 2,
        at: AT,
      }),
    ]);
    state = applyThreadCaughtUp(state, {
      type: "thread_caught_up",
      subId: "s",
      threadId: TID,
      cursor: { epoch: "ep-1", seq: 2 },
    });
    cache.sync(state, projectGoat2Thread(state));

    const syncBefore = schemaSpy.syncCompileCount;
    const optionBefore = schemaSpy.optionCompileCount;

    // Pure streaming text_append before item_started
    state = applyTextAppend(state, {
      type: "text_append",
      subId: "s",
      threadId: TID,
      itemId: "pure-ans",
      offset: 0,
      streamKind: "assistant_text",
      text: "Hello",
    }).state;
    const pureEntries = cache.flushDirty(state, new Set(["pure-ans"]));
    expect(pureEntries).toHaveLength(1);

    // item_started for assistant_message
    const ansStart: TurnItem = {
      ...baseItem("ans-started", 2, "run-1", "running"),
      type: "assistant_message",
      messageId: "msg-started",
      text: "Hi",
      streaming: true,
    } as TurnItem;
    state = applyItemStarted(state, { type: "item_started", subId: "s", threadId: TID, item: ansStart });
    const startedEntry = cache.projectItemStarted(state, ansStart);
    expect(startedEntry?.message?.id).toBe("msg-started");

    // item.completed for assistant_message
    const ansDone: TurnItem = {
      ...baseItem("ans-started", 2, "run-1", "completed"),
      type: "assistant_message",
      messageId: "msg-started",
      text: "Hi there!",
      streaming: false,
    } as TurnItem;
    state = applyThreadEvent(state, {
      type: "thread_event",
      subId: "s",
      threadId: TID,
      line: makeLine(3, {
        type: "item.completed",
        runId: "run-1",
        item: ansDone,
        engineLocator: null,
        v: 1,
        seq: 3,
        at: AT2,
      }),
    });
    const completedEntry = cache.projectItemCompleted(state, "run-1", ansDone);
    expect(completedEntry?.message?.text).toBe("Hi there!");

    expect(schemaSpy.optionCompileCount - optionBefore).toBe(0);
    expect(schemaSpy.syncCompileCount - syncBefore).toBe(0);

    // Verify schema round-trip validity of every structurally built item and message
    for (const entry of [pureEntries[0]!, startedEntry!, completedEntry!]) {
      const encodedItem = Schema.encodeSync(OrchestrationV2TurnItem)(entry.item);
      expect(Schema.decodeUnknownSync(OrchestrationV2TurnItem)(encodedItem)).toEqual(entry.item);
      if (entry.message !== undefined) {
        const encodedMsg = Schema.encodeSync(OrchestrationV2ConversationMessage)(entry.message);
        expect(Schema.decodeUnknownSync(OrchestrationV2ConversationMessage)(encodedMsg)).toEqual(
          entry.message,
        );
      }
    }

    // Malformed non-string streaming payloads must be dropped cleanly (parity with Schema decoder)
    const malformedState: Goat2ThreadState = {
      ...state,
      streaming: { ...state.streaming, "bad-null": null as unknown as string },
      toolOutput: {
        ...state.toolOutput,
        "bad-num": { kind: "command_output", text: 42 as unknown as string },
      },
    };
    expect(cache.flushDirty(malformedState, new Set(["bad-null", "bad-num"]))).toEqual([]);
  });
});

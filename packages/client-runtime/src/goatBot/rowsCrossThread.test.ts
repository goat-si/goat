import {
  ChatAttachmentId,
  EnvironmentId,
  MessageId,
  RunId,
  MemoryId,
  MemorySpaceId,
  type OrchestrationV2ProjectedTurnItem,
  type OrchestrationV2TurnItem,
  OrchestrationV2TurnItemJson,
  ThreadId,
  TurnItemId,
} from "@goat2/contracts";
import * as DateTime from "effect/DateTime";
import * as Schema from "effect/Schema";
import { describe, expect, it } from "vite-plus/test";

import {
  buildGoatBotTimeline,
  goatBotConversationPreview,
  goatBotReplyingSince,
  type GoatBotItemReaders,
  type GoatBotMessagePresentation,
  type GoatBotPendingInput,
  type GoatBotRow,
  type GoatBotTaskCard,
} from "./rows.ts";
import { goatBotItemReaders } from "./readers.ts";

const decodeTurnItem = Schema.decodeUnknownSync(OrchestrationV2TurnItemJson);
const threadId = ThreadId.make("thread-bot");

function base(id: string, at: string) {
  const time = DateTime.makeUnsafe(at);
  return {
    id: TurnItemId.make(id),
    threadId,
    runId: null,
    nodeId: null,
    providerThreadId: null,
    providerTurnId: null,
    nativeItemRef: null,
    parentItemId: null,
    ordinal: 0,
    status: "completed" as const,
    title: null,
    startedAt: time,
    completedAt: time,
    updatedAt: time,
  };
}

const user = (id: string, at: string, text: string) =>
  ({
    ...base(id, at),
    type: "user_message",
    messageId: MessageId.make(`m-${id}`),
    inputIntent: "turn_start",
    text,
    attachments: [],
    createdBy: "user",
    creationSource: "web",
  }) satisfies OrchestrationV2TurnItem;

const bot = (id: string, at: string, text: string, streaming = false) =>
  ({
    ...base(id, at),
    type: "assistant_message",
    messageId: MessageId.make(`m-${id}`),
    text,
    streaming,
  }) satisfies OrchestrationV2TurnItem;

function rowsOf(items: ReadonlyArray<OrchestrationV2TurnItem>): OrchestrationV2ProjectedTurnItem[] {
  return items.map((item, position) => ({
    position,
    visibility: "local",
    sourceThreadId: threadId,
    sourceItemId: item.id,
    item,
  }));
}

function card(key: string, revision: number, statusLabel = "Working"): GoatBotTaskCard {
  return {
    key,
    revision,
    updatedAt: "2026-10-12T12:01:00Z",
    title: `Task ${key}`,
    statusLabel,
    tone: "active",
    sourceLabel: null,
    summary: null,
    attentionLabel: null,
    pullRequests: [],
    target: {
      kind: "thread",
      environmentId: EnvironmentId.make("env"),
      threadId: ThreadId.make(`worker-${key}`),
    },
  };
}

function readers(
  messages: Record<string, GoatBotMessagePresentation> = {},
  cards: Record<string, GoatBotTaskCard> = {},
): GoatBotItemReaders {
  return {
    message: (item) => messages[item.id] ?? null,
    taskCard: (item) => cards[item.id] ?? null,
  };
}


it("omits cross-thread inputs from bot chat", () => {
  const at = "2026-10-12T12:00:00Z";
  const rows = buildGoatBotTimeline({
    visibleTurnItems: rowsOf([
      user("person", at, "hello"),
      user("report", at, "<remote_reports>report</remote_reports>"),
      { ...user("agent", at, "wake"), createdBy: "agent" },
      { ...user("sender", at, "child"), senderThreadId: ThreadId.make("child") },
      { ...user("peer", at, '[GOAT: the agent in GOAT thread "t-9" on linked environment "mac" sent this message, not the user.]\n\nhi'), creationSource: "provider" },
    ]),
    pendingInputs: [], readers: readers(),
  });
  expect(rows.find((row) => row.kind === "event" && row.id === "peer")).toMatchObject({ text: "Update from another thread" });
  expect(rows.filter((row) => row.kind === "user").map((row) => row.id)).toEqual(["person"]);
});


it("keeps every reply's render key when its run finishes, also with earlier replies in the run", () => {
  const at = "2026-10-12T12:00:00Z";
  const runId = RunId.make("run-1");
  const keys = (items: OrchestrationV2TurnItem[]) => buildGoatBotTimeline({
    visibleTurnItems: rowsOf(items), pendingInputs: [], readers: readers(),
  }).flatMap((entry) => (entry.kind === "bot" ? [entry.renderKey] : []));
  const ack = { ...bot("user-notified:41", at, "On it."), runId };
  const streaming = keys([ack, { ...bot("stream", at, "answer", true), runId }]);
  const finished = keys([ack, { ...bot("user-notified:42", at, "answer"), runId }]);
  expect(streaming).toEqual(finished);
  expect(new Set(streaming).size).toBe(2);
  // A later reply of the same run takes a new key; the two before it keep theirs.
  const later = keys([ack, { ...bot("user-notified:42", at, "answer"), runId }, { ...bot("user-notified:43", at, "more"), runId }]);
  expect(later.slice(0, 2)).toEqual(finished);
  expect(new Set(later).size).toBe(3);
  // A reply outside any run keeps its item id.
  expect(keys([bot("solo", at, "hello")])).toEqual(["solo"]);
});

it("shows system deliveries as compact events and leaves the same human text alone", () => {
  const at = "2026-10-12T12:00:00Z";
  const delivery = "Decision answered: Layout\nDecision id: pending:thread:ask_1\nAnswer:\n- Layout: Single line\n- Scope: Mobile too\nAnswered by: the person";
  const rows = buildGoatBotTimeline({
    visibleTurnItems: rowsOf([
      user("mine", at, delivery),
      { ...user("answer", at, delivery), createdBy: "system" },
      { ...user("tool", at, "[GOAT: this message came through GOAT's tools, not from the user typing in this chat.]\n\n<goat_skill name=\"review\">private</goat_skill>"), createdBy: "system" },
      { ...user("relay", at, "raw report"), createdBy: "agent", senderThreadId: threadId },
    ]),
    pendingInputs: [], readers: readers(),
  });
  expect(rows.flatMap((row) => row.kind === "user" ? [row.text] : [])).toEqual([delivery]);
  expect(rows.flatMap((row) => row.kind === "event" ? [row.text] : [])).toEqual([
    "Answered · Single line · Mobile too", "Update from another thread", "Update from another thread",
  ]);
});

it("never copies a main chat answer or agent notice into a task sharing that history", () => {
  const at = "2026-10-12T12:00:00Z";
  const visibleTurnItems = rowsOf([
    { ...user("answer", at, "Decision answered: Detail\nDecision id: decision:t:r\nAnswer: Main only\nAnswered by: the person"), createdBy: "system" },
    { ...user("agent", at, "update"), createdBy: "agent" },
  ]);
  const input = { visibleTurnItems, pendingInputs: [], readers: readers() };
  expect(buildGoatBotTimeline(input).filter((row) => row.kind === "event")).toHaveLength(2);
  expect(buildGoatBotTimeline({ ...input, taskId: "unrelated" })).toEqual([]);
});

it("retains a linked-agent note verbatim when pasted by a person", () => {
  const text = '[GOAT: the agent in GOAT thread "t-9" on linked environment "mac" sent this message, not the user.]\n\nhi';
  const rows = buildGoatBotTimeline({
    visibleTurnItems: rowsOf([user("paste", "2026-10-12T12:00:00Z", text)]),
    pendingInputs: [], readers: readers(),
  });
  expect(rows.filter((row) => row.kind !== "day")).toMatchObject([{ kind: "user", id: "paste", text }]);
});

import {
  type OrchestrationV2ProjectedTurnItem,
  OrchestrationV2TurnItemJson,
} from "@goat2/contracts";
import * as Schema from "effect/Schema";
import { describe, expect, it } from "vite-plus/test";

import { createGoatBotTimelineHold } from "../state/threadDetail.ts";
import { goatBotActivityTask } from "./activity.ts";
import { goatBotItemReaders } from "./readers.ts";
import { buildGoatBotTimeline, goatBotReplyingSince, type GoatBotRow } from "./rows.ts";

// The bot timeline is built from items held through streamed reply text; each streaming reply's
// row reads its live text on its own. Built that way it must show exactly what the raw items show.

const decodeTurnItem = Schema.decodeUnknownSync(OrchestrationV2TurnItemJson);
const at = "2026-10-28T12:00:00.000Z";
const meta = { conversationId: "conv-1", originKind: "goat" };

let tick = 0;
/** Each streamed update stamps a new updatedAt, as the server does; a finished item keeps its own. */
const updatedAt = (streaming: boolean) =>
  streaming ? new Date(Date.parse(at) + ++tick * 1000).toISOString() : at;

function base(id: string, ordinal: number) {
  return {
    id,
    threadId: "thread-bot",
    runId: "run-1",
    nodeId: null,
    providerThreadId: null,
    providerTurnId: null,
    nativeItemRef: null,
    parentItemId: null,
    ordinal,
    status: "completed",
    title: null,
    startedAt: at,
    completedAt: at,
    updatedAt: at,
  };
}

function userJson(channel: boolean) {
  return {
    ...base("in", 0),
    type: "user_message",
    messageId: "m-in",
    inputIntent: "turn_start",
    text: "Check the disks",
    attachments: [],
    createdBy: "user",
    creationSource: "web",
    ...(channel ? { channel: { ...meta, kind: "inbound", inputId: "in-1", readAt: at } } : {}),
  };
}

function replyJson(
  id: string,
  ordinal: number,
  text: string,
  streaming: boolean,
  extra: { readonly channel?: object; readonly startedAt?: string | null } = {},
) {
  return {
    ...base(id, ordinal),
    status: streaming ? "running" : "completed",
    completedAt: streaming ? null : at,
    updatedAt: updatedAt(streaming),
    ...(extra.startedAt === undefined ? {} : { startedAt: extra.startedAt }),
    type: "assistant_message",
    messageId: `m-${id}`,
    text,
    streaming,
    ...(extra.channel === undefined ? {} : { channel: extra.channel }),
  };
}

function reasoningJson(text: string, streaming: boolean) {
  return {
    ...base("think", 1),
    status: streaming ? "running" : "completed",
    completedAt: streaming ? null : at,
    updatedAt: updatedAt(streaming),
    type: "reasoning",
    text,
    streaming,
  };
}

const ack = {
  ...base("ack", 1),
  type: "assistant_message",
  messageId: "m-ack",
  text: "Checking now.",
  streaming: false,
  channel: { ...meta, kind: "receipt", inReplyToInputId: "in-1", taskId: "task-1" },
};

const chip = {
  ...base("card", 2),
  type: "notification",
  source: { kind: "background_task" },
  outcome: "updated",
  summary: "Work updated",
  ledgerTask: {
    taskId: "task-1",
    conversationId: "conv-1",
    taskVersion: 1,
    title: "Check the disks",
    status: "running",
    originKind: "goat",
    requesterLabel: "Jun",
    createdAt: at,
    updatedAt: at,
    summary: "Copying files",
    openQuestionCount: 0,
  },
};

// The store keeps an unchanged row's object across updates; only a replaced row is new.
const rowCache = new Map<string, OrchestrationV2ProjectedTurnItem>();
function projected(items: ReadonlyArray<object>): OrchestrationV2ProjectedTurnItem[] {
  return items.map((json, position) => {
    const key = `${position}:${JSON.stringify(json)}`;
    const cached = rowCache.get(key);
    if (cached !== undefined) return cached;
    const item = decodeTurnItem(json);
    const row = {
      position,
      visibility: "local" as const,
      sourceThreadId: item.threadId,
      sourceItemId: item.id,
      item,
    };
    rowCache.set(key, row);
    return row;
  });
}

const timeline = (visibleTurnItems: ReadonlyArray<OrchestrationV2ProjectedTurnItem>) =>
  buildGoatBotTimeline({
    visibleTurnItems,
    pendingInputs: [],
    readers: goatBotItemReaders,
    taskId: null,
    conversationOnly: true,
    answerReferences: true,
  });

/** What a streaming reply's row shows: its row with the text it reads live from the raw items. */
function withLiveText(
  rows: ReadonlyArray<GoatBotRow>,
  held: ReadonlyArray<OrchestrationV2ProjectedTurnItem>,
  raw: ReadonlyArray<OrchestrationV2ProjectedTurnItem>,
): GoatBotRow[] {
  const streaming = new Set<string>(
    held.flatMap(({ item }) =>
      item.type === "assistant_message" && item.streaming ? [item.id] : [],
    ),
  );
  return rows.map((row) => {
    if (row.kind !== "bot" || !streaming.has(row.id)) return row;
    const live = raw.findLast(({ item }) => item.id === row.id)?.item;
    return live?.type === "assistant_message" ? { ...row, text: live.text } : row;
  });
}

/**
 * Plays the steps through one hold and checks each against the raw items. Returns, per step,
 * whether the held items moved (the timeline is rebuilt only then).
 */
function play(steps: ReadonlyArray<ReadonlyArray<object>>): boolean[] {
  const hold = createGoatBotTimelineHold();
  let previous: ReadonlyArray<OrchestrationV2ProjectedTurnItem> | null = null;
  return steps.map((step) => {
    const raw = projected(step);
    const held = hold(raw);
    expect(withLiveText(timeline(held), held, raw)).toEqual(timeline(raw));
    expect(goatBotReplyingSince({ visibleTurnItems: held, readers: goatBotItemReaders })).toBe(
      goatBotReplyingSince({ visibleTurnItems: raw, readers: goatBotItemReaders }),
    );
    expect(goatBotActivityTask({ visibleTurnItems: held, readers: goatBotItemReaders })).toEqual(
      goatBotActivityTask({ visibleTurnItems: raw, readers: goatBotItemReaders }),
    );
    const moved = held !== previous;
    previous = held;
    return moved;
  });
}

describe("GOAT Bot timeline hold", () => {
  it("rebuilds for a reply's first words, its metadata, a blank turn and completion, never per plain token", () => {
    const reply = (text: string, streaming = true, channel?: object) =>
      replyJson("reply", 1, text, streaming, channel === undefined ? {} : { channel });
    const user = userJson(true);
    const keyed = { ...meta, kind: "receipt", inReplyToInputId: "in-1" };
    const question = { ...keyed, kind: "question", options: ["Yes", "No"], questionId: "q-1" };
    const moved = play([
      [user, reply("", true, keyed)],
      [user, reply("  ", true, keyed)],
      [user, reply("Sh", true, keyed)],
      [user, reply("Should", true, keyed)],
      [user, reply("Should I", true, keyed)],
      [user, reply("Should I wipe", true, question)],
      [user, reply("Should I wipe it", true, question)],
      [user, reply("Should I wipe it?", true, question)],
      [user, reply(" ", true, question)],
      [user, reply("Wipe it?", true, question)],
      [user, reply("Wipe it?", false, question)],
    ]);
    expect(moved).toEqual([true, false, true, false, false, true, false, false, true, true, true]);
  });

  it("follows an unkeyed reply's first words for the reading indicator, and holds its later tokens", () => {
    const user = userJson(false);
    const reply = (text: string, streaming = true) => replyJson("reply", 1, text, streaming);
    const moved = play([
      [user, reply("")],
      [user, reply("On")],
      [user, reply("On it")],
      [user, reply("On it now")],
      [user, reply("On it now.", false)],
    ]);
    expect(moved).toEqual([true, true, false, false, true]);
  });

  it("rebuilds per token for a task's streamed status line, which the activity footer quotes", () => {
    const user = userJson(true);
    const status = (text: string) =>
      replyJson("status", 3, text, true, {
        channel: { ...meta, kind: "status", taskId: "task-1" },
      });
    const moved = play([
      [user, ack, chip, status("Cop")],
      [user, ack, chip, status("Copying")],
      [user, ack, chip, status("Copying disk 2")],
    ]);
    expect(moved).toEqual([true, true, true]);
  });

  it("rebuilds per token for a reply without a start time, whose row is dated by its last update", () => {
    const user = userJson(true);
    const keyed = { ...meta, kind: "receipt", inReplyToInputId: "in-1" };
    const reply = (text: string) =>
      replyJson("reply", 1, text, true, { channel: keyed, startedAt: null });
    const moved = play([[user, reply("A")], [user, reply("Ab")], [user, reply("Abc")]]);
    expect(moved).toEqual([true, true, true]);
  });

  it("holds through streamed reasoning and keeps each of two streaming replies live", () => {
    const user = userJson(true);
    const keyed = { ...meta, kind: "receipt", inReplyToInputId: "in-1" };
    const first = (text: string, streaming = true) =>
      replyJson("first", 2, text, streaming, { channel: keyed });
    const second = (text: string) => replyJson("second", 3, text, true, { channel: keyed });
    const moved = play([
      [user, reasoningJson("Hm", true)],
      [user, reasoningJson("Hmm, the disks", true)],
      [user, reasoningJson("Hmm, the disks", false), first("One"), second("Two")],
      [user, reasoningJson("Hmm, the disks", false), first("One more"), second("Two")],
      [user, reasoningJson("Hmm, the disks", false), first("One more"), second("Two more")],
      [user, reasoningJson("Hmm, the disks", false), first("One more.", false), second("Two more")],
      [user, reasoningJson("Hmm, the disks", false), first("One more.", false), second("Two more!")],
    ]);
    expect(moved).toEqual([true, false, true, false, false, true, false]);
  });

  it("rebuilds when the bot's artifact write finishes, so its chip shows while its reply still streams", () => {
    const user = userJson(true);
    const keyed = { ...meta, kind: "receipt", inReplyToInputId: "in-1" };
    const reply = (text: string) => replyJson("reply", 2, text, true, { channel: keyed });
    const write = (finished: boolean) => ({
      ...base("write", 1),
      status: finished ? "completed" : "running",
      completedAt: finished ? at : null,
      type: "dynamic_tool",
      toolName: "goat.goat_call",
      input: { path: "artifact.create", args: { title: "Release notes", kind: "markdown" } },
      ...(finished
        ? { output: { artifact: { artifactId: "art_notes1", version: 1, title: "Release notes" } } }
        : {}),
    });
    const moved = play([
      [user, write(false), reply("Writ")],
      [user, write(false), reply("Writing")],
      [user, write(true), reply("Writing")],
      [user, write(true), reply("Writing it")],
    ]);
    expect(moved).toEqual([true, false, true, false]);
    const hold = createGoatBotTimelineHold();
    hold(projected([user, write(false), reply("Writing")]));
    const held = hold(projected([user, write(true), reply("Writing")]));
    expect(
      timeline(held).flatMap((row) => (row.kind === "artifact" ? [row.artifact] : [])),
    ).toEqual([{ artifactId: "art_notes1", title: "Release notes", version: 1 }]);
  });

  it("rebuilds when a streaming reply diverges from a NO_REPLY placeholder prefix, and hides placeholder bubbles", () => {
    const user = userJson(true);
    const reply = (text: string, streaming = true) => replyJson("reply", 1, text, streaming);
    const moved = play([
      [user, reply("N")],
      [user, reply("NO")],
      [user, reply("NO_PROBLEM")],
      [user, reply("NO_PROBLEM, on it")],
    ]);
    // "N" -> "NO" stays held (both hidden placeholder prefixes); "NO" -> "NO_PROBLEM" breaks the hold; further tokens hold.
    expect(moved).toEqual([true, false, true, false]);
    const hold = createGoatBotTimelineHold();
    expect(
      timeline(hold(projected([user, reply("NO_REPLY")]))).filter((row) => row.kind === "bot"),
    ).toEqual([]);
    expect(
      timeline(hold(projected([user, reply("NO_PROBLEM")]))).filter((row) => row.kind === "bot"),
    ).toHaveLength(1);
  });
});


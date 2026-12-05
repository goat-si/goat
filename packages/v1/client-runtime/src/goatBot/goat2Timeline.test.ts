import type { LogLine } from "@goat2/contracts-rs";
import { describe, expect, it } from "vite-plus/test";

import {
  applyThreadEvents,
  emptyThreadState,
  projectGoat2Thread,
} from "../goat2/threadProjection.ts";
import { goatBotItemReaders } from "./readers.ts";
import { buildGoatBotTimeline, type GoatBotPendingInput } from "./rows.ts";

// A GOAT 2 host keeps no channel ledger: a person's message in the bot's session thread is the
// projected `input.accepted` line, a user_message with no channel metadata whose messageId is the
// host's input id. That id is also the send receipt's requestKey (ingestGoat2BotMessage).
const AT = "2026-12-05T08:00:00.000Z";
const AT2 = "2026-12-05T08:00:05.000Z";
const THREAD = "bot-session";

const line = <T extends LogLine["type"]>(
  seq: number,
  body: Omit<Extract<LogLine, { type: T }>, "v" | "seq" | "at"> & { readonly at?: string },
): LogLine => ({ ...body, v: 1, seq, at: body.at ?? AT }) as LogLine;

const accepted = (seq: number, inputId: string, clientRequestId: string, text: string) =>
  line<"input.accepted">(seq, {
    type: "input.accepted",
    inputId,
    from: { kind: "user" },
    mode: "followup",
    text,
    clientRequestId,
    at: seq > 3 ? AT2 : AT,
  });

const answer = (seq: number, runId: string, id: string, text: string) =>
  line<"item.completed">(seq, {
    type: "item.completed",
    runId,
    item: {
      id,
      threadId: THREAD,
      runId,
      providerThreadId: null,
      providerTurnId: null,
      nativeItemRef: null,
      parentItemId: null,
      ordinal: seq,
      status: "completed",
      title: null,
      startedAt: AT,
      completedAt: AT,
      updatedAt: AT,
      type: "assistant_message",
      messageId: `m-${id}`,
      text,
      streaming: false,
    },
    engineLocator: null,
  } as never);

const sent = (clientKey: string, requestKey: string | null, text: string): GoatBotPendingInput => ({
  clientKey,
  threadId: THREAD,
  text,
  createdAt: AT,
  state: requestKey === null ? "sending" : "accepted",
  requestKey,
});

function timeline(lines: ReadonlyArray<LogLine>, pending: ReadonlyArray<GoatBotPendingInput>) {
  const state = applyThreadEvents(emptyThreadState(THREAD), THREAD, lines);
  const projection = projectGoat2Thread(state, { environmentId: "goat2-mbp" });
  return buildGoatBotTimeline({
    visibleTurnItems: projection.visibleTurnItems,
    pendingInputs: pending,
    readers: goatBotItemReaders,
    answerReferences: true,
    conversationOnly: true,
  }).flatMap((row) => (row.kind === "user" ? [{ id: row.id, text: row.text }] : []));
}

describe("GOAT Bot timeline on a GOAT 2 host", () => {
  it("shows each sent message once, in order, once its receipt names the projected input", () => {
    const lines = [
      accepted(1, "in-1", "k-1", "ㅎㅇㅎㅇ"),
      line<"run.started">(2, { type: "run.started", runId: "run-1", generation: 1, engineRef: null, inputIds: ["in-1"] }),
      answer(3, "run-1", "a-1", "안녕하세요!"),
      line<"run.finished">(4, { type: "run.finished", runId: "run-1", outcome: "completed", at: AT2 }),
      accepted(5, "in-2", "k-2", "안녕"),
      line<"run.started">(6, { type: "run.started", runId: "run-2", generation: 1, engineRef: null, inputIds: ["in-2"], at: AT2 }),
    ];
    // Both sends were accepted; the queue still holds them until their rows are acknowledged.
    const rows = timeline(lines, [sent("k-1", "in-1", "ㅎㅇㅎㅇ"), sent("k-2", "in-2", "안녕")]);
    expect(rows.map((row) => row.text)).toEqual(["ㅎㅇㅎㅇ", "안녕"]);
    expect(rows.some((row) => row.id.startsWith("pending:"))).toBe(false);
  });

  it("reads a channel-less person's message by the host input id it carries", () => {
    const state = applyThreadEvents(emptyThreadState(THREAD), THREAD, [accepted(1, "in-7", "k-7", "hi")]);
    const item = projectGoat2Thread(state).visibleTurnItems.map((entry) => entry.item)[0];
    if (item?.type !== "user_message") throw new Error("expected the projected user message");
    expect(item.channel).toBeUndefined();
    expect(goatBotItemReaders.message(item)?.requestKey).toBe("in-7");
  });
});


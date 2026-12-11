// Bot threads on the phone: a model told to end silently can write a placeholder ("NO_REPLY", "No response.") as its
// whole final message. It is never the bot's reply, as on Web (packages/goat2-client/src/botNotifyDedup.ts
// isBotNoReplyPlaceholder; the host twin is goat2-host-kit push/silence.rs is_no_reply_placeholder).
import { describe, expect, it } from "@effect/vitest";
import type { LogLine } from "@goat2/contracts-rs";

import { applyThreadEvents, emptyThreadState, projectGoat2Thread } from "./threadProjection.ts";

const AT = "2026-12-12T00:00:00.000Z";
const TID = "t-bot";
const line = (seq: number, body: Record<string, unknown>): LogLine => ({ ...body, v: 1, seq, at: AT }) as LogLine;
const created = line(1, {
  type: "thread.created", kind: "bot", title: "GOAT Bot", projectId: null, botId: "main", parent: null,
  engine: { providerInstanceId: "codex", modelSelection: { instanceId: "codex", model: "gpt-5" }, runtimeMode: "full-access", cwd: "/repo" },
  followUpMode: "steer",
});
const assistant = (seq: number, id: string, text: string) =>
  line(seq, {
    type: "item.completed", runId: "run-1", engineLocator: null,
    item: {
      id, threadId: TID, runId: "run-1", providerThreadId: null, providerTurnId: null, nativeItemRef: null, parentItemId: null,
      ordinal: seq, status: "completed", title: null, startedAt: AT, completedAt: AT, updatedAt: AT,
      type: "assistant_message", messageId: "m-" + id, text, streaming: false,
    },
  });

describe("bot placeholder answers on the phone", () => {
  it("never shows a whole-reply placeholder as a bot bubble, and keeps an answer that only mentions one", () => {
    const state = applyThreadEvents(emptyThreadState(TID), TID, [
      created,
      line(2, { type: "input.accepted", inputId: "in-1", from: { kind: "user" }, mode: "followup", text: "what's next?", clientRequestId: "k-1" }),
      line(3, { type: "run.started", runId: "run-1", inputIds: ["in-1"], generation: 1, engineRef: null }),
      assistant(4, "a-1", "NO_REPLY"),
      assistant(5, "a-2", "No response."),
      assistant(6, "a-3", "No response from the staging server yet."),
      // An older host mirrored the placeholder as the run's result at its end.
      line(7, { type: "user.notified", runId: "run-1", kind: "result", source: "session", text: "(no response)" }),
      line(8, { type: "run.finished", runId: "run-1", outcome: "completed" }),
    ]);
    const texts = projectGoat2Thread(state)
      .messages.filter((message) => message.role === "assistant")
      .map((message) => message.text);
    expect(texts).toEqual(["No response from the staging server yet."]);
  });
});


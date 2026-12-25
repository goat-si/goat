import { describe, expect, it } from "vitest";
import type { LogLine } from "../host/wire.ts";
import { userMessageIdForRequest } from "../host/botNotifyDedup.ts";
import { deriveTimelineEntriesFromVisibleTurnItems } from "../session-logic.ts";
import { projectGoat2Thread } from "../timeline/testing/projectGoat2Thread.ts";
import { quoteMessage, sanitizeQuotedMessage, shownQuote, storedQuoteText } from "./quotedMessage.ts";
import { hostInputId, timelineMessageId } from "./revealMessage.ts";

const LEGACY = [
  "> Found it. **The hall staged its own version.** [Hall guide](https://example.com/programs/1)",
  ">",
  "> | | Hall | Centre |",
  "> |---|---|---|",
  "> | **Lead** | Clara | Ma…",
  "",
  "Same music?",
].join("\n");

const line = (seq: number, body: object): LogLine =>
  ({ v: 1, seq, at: "2026-12-25T00:00:0" + seq + "Z", ...body }) as unknown as LogLine;
const accepted = (text: string, extra: object = {}) =>
  line(1, { type: "input.accepted", inputId: "i-1", clientRequestId: "c-1", from: { kind: "user" }, mode: "followup", text, ...extra });
const started = line(2, { type: "run.started", runId: "r-1", inputIds: ["i-1"], generation: 1, engineRef: null });

function message(lines: LogLine[]) {
  const { visibleTurnItems, undecodable } = projectGoat2Thread({ threadId: "t", lines, streaming: {} });
  expect(undecodable).toEqual([]);
  const entries = deriveTimelineEntriesFromVisibleTurnItems({ visibleTurnItems, optimisticMessages: [] } as never);
  const shown = entries.flatMap((entry) => (entry.kind === "message" && entry.message.role === "user" ? [entry.message] : []));
  expect(shown).toHaveLength(1);
  return shown[0]!;
}

describe("quoted messages in the timeline", () => {
  it("shows a message saved with > text as a quote and the person's words", () => {
    const shown = message([accepted(LEGACY), started]);
    expect(shown.text).toBe("Same music?");
    expect(shown.quotedMessage?.legacy).toBe(true);
    expect(shown.quotedMessage?.excerpt).toBe("Found it. The hall staged its own version. Hall guide\nHall · Centre");
    expect(storedQuoteText(shown.quotedMessage!)).not.toMatch(/[|*>]/);
  });

  it("keeps a structured quote apart from the text, also through the engine's echo of the turn", () => {
    const quotedMessage = { excerpt: "Found it.", messageId: "a-1", authorKind: "bot", authorLabel: "GOAT", sourceMachineId: "m" };
    const echo = line(3, {
      type: "item.completed",
      runId: "r-1",
      item: {
        id: "e-1", threadId: "t", runId: "r-1", providerThreadId: null, providerTurnId: null, nativeItemRef: null, parentItemId: null, ordinal: 1,
        status: "completed", title: null, startedAt: "2026-12-25T00:00:03Z", completedAt: "2026-12-25T00:00:03Z", updatedAt: "2026-12-25T00:00:03Z",
        type: "user_message", createdBy: "user", creationSource: "provider", messageId: "i-1", inputIntent: "turn_start", attachments: [],
        text: 'Why?\n\n<quoted_message author="GOAT">\nFound it.\n</quoted_message>',
      },
    });
    expect(message([accepted("Why?", { quotedMessage }), started])).toMatchObject({ text: "Why?", quotedMessage });
    expect(message([accepted("Why?", { quotedMessage }), echo, started])).toMatchObject({ text: "Why?", quotedMessage });
    // The page starts after the input line: the block written for the model is still not the person's text.
    expect(message([echo]).text).toBe("Why?");
  });

  it("leaves a person's own block quote and another agent's message alone", () => {
    expect(message([accepted("> only a quote"), started]).text).toBe("> only a quote");
    expect(message([accepted(LEGACY, { createdBy: "agent", senderThreadId: "t-2" }), started]).text).toBe(LEGACY);
  });

  it("maps the host's id of a person's message to its row and back", () => {
    const lines = [accepted("Hi")];
    const row = userMessageIdForRequest("c-1");
    expect(timelineMessageId(lines, "i-1")).toBe(row);
    expect(timelineMessageId(lines, "a-1")).toBe("a-1");
    expect(hostInputId(lines, row)).toBe("i-1");
    expect(hostInputId(lines, "other")).toBeUndefined();
  });
});

describe("quoteMessage", () => {
  it("quotes the part a person selected, whole and without control characters", () => {
    const quote = quoteMessage({ markdown: "ignored", selected: " two\r\n\u0007rows ", messageId: "a-1", authorKind: "bot", authorLabel: "  My\nbot " });
    expect(quote).toEqual({ excerpt: "two\nrows", selectedText: "two\nrows", messageId: "a-1", authorKind: "bot", authorLabel: "My bot" });
    expect([...(quoteMessage({ markdown: "", selected: "😀".repeat(9000), messageId: "a", authorKind: "agent" }).selectedText ?? "")]).toHaveLength(8000);
  });

  it("quotes the words of a message that itself starts with a quote", () => {
    expect(quoteMessage({ markdown: LEGACY, messageId: "i-1", authorKind: "person" }).excerpt).toBe("Same music?");
  });

  it("reads a stored draft quote and drops a broken one", () => {
    const quote = quoteMessage({ markdown: "Hello", messageId: "a-1", authorKind: "agent", sourceThreadId: "t-2" });
    expect(sanitizeQuotedMessage(JSON.parse(JSON.stringify(quote)))).toEqual(quote);
    expect(sanitizeQuotedMessage({ messageId: "a-1" })).toBeUndefined();
    expect(shownQuote("Hello", undefined, false)).toEqual({ text: "Hello" });
  });
});

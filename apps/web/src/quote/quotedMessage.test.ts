import { describe, expect, it } from "vitest";
import type { LogLine } from "../host/wire.ts";
import { deriveMessagesTimelineRows } from "../components/chat/MessagesTimeline.logic.ts";
import { deriveTimelineEntriesFromVisibleTurnItems } from "../session-logic.ts";
import { composeGoat2History } from "../timeline/projectThread.ts";
import { projectGoat2Thread } from "../timeline/testing/projectGoat2Thread.ts";
import { threadKey } from "../host/threadIdentity.ts";
import { quoteArriving, quoteFor, quoteLeaving, quoteMessage, sanitizeQuotedMessage, shownQuote, storedQuoteText } from "./quotedMessage.ts";
import { quotedRow, quotedRowIndex } from "./revealMessage.ts";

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

  it("names a message by the host's id in a thread and in a fork, whatever the row is called", () => {
    const answer = (seq: number, runId: string, text: string) => line(seq, {
      type: "item.completed", runId, engineLocator: null,
      item: {
        id: "a-1", threadId: "t", runId, providerThreadId: null, providerTurnId: null, nativeItemRef: null, parentItemId: null, ordinal: 1,
        status: "completed", title: null, startedAt: null, completedAt: null, updatedAt: "2026-12-25T00:00:03Z",
        type: "assistant_message", messageId: "a-1", text, streaming: false,
      },
    });
    const parent = [accepted("Which one?"), started, answer(3, "r-1", "The **first** answer.")];
    const own = [
      line(1, { type: "input.accepted", inputId: "i-2", clientRequestId: "c-2", from: { kind: "user" }, mode: "followup", text: "And now?" }),
      line(2, { type: "run.started", runId: "r-2", inputIds: ["i-2"], generation: 1, engineRef: null }),
      { ...answer(3, "r-2", "The second answer."), item: { ...(answer(3, "r-2", "The second answer.") as { item: object }).item, id: "a-2", messageId: "a-2", threadId: "fork" } } as unknown as LogLine,
    ];
    const composed = composeGoat2History([{ threadId: "t", lines: parent, inherited: true }, { threadId: "fork", lines: own }]);
    const entries = deriveTimelineEntriesFromVisibleTurnItems({ visibleTurnItems: composed.visibleTurnItems, optimisticMessages: [] } as never);
    const messages = entries.flatMap((entry) => (entry.kind === "message" ? [entry.message] : []));
    expect(messages.map((m) => m.hostMessageId)).toEqual(["i-1", "a-1", "i-2", "a-2"]);
    expect(messages.map((m) => quotedRow(entries, m.id, "fork"))).toEqual([
      { messageId: "i-1", sourceThreadId: "t" }, { messageId: "a-1", sourceThreadId: "t" }, { messageId: "i-2" }, { messageId: "a-2" },
    ]);

    const rows = deriveMessagesTimelineRows({ timelineEntries: entries, isWorking: false, runningRunId: null, turnDiffSummaries: [], supportsConversationRollback: false, expandedRunIds: new Set() } as never);
    const shownAt = (quote: object) => {
      const row = rows[quotedRowIndex(rows, { excerpt: "x", ...quote }, "fork")];
      return row?.kind === "message" ? row.message.hostMessageId : undefined;
    };
    expect(shownAt({ messageId: "a-1", sourceThreadId: "t" })).toBe("a-1");
    expect(shownAt({ messageId: "i-2" })).toBe("i-2");
    expect(shownAt({ messageId: "a-1", sourceThreadId: "elsewhere" })).toBeUndefined();
    expect(shownAt({ messageId: "a-2", sourceMachineId: "other" })).toBeUndefined();
    expect(shownAt({})).toBeUndefined();

    // An old log that used one id in two runs: the quoted words decide.
    const reused = projectGoat2Thread({ threadId: "t", lines: [...parent, line(4, { type: "run.started", runId: "r-3", inputIds: [], generation: 1, engineRef: null }), answer(5, "r-3", "Another answer.")], streaming: {} });
    const twice = deriveMessagesTimelineRows({ timelineEntries: deriveTimelineEntriesFromVisibleTurnItems({ visibleTurnItems: reused.visibleTurnItems, optimisticMessages: [] } as never), isWorking: false, runningRunId: null, turnDiffSummaries: [], supportsConversationRollback: false, expandedRunIds: new Set(["r-1", "r-3"]) } as never);
    const textAt = (excerpt: string) => {
      const row = twice[quotedRowIndex(twice, { excerpt, messageId: "a-1" }, "t")];
      return row?.kind === "message" ? row.message.text : undefined;
    };
    expect(textAt("The first answer.")).toBe("The **first** answer.");
    expect(textAt("Another answer.")).toBe("Another answer.");
    // A selection is a part of one of them. Words that both lack open the stored quote instead.
    const selected = twice[quotedRowIndex(twice, { excerpt: "first answer", selectedText: "first answer", messageId: "a-1" }, "t")];
    expect(selected?.kind === "message" ? selected.message.text : undefined).toBe("The **first** answer.");
    expect(textAt("Neither of them.")).toBeUndefined();
    // A quote made right after sending names the request.
    expect(quotedRowIndex(twice, { excerpt: "x", messageId: "c-1" }, "t")).toBe(quotedRowIndex(twice, { excerpt: "x", messageId: "i-1" }, "t"));
  });

  it("names the thread a quote comes from when it goes to another one", () => {
    const quote = { excerpt: "x", messageId: "a-1" };
    expect(quoteFor("main", quote, "side")).toEqual({ ...quote, sourceThreadId: "side" });
    // A side chat shows the main thread's rows too: such a quote goes home.
    expect(quoteFor("main", { ...quote, sourceThreadId: "main" }, "side")).toEqual(quote);
    expect(quoteFor("main", { ...quote, sourceThreadId: "older" }, "side")).toEqual({ ...quote, sourceThreadId: "older" });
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

describe("a quote in the stash", () => {
  const quote = { excerpt: "Fixed.", messageId: "notify:57" };
  const there = threadKey("t-a", { nodeId: "studio" });

  it("comes back to its own chat as it was", () => {
    for (const key of ["t-a", there]) expect(quoteArriving(key, quoteLeaving(key, quote))).toEqual(quote);
  });
  it("names its thread in another chat, and its machine on another one", () => {
    expect(quoteArriving("t-b", quoteLeaving("t-a", quote))).toEqual({ ...quote, sourceThreadId: "t-a" });
    expect(quoteArriving(threadKey("t-b", { nodeId: "studio" }), quoteLeaving(there, quote))).toEqual({ ...quote, sourceThreadId: "t-a" });
    expect(quoteArriving("t-a", quoteLeaving(there, quote))).toEqual({ ...quote, sourceThreadId: "t-a", sourceMachineId: "studio" });
  });
  it("names no message when the other machine could not know which is meant", () => {
    expect(quoteArriving(there, quoteLeaving("t-a", quote))).toEqual({ excerpt: "Fixed." });
  });
});

describe("a command", () => {
  it("shows no quote, because the model gets none", () => {
    expect(shownQuote("/goal pause", { excerpt: "Fixed." }, false)).toEqual({ text: "/goal pause" });
    expect(shownQuote("/tmp/a.log is new", { excerpt: "Fixed." }, false).quotedMessage).toBeDefined();
  });
});

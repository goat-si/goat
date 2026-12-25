// @vitest-environment jsdom
// W3-Chat S2g: the pure parts of the bot chat polish (table TSV, reply quote, long-bubble fold, answers from the log).
import { describe, expect, it } from "vitest";
import { blankCard, item as makeItem, line as makeLine } from "../host/fakeHost.ts";
import {
  answerFor,
  botAnswers,
  isLongBotBubble,
  latestReadUserMessageId,
  replyExcerpt,
  tableToTsv,
  withReplyQuote,
} from "./botChatText.ts";

function tableFrom(html: string): HTMLTableElement {
  const host = document.createElement("div");
  host.innerHTML = html;
  const table = host.querySelector("table");
  if (!table) throw new Error("no table");
  return table;
}

describe("tableToTsv", () => {
  it("writes header and body rows as tab-separated lines that spreadsheets split into cells", () => {
    const table = tableFrom("<table><thead><tr><th>Name</th><th>Count</th></tr></thead><tbody><tr><td>a</td><td>1</td></tr><tr><td>b</td><td>2</td></tr></tbody></table>");
    expect(tableToTsv(table)).toBe("Name\tCount\na\t1\nb\t2");
  });

  it("flattens tabs and line breaks inside a cell and keeps columns aligned across colspan", () => {
    const table = tableFrom("<table><tr><th colspan=\"2\">Both</th><th>C</th></tr><tr><td>x\ty</td><td>line<br>two\n  more</td><td> <code>z</code> </td></tr></table>");
    expect(tableToTsv(table)).toBe("Both\t\tC\nx y\tline two more\tz");
  });
});

describe("botAnswers", () => {
  it("leaves out working notes and leaked directives", () => {
    const at = "2026-12-25T02:54:00.000Z";
    const said = (seq: number, text: string, phase?: string) =>
      makeLine(seq, at, { type: "item.completed", runId: "r", engineLocator: null, item: makeItem("t", "r", "i-" + seq, at, { type: "assistant_message", messageId: "m-" + seq, text, streaming: false, ...(phase ? { phase } : {}) } as never) });
    const leak = '::browser-complete{title="Checked browser availability only"}';
    expect(botAnswers([said(1, leak, "commentary"), said(2, "Looking.", "commentary"), said(3, leak), said(4, "It is free.")]).map((a) => a.text)).toEqual(["It is free."]);
  });

  const done = (seq: number, id: string, messageId: string, text: string, streaming = false) =>
    makeLine(seq, "2026-11-30T00:00:0" + seq + ".000Z", { type: "item.completed", runId: "r", engineLocator: null, item: makeItem("t", "r", id, "2026-11-30T00:00:00.000Z", { type: "assistant_message", messageId, text, streaming }) });

  it("lists completed bot answers in log order, keyed by message id, with the latest text", () => {
    const answers = botAnswers([
      done(1, "i-1", "m-1", "first"),
      makeLine(2, "2026-11-30T00:00:02.000Z", { type: "item.completed", runId: "r", engineLocator: null, item: makeItem("t", "r", "u-1", "2026-11-30T00:00:02.000Z", { type: "user_message", messageId: "um", text: "hi", createdBy: { kind: "user" }, creationSource: "composer", inputIntent: "followup", attachments: [] }) }),
      done(3, "i-2", "m-2", "second"),
      done(4, "i-1", "m-1", "first, edited"),
      done(5, "i-3", "m-3", "   "),
    ]);
    expect(answers.map((a) => [a.key, a.text])).toEqual([["m-1", "first, edited"], ["m-2", "second"]]);
    expect(answerFor(answers, "i-2")?.key).toBe("m-2");
    expect(answerFor(answers, "m-2")?.key).toBe("m-2");
    expect(answerFor(answers, "nope")).toBeUndefined();
  });

  it("leaves out the run's turn-closing chatter after its delivered result, and keeps replies to a steer", () => {
    const at = (seq: number) => "2026-11-30T00:00:0" + seq + ".000Z";
    const answer = (seq: number, id: string, text: string) =>
      makeLine(seq, at(seq), { type: "item.completed", runId: "r", engineLocator: null, item: makeItem("t", "r", id, at(seq), { type: "assistant_message", messageId: "m-" + id, text, streaming: false }) });
    const answers = botAnswers([
      makeLine(0, at(0), { type: "run.started", runId: "r", inputIds: ["i-1"], generation: 1, engineRef: null }),
      makeLine(1, at(1), { type: "user.notified", runId: "r", kind: "result", source: "session", text: "안녕하세요! GOAT입니다." }),
      answer(2, "a-1", "전송했습니다."),
      makeLine(3, at(3), { type: "input.delivered", inputId: "i-2", runId: "r", as: "steer", outcome: "accepted" }),
      answer(4, "a-2", "Reply to the steer."),
    ]);
    expect(answers.map((a) => a.text)).toEqual(["안녕하세요! GOAT입니다.", "Reply to the steer."]);
  });
});

describe("reply quote", () => {
  it("names the quoted answer in one plain line", () => {
    expect(replyExcerpt("## Build status\n\n**All green** on `main` — 3 jobs")).toBe("Build status All green on main — 3 jobs");
    expect(replyExcerpt("x".repeat(200)).length).toBeLessThanOrEqual(81);
    expect(replyExcerpt("x".repeat(200)).endsWith("…")).toBe(true);
  });

  it("sends the quote as a Markdown blockquote above the message", () => {
    expect(withReplyQuote("Line one\nLine two", "Why?")).toBe("> Line one\n> Line two\n\nWhy?");
  });

  it("quotes only the opening of a long answer, cut at a paragraph or else a word", () => {
    const paragraphs = "p".repeat(250) + "\n\n" + "word ".repeat(200);
    expect(withReplyQuote(paragraphs, "Q")).toBe("> " + "p".repeat(250) + "\n> …\n\nQ");
    const words = "Intro.\n\n" + "word ".repeat(200);
    const sent = withReplyQuote(words, "Q");
    expect(sent.startsWith("> Intro.\n>\n> word word")).toBe(true);
    expect(sent.endsWith("word…\n\nQ")).toBe(true);
    expect(sent.length).toBeLessThan(420);
  });
});

describe("isLongBotBubble", () => {
  it("folds prose longer than 500 chars or 12 lines, headings included, while skipping short messages", () => {
    expect(isLongBotBubble("Short conversational bubble.")).toBe(false);
    expect(isLongBotBubble("a".repeat(500))).toBe(false);
    expect(isLongBotBubble("a".repeat(501))).toBe(true);
    expect(isLongBotBubble(Array.from({ length: 12 }, (_, i) => `Line ${i + 1}`).join("\n"))).toBe(false);
    expect(isLongBotBubble(Array.from({ length: 13 }, (_, i) => `Line ${i + 1}`).join("\n"))).toBe(true);
    // A long answer with headings folds too: no document card stands in for it.
    const structuredDoc = "# Title\n\n## One\n\n" + "Detail text here. ".repeat(20) + "\n\n## Two\n\n" + "More detail here. ".repeat(20);
    expect(isLongBotBubble(structuredDoc)).toBe(true);
    expect(isLongBotBubble("# Note\n\n## A\n\nShort.")).toBe(false);
  });

  it("never folds a bubble holding a live visual (live-html or chart-json), long or not", () => {
    const notes = Array.from({ length: 16 }, (_, i) => `Line ${i + 1}`).join("\n");
    expect(isLongBotBubble(["```live-html", "<div>chart</div>", "```", notes].join("\n"))).toBe(false);
    expect(isLongBotBubble(["```chart-json title=\"Orders\"", "{}", "```", notes].join("\n"))).toBe(false);
    expect(isLongBotBubble(["```html", "<div>chart</div>", "```", notes].join("\n"))).toBe(true);
    // A visual quoted inside another fence is code, not a visual.
    expect(isLongBotBubble(["````md", "```live-html", "<b>x</b>", "```", "````", notes].join("\n"))).toBe(true);
  });
});

describe("latestReadUserMessageId", () => {
  const at = (s: number) => `2026-12-05T00:00:${String(s).padStart(2, "0")}.000Z`;
  const accepted = (seq: number, inputId: string, clientRequestId?: string, kind: "user" | "system" = "user") =>
    makeLine(seq, at(seq), {
      type: "input.accepted",
      inputId,
      from: kind === "user" ? { kind: "user" } : { kind: "system" },
      mode: "followup",
      text: "hello",
      clientRequestId: clientRequestId ?? "",
    });

  it("returns null before a user message is read and resolves across run.started, input.delivered, checkpoint, and bot reply", () => {
    expect(latestReadUserMessageId(undefined)).toBeNull();
    expect(latestReadUserMessageId([accepted(1, "in-1", "cr-1")])).toBeNull();
    // run.started marks inputIds read
    expect(
      latestReadUserMessageId([
        accepted(1, "in-1", "cr-1"),
        makeLine(2, at(2), { type: "run.started", runId: "r-1", inputIds: ["in-1"], generation: 1, engineRef: null }),
      ]),
    ).toBe("req:cr-1");
    // input.delivered accepted marks read, declined does not
    expect(
      latestReadUserMessageId([
        accepted(1, "in-1"),
        makeLine(2, at(2), { type: "input.delivered", inputId: "in-1", runId: "r-1", as: "steer", outcome: "declined" }),
      ]),
    ).toBeNull();
    expect(
      latestReadUserMessageId([
        accepted(1, "in-1"),
        makeLine(2, at(2), { type: "input.delivered", inputId: "in-1", runId: "r-1", as: "steer", outcome: "accepted" }),
      ]),
    ).toBe("in-1");
    // checkpoint.fold.activeRunInputIds marks read
    const card = blankCard("t", "bot", "GOAT", at(2), { botId: "main", parent: null, model: "m", cwd: "/repo" });
    expect(
      latestReadUserMessageId([
        accepted(1, "in-1", "cr-1"),
        makeLine(2, at(2), {
          type: "checkpoint",
          card,
          fold: {
            activeRunId: "r-1",
            activeRunInputIds: ["in-1"],
            activeRunReachedEngine: true,
            queuedInputs: [],
            heldInputs: [],
            openRequests: [],
            runningChildIds: [],
            lastRunOutcome: null,
            counters: { inputs: 1, runs: 1, items: 0 },
          },
        }),
      ]),
    ).toBe("req:cr-1");
    // subsequent bot reply (user.notified or assistant_message) marks preceding user message read
    expect(
      latestReadUserMessageId([
        accepted(1, "in-1", "cr-1"),
        makeLine(2, at(2), { type: "user.notified", runId: "r-1", kind: "ack", text: "On it." }),
      ]),
    ).toBe("req:cr-1");
    // newer unread queued message leaves receipt on the previous read user message
    expect(
      latestReadUserMessageId([
        accepted(1, "in-1", "cr-1"),
        makeLine(2, at(2), { type: "run.started", runId: "r-1", inputIds: ["in-1"], generation: 1, engineRef: null }),
        accepted(3, "in-2", "cr-2"),
      ]),
    ).toBe("req:cr-1");
    // system input never gets a user read receipt
    expect(
      latestReadUserMessageId([
        accepted(1, "in-sys", "cr-sys", "system"),
        makeLine(2, at(2), { type: "run.started", runId: "r-1", inputIds: ["in-sys"], generation: 1, engineRef: null }),
      ]),
    ).toBeNull();
  });
  it("a watchdog or routine notice is not a reply: it marks nothing read and is no bot answer (S2/S3)", () => {
    const notice = (seq: number, source: string) => makeLine(seq, at(seq), { type: "user.notified", runId: null, kind: "notice", text: "Missed 9:00 run (GOAT was off).", source } as never);
    expect(latestReadUserMessageId([accepted(1, "in-1", "cr-1"), notice(2, "routine")])).toBeNull();
    expect(latestReadUserMessageId([accepted(1, "in-1", "cr-1"), notice(2, "watchdog")])).toBeNull();
    expect(botAnswers([notice(1, "routine"), notice(2, "watchdog")])).toEqual([]);
  });
});

describe("botAnswers placeholders", () => {
  const at = (seq: number) => "2026-11-30T00:00:0" + seq + ".000Z";
  const answer = (seq: number, id: string, text: string) =>
    makeLine(seq, at(seq), { type: "item.completed", runId: "r", engineLocator: null, item: makeItem("t", "r", id, at(seq), { type: "assistant_message", messageId: "m-" + id, text, streaming: false }) });

  it("leaves out a whole-reply placeholder (NO_REPLY, No response.) so Copy and Reply never offer it", () => {
    const answers = botAnswers([
      answer(1, "a-1", "NO_REPLY"),
      answer(2, "a-2", "  No response.  "),
      makeLine(3, at(3), { type: "user.notified", runId: "r", kind: "result", source: "session", text: "(no response)" }),
      answer(4, "a-3", "Done: the build is green."),
    ]);
    expect(answers.map((a) => a.text)).toEqual(["Done: the build is green."]);
  });
});


// @vitest-environment jsdom
// W3-Chat S2g: the pure parts of the bot chat polish (table TSV, reply quote, document outline, answers from the log).
import { describe, expect, it } from "vitest";
import { item as makeItem, line as makeLine } from "../host/fakeHost.ts";
import { botAnswers, answerFor, documentOutline, replyExcerpt, shareableHtml, withReplyQuote, tableToTsv } from "./botChatText.ts";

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

describe("documentOutline", () => {
  it("copies a rendered document as plain HTML without controls or app styling", () => {
    const host = document.createElement("div");
    host.innerHTML = '<div class="chat-markdown"><h2 id="x" class="a">Plan</h2><p style="color:red">Go <a href="https://e.com" class="l">here</a></p><div class="t"><table><tr><td colspan="2">c</td></tr></table><span data-bot-slot="table"><button>Copy table</button></span><svg></svg></div></div>';
    expect(shareableHtml(host)).toBe('<meta charset="utf-8"><div><h2>Plan</h2><p>Go <a href="https://e.com">here</a></p><div><table><tbody><tr><td colspan="2">c</td></tr></tbody></table></div></div>');
  });

  const section = (title: string) => "## " + title + "\n\n" + "This section explains the finding in detail. ".repeat(6) + "\n\n";
  it("treats a long answer with a title and sections as a document", () => {
    const doc = "# Quarterly report\n\n" + section("Summary") + "| Name | Count |\n| --- | ---: |\n| a | 1 |\n\n" + section("Next steps");
    expect(documentOutline(doc)).toEqual({ title: "Quarterly report", sections: 2, tables: 1 });
  });

  it("ignores short answers, answers without headings, and headings inside code fences", () => {
    expect(documentOutline("# Hi\n\n## A\n\nshort")).toBeNull();
    expect(documentOutline("plain text ".repeat(200))).toBeNull();
    expect(documentOutline("```md\n# not a title\n## nor a section\n```\n" + "text ".repeat(200))).toBeNull();
  });

  it("uses the first heading as the title when no single top heading exists", () => {
    const doc = section("**Findings**") + section("[Fixes](https://example.com)") + "Closing notes. ".repeat(4);
    expect(documentOutline(doc)).toEqual({ title: "Findings", sections: 2, tables: 0 });
  });
});

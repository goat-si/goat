import { describe, expect, it } from "vitest";
import { botInputNotice, botNoticeText, crossThreadBody, crossThreadPreview } from "./botInputNotice.ts";

const delivery = (answer: string, by = "the person") =>
  `Decision answered: Layout\nDecision id: pending:t:ask_1\nAnswer: ${answer}\nAnswered by: ${by}`;

it("keeps human messages and quoted examples untouched", () => {
  for (const text of [delivery("Single line"), "Decision answered: yes", "Explain <goat_skill>here</goat_skill>", "[GOAT: a label]"]) {
    expect(botInputNotice({ text, createdBy: "user", creationSource: "mobile" })).toBeNull();
  }
});

it("bounds the translated summary and strips internal content", () => {
  const format = (text: string) => {
    const notice = botInputNotice({ text, createdBy: "system" });
    if (!notice || notice.kind === "hidden") throw new Error("Missing answer");
    return botNoticeText(notice, { answered: "답변함", update: "업데이트", closed: "종료", withNote: (answer, note) => answer + " · 참고: " + note });
  };
  expect(format(delivery("\n- 레이아웃: 한 줄\n- 지원: 모바일까지"))).toBe("답변함 · 레이아웃: 한 줄 · 지원: 모바일까지");
  expect(format(delivery("<goat_skill>hidden</goat_skill>"))).toBe("답변함");
  expect(format(delivery("a".repeat(500)))).toBe("답변함 · " + "a".repeat(95) + "…");
  for (const status of ["expired", "withdrawn"]) {
    expect(format(`Decision ${status}: Order\nDecision id: pending:t:ask_1\nClosed without an answer`)).toBe("종료");
  }
});

it("recognizes legacy provider wrappers without attributing the report to a human", () => {
  for (const text of [
    '[GOAT: the agent in GOAT thread "worker" on linked environment "remote" sent this message, not the user.]\n\nreport',
    "[GOAT: this message came through GOAT's tools, not from the user typing in this chat.]\n\nupdate",
    '<goat_skill name="review">internal body</goat_skill>\n\nreport',
  ]) {
    expect(botInputNotice({ text, createdBy: "user", creationSource: "provider" })).toEqual({ kind: "update" });
  }
});

it.each(["web", "mobile"])("preserves a person's paste of the tools note on %s", (creationSource) => {
  const text = "[GOAT: this message came through GOAT's tools, not from the user typing in this chat.]\n\nPlease explain this.";
  expect(botInputNotice({ text, createdBy: "user", creationSource })).toBeNull();
});

it.each(["web", "mobile"])("preserves a person's paste of a linked agent note on %s", (creationSource) => {
  const text = '[GOAT: the agent in GOAT thread "t-9" on linked environment "mac" sent this message, not the user.]\n\nhi';
  expect(botInputNotice({ text, createdBy: "user", creationSource })).toBeNull();
});

it("previews a message between threads as its first plain line, without GOAT's sender note", () => {
  const note = '[GOAT: the agent in GOAT thread "thr_1" on linked environment "mac" sent this message, not the user.]\n\n';
  expect(crossThreadPreview(note + "## **Build** is `green`\n\nDetails follow.")).toBe("Build is green");
  expect(crossThreadPreview("---\n```ts\n\nSee [the PR](https://example.com/1)")).toBe("See the PR");
  expect(crossThreadPreview('<goat_skill name="x">rules</goat_skill>\n\nReview this')).toBe("Review this");
  expect(crossThreadPreview(note)).toBe("");
  const long = crossThreadPreview("가".repeat(300));
  expect(Array.from(long)).toHaveLength(140);
  expect(long.endsWith("…")).toBe(true);
  expect(crossThreadBody(note + "Body\n\nstays")).toBe("Body\n\nstays");
  expect(crossThreadBody("[GOAT: a label] stays")).toBe("[GOAT: a label] stays");
});

describe("the answer the bot is told", () => {
  const shown = (answer: string, by?: string) => {
    const notice = botInputNotice({ text: delivery(answer, by), createdBy: "system" });
    if (!notice || notice.kind === "hidden") throw new Error("Missing answer");
    return botNoticeText(notice);
  };
  const AGENT = "agent:thr_parent";

  it("keeps the reason of an agent marked", () => {
    expect(shown("Canary\n- note: Both are free", AGENT)).toBe("Answered · Canary · Note: Both are free");
    expect(shown("\n- Which channel?: Canary\n- note: It is\nsafer", AGENT)).toBe("Answered · Canary · Note: It is safer");
    expect(shown("channel: beta, n: 7\n- note: Tested", AGENT)).toBe("Answered · channel: beta, n: 7 · Note: Tested");
    // The host tells the agent that nobody answered, and the note.
    expect(shown("\n- Which channel?: (no answer)\n- note: Ask again", AGENT)).toBe("Answered · Note: Ask again");
    expect(shown("\n- Which channel?: (no answer)", AGENT)).toBe("Answered");
  });

  it("never shortens the words of a person", () => {
    expect(shown("- Mode: fast")).toBe("Answered · - Mode: fast");
    expect(shown("Two things:\n- Mode: fast\n- note: not today")).toBe("Answered · Two things: · - Mode: fast · - note: not today");
  });

  it("leaves out the question only when it can end in one place", () => {
    expect(shown("\n- Which channel?: Canary")).toBe("Answered · Canary");
    expect(shown("\n- Where: all or one?: Everywhere")).toBe("Answered · Where: all or one?: Everywhere");
    expect(shown("\n- Which channel?: Canary: the fast one")).toBe("Answered · Which channel?: Canary: the fast one");
    // Nobody knows whether the second line is a question or belongs to the answer before it.
    expect(shown("\n- Notes?: first\n- price: 10")).toBe("Answered · Notes?: first · price: 10");
    expect(shown("\n- Which channel?: Canary\nand later Stable")).toBe("Answered · Which channel?: Canary · and later Stable");
  });

  // Android sends every answer once more as a line of the text, which the host adds as a note.
  it("shows the words that a phone sent twice once", () => {
    expect(shown("\n- Which channel?: Canary\n- note: Canary")).toBe("Answered · Canary");
    expect(shown("\n- Channel?: Canary\n- Count?: 7\n- note: Canary\n7")).toBe("Answered · Channel?: Canary · Count?: 7");
    expect(shown("\n- A?: yes\n- B?: yes\n- note: yes")).toBe("Answered · A?: yes · B?: yes · Note: yes");
    expect(shown("\n- Channel?: Canary\n- Count?: 7\n- note: Canary, please")).toBe("Answered · Channel?: Canary · Count?: 7 · Note: Canary, please");
  });

  it("bounds the answer and the note, each with a mark", () => {
    expect(shown("a".repeat(200) + "\n- note: " + "b".repeat(200), AGENT)).toBe("Answered · " + "a".repeat(95) + "… · Note: " + "b".repeat(95) + "…");
    expect(shown("Canary\n- note: [GOAT: internal]", AGENT)).toBe("Answered · Canary");
  });
});

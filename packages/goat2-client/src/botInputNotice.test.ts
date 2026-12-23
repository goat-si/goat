import { expect, it } from "vitest";
import { botInputNotice, botNoticeText, crossThreadBody, crossThreadPreview } from "./botInputNotice.ts";

const delivery = (answer: string) =>
  `Decision answered: Layout\nDecision id: pending:t:ask_1\nAnswer: ${answer}\nAnswered by: the person`;

it("keeps human messages and quoted examples untouched", () => {
  for (const text of [delivery("Single line"), "Decision answered: yes", "Explain <goat_skill>here</goat_skill>", "[GOAT: a label]"]) {
    expect(botInputNotice({ text, createdBy: "user", creationSource: "mobile" })).toBeNull();
  }
});

it("bounds the translated summary and strips internal content", () => {
  const format = (text: string) => {
    const notice = botInputNotice({ text, createdBy: "system" });
    if (!notice || notice.kind === "hidden") throw new Error("Missing answer");
    return botNoticeText(notice, { answered: "답변함", update: "업데이트", closed: "종료" });
  };
  expect(format(delivery("\n- 레이아웃: 한 줄\n- 지원: 모바일까지"))).toBe("답변함 · 한 줄 · 모바일까지");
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

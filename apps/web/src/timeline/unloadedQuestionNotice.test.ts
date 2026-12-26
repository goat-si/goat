import { expect, it } from "vitest";
import { unloadedQuestionNotice } from "./unloadedQuestionNotice.ts";

it("takes the word decline for a declined question only when nothing says otherwise", () => {
  const word = { kind: "answer", summary: "decline" } as const;
  expect(unloadedQuestionNotice(word, undefined)).toEqual({ kind: "closed" });
  expect(unloadedQuestionNotice(word, "answered")).toBe(word);
  // The host adds a note only to an answer.
  const noted = { ...word, note: "Not needed" };
  expect(unloadedQuestionNotice(noted, undefined)).toBe(noted);
});

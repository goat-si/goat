import { describe, expect, it } from "vitest";
import {
  buildPendingUserInputAnswers,
  type PendingUserInputQuestion,
} from "./userInputDraft.ts";

const question: PendingUserInputQuestion = {
  id: "q",
  options: [
    { label: "One", value: "  exact\t" },
    { label: "Two", value: "two" },
  ],
  multiSelect: false,
};

describe("shared user input drafts", () => {
  it.each([false, true])("preserves __proto__ answers through JSON (multi=%s)", (multiSelect) => {
    const protoQuestion = { ...question, id: "__proto__", multiSelect };
    const answers = buildPendingUserInputAnswers([protoQuestion], {
      ["__proto__"]: { selectedOptionValues: ["two"] },
    });
    expect(answers).not.toBeNull();
    expect(Object.hasOwn(answers ?? {}, "__proto__")).toBe(true);
    expect(JSON.parse(JSON.stringify(answers))).toEqual({
      ["__proto__"]: multiSelect ? ["two"] : "two",
    });
  });
  it("rejects unanswered questions, stale options, and forbidden custom answers", () => {
    const optionsOnly = { ...question, allowCustomAnswer: false };
    expect(buildPendingUserInputAnswers([question], {})).toBeNull();
    expect(
      buildPendingUserInputAnswers([question], { q: { selectedOptionValues: ["stale"] } }),
    ).toBeNull();
    expect(
      buildPendingUserInputAnswers([optionsOnly], { q: { customAnswer: "Other" } }),
    ).toBeNull();
    expect(
      buildPendingUserInputAnswers([optionsOnly], {
        q: { customAnswer: "Other", selectedOptionValues: ["two"] },
      }),
    ).toEqual({ q: "two" });
    expect(
      buildPendingUserInputAnswers([question, { ...question, id: "second" }], {
        q: { selectedOptionValues: ["two"] },
      }),
    ).toBeNull();
    expect(buildPendingUserInputAnswers([], {})).toEqual({});
  });
});

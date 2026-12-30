import { describe, expect, it } from "vitest";
import {
  sanitizeDecisionOptions,
  sanitizeUserInputQuestion,
} from "./decisionProjection.ts";

describe("decisionProjection", () => {
  it("drops options without an id or label and fills a missing consequence", () => {
    expect(
      sanitizeDecisionOptions([
        { id: " yes ", label: " Yes ", consequence: "runs it" },
        { id: "no", label: "No" },
        { id: " ", label: "Blank id" },
        { id: "x", label: 3 },
        null,
      ]),
    ).toEqual([
      { id: "yes", label: "Yes", consequence: "runs it" },
      { id: "no", label: "No", consequence: "" },
    ]);
    expect(sanitizeDecisionOptions("not a list")).toEqual([]);
  });

  it("carries multiSelect only when the host sent a boolean", () => {
    const base = { id: "q", header: "h", question: "q", options: [] };
    expect(sanitizeUserInputQuestion({ ...base, multiSelect: false }, 0).multiSelect).toBe(false);
    expect("multiSelect" in sanitizeUserInputQuestion(base, 0)).toBe(false);
  });
});

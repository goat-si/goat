import type { DecisionItem, UserInputQuestion } from "@goat2/contracts-rs";
import { describe, expect, it } from "vitest";
import {
  decisionItemCommonFields,
  sanitizeDecisionOptions,
  sanitizeUserInputQuestion,
} from "./decisionProjection.ts";

// The web inbox feed and the phone's decision method each carried a copy of these rules until slice 10.
const item = (overrides: Partial<DecisionItem> = {}): DecisionItem => ({
  id: "d1",
  source: "pending_request",
  counted: true,
  from: { threadId: "t1" },
  title: "  Run tests?  ",
  context: "ctx",
  options: [],
  recommended: null,
  expiresAt: null,
  status: "open",
  answer: null,
  answeredBy: null,
  createdAt: "2026-12-08T00:00:00Z",
  updatedAt: "2026-12-08T00:00:01Z",
  humanRequired: true,
  ...overrides,
}) as DecisionItem;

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

  it("fills blank question ids, header and text from each other, and labels options from value or description", () => {
    const question = {
      id: " ",
      header: " ",
      question: " Which color? ",
      options: [
        { label: " ", value: "blue", description: "Calm" },
        { label: " ", description: " Only description " },
        { label: " ", description: " " },
        { label: "Red", description: "", preview: "#f00" },
      ],
      allowCustomAnswer: false,
      initialAnswer: "blue",
      required: true,
    } as unknown as UserInputQuestion;
    expect(sanitizeUserInputQuestion(question, 1)).toEqual({
      id: "question-2",
      header: "Which color?",
      question: "Which color?",
      options: [
        { label: "blue", description: "Calm", value: "blue" },
        { label: "Only description", description: "Only description" },
        { label: "Red", description: "Red", preview: "#f00" },
      ],
      allowCustomAnswer: false,
      initialAnswer: "blue",
      required: true,
    });
    const headerOnly = sanitizeUserInputQuestion({ id: "q", header: "Pick", question: "", options: [] }, 0);
    expect([headerOnly.header, headerOnly.question]).toEqual(["Pick", "Pick"]);
    const empty = sanitizeUserInputQuestion({ id: "q", header: "", question: "", options: [] }, 0);
    expect([empty.header, empty.question]).toEqual(["Question", "Question"]);
  });

  it("carries multiSelect only when the host sent a boolean", () => {
    const base = { id: "q", header: "h", question: "q", options: [] };
    expect(sanitizeUserInputQuestion({ ...base, multiSelect: false }, 0).multiSelect).toBe(false);
    expect("multiSelect" in sanitizeUserInputQuestion(base, 0)).toBe(false);
  });

  it("copies the common fields with the same fallbacks on both clients", () => {
    expect(decisionItemCommonFields(item())).toEqual({
      title: "Run tests?",
      context: "ctx",
      recommended: null,
      requiredProfile: "person",
      expiresAt: null,
      answer: null,
      answeredBy: null,
      createdAt: "2026-12-08T00:00:00Z",
      updatedAt: "2026-12-08T00:00:01Z",
      humanRequired: true,
    });
    const odd = decisionItemCommonFields(
      item({ title: " ", context: 4, recommended: "yes", humanRequired: false, answer: "ok", answeredBy: "agent", answeredByLabel: "Bot", escalation: { level: 1 } } as unknown as Partial<DecisionItem>),
    );
    expect(odd).toMatchObject({ title: "Request", context: "", recommended: "yes", requiredProfile: "agent", humanRequired: false, answer: "ok", answeredBy: "agent", answeredByLabel: "Bot", escalation: { level: 1 } });
  });
});

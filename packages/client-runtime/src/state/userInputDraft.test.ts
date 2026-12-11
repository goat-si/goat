import type { UserInputQuestion } from "@goat2/contracts";
import { describe, expect, it } from "vite-plus/test";
import { seedUserInputDraftAnswers } from "./threadRequests.ts";
import {
  appendAnswerToDraft,
  buildPendingUserInputAnswers,
  isPendingUserInputOptionSelected,
  resolvePendingUserInputAnswer,
  setPendingUserInputCustomAnswer,
  togglePendingUserInputOptionSelection,
} from "./userInputDraft.ts";

const question: UserInputQuestion = {
  id: "q",
  header: "Choice",
  question: "Choose",
  options: [
    { label: "One", value: "  exact\t", description: "First choice" },
    { label: "Two", value: "two", description: "Second choice" },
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

  it("submits a picked option without the optional questions left blank", () => {
    const optional = { ...question, id: "notes", options: [], required: false };
    expect(
      buildPendingUserInputAnswers([question, optional], { q: { selectedOptionValues: ["two"] } }),
    ).toEqual({ q: "two" });
    expect(
      buildPendingUserInputAnswers([question, optional], {
        q: { selectedOptionValues: ["two"] },
        notes: { customAnswer: "Later" },
      }),
    ).toEqual({ q: "two", notes: "Later" });
    expect(buildPendingUserInputAnswers([question, optional], {})).toBeNull();
  });

  it("omits an unselected optional single choice and keeps explicit false and empty choices", () => {
    const extras = {
      id: "extras",
      options: [
        { label: "true", value: "true" },
        { label: "false", value: "false" },
      ],
      allowCustomAnswer: false,
      required: false,
    };
    const mode = {
      id: "mode",
      options: [
        { label: '""', value: "" },
        { label: "fast", value: "fast" },
      ],
      allowCustomAnswer: false,
      required: false,
    };

    expect(buildPendingUserInputAnswers([extras, mode], {})).toEqual({});
    expect(
      buildPendingUserInputAnswers([extras, mode], {
        extras: { selectedOptionValues: ["false"] },
        mode: { selectedOptionValues: [""] },
      }),
    ).toEqual({ extras: "false", mode: "" });
    expect(
      buildPendingUserInputAnswers([extras, mode], { extras: { attachmentsBlocked: true } }),
    ).toBeNull();
    expect(buildPendingUserInputAnswers([{ ...extras, required: undefined }, mode], {})).toBeNull();
  });

  it("seeds once and preserves clearing, edits, and selections on later snapshots", () => {
    const initial = { ...question, initialAnswer: "  message\n\n" };
    const seeded = seedUserInputDraftAnswers([initial], {});
    expect(buildPendingUserInputAnswers([initial], seeded)).toEqual({ q: "  message\n\n" });
    const cleared = { q: setPendingUserInputCustomAnswer(seeded.q, "", initial) };
    expect(seedUserInputDraftAnswers([initial], cleared)).toBe(cleared);
    expect(buildPendingUserInputAnswers([initial], cleared)).toEqual({ q: "" });
    const edited = { q: setPendingUserInputCustomAnswer(cleared.q, "  edited\n", initial) };
    expect(seedUserInputDraftAnswers([initial], edited)).toBe(edited);
    expect(buildPendingUserInputAnswers([initial], edited)).toEqual({ q: "  edited\n" });
    const selected = { q: togglePendingUserInputOptionSelection(initial, edited.q, "two") };
    expect(seedUserInputDraftAnswers([initial], selected)).toBe(selected);
    expect(buildPendingUserInputAnswers([initial], selected)).toEqual({ q: "two" });
    expect(seedUserInputDraftAnswers([{ ...initial, allowCustomAnswer: false }], {})).toEqual({});
  });

  it("keeps exact provider option values and replaces single selections", () => {
    const selected = togglePendingUserInputOptionSelection(question, undefined, "  exact\t");
    expect(buildPendingUserInputAnswers([question], { q: selected })).toEqual({ q: "  exact\t" });
    const replaced = togglePendingUserInputOptionSelection(question, selected, "two");
    expect(buildPendingUserInputAnswers([question], { q: replaced })).toEqual({ q: "two" });
    expect(
      buildPendingUserInputAnswers([question], {
        q: { selectedOptionValues: ["unknown", "  exact\t", "  exact\t"] },
      }),
    ).toEqual({ q: "  exact\t" });
  });

  it("toggles multiple selections and filters stale values without reordering answers", () => {
    const multi = { ...question, multiSelect: true };
    const one = togglePendingUserInputOptionSelection(multi, undefined, "  exact\t");
    const both = togglePendingUserInputOptionSelection(multi, one, "two");
    expect(buildPendingUserInputAnswers([multi], { q: both })).toEqual({ q: ["  exact\t", "two"] });
    const two = togglePendingUserInputOptionSelection(multi, both, "  exact\t");
    expect(buildPendingUserInputAnswers([multi], { q: two })).toEqual({ q: ["two"] });
    expect(
      buildPendingUserInputAnswers([multi], {
        q: { selectedOptionValues: ["stale", "two", "two"] },
      }),
    ).toEqual({ q: ["two"] });
    const empty = togglePendingUserInputOptionSelection(multi, two, "two");
    expect(buildPendingUserInputAnswers([multi], { q: empty })).toBeNull();
  });

  it("prefers allowed custom text and treats ordinary blank drafts as unanswered", () => {
    expect(
      buildPendingUserInputAnswers([question], {
        q: { selectedOptionValues: ["two"], customAnswer: "  Other\n" },
      }),
    ).toEqual({ q: "Other" });
    expect(resolvePendingUserInputAnswer(question, { customAnswer: " \t\n" })).toBeNull();
    const blank = setPendingUserInputCustomAnswer({ selectedOptionValues: ["two"] }, " \t");
    expect(buildPendingUserInputAnswers([question], { q: blank })).toEqual({ q: "two" });
    const custom = setPendingUserInputCustomAnswer(blank, "Other");
    const selection = togglePendingUserInputOptionSelection(question, custom, "  exact\t");
    expect(buildPendingUserInputAnswers([question], { q: selection })).toEqual({ q: "  exact\t" });
  });

  it.each([false, true])(
    "preserves initial-answer whitespace and intentional emptiness (multi=%s)",
    (multiSelect) => {
      const initial = { ...question, multiSelect, initialAnswer: "" };
      expect(
        buildPendingUserInputAnswers([initial], seedUserInputDraftAnswers([initial], {})),
      ).toEqual({ q: "" });
      expect(buildPendingUserInputAnswers([initial], { q: { customAnswer: " \t\n" } })).toEqual({
        q: " \t\n",
      });
      expect(buildPendingUserInputAnswers([initial], {})).toBeNull();
    },
  );

  it.each([false, true])(
    "retains chat attachment blocking and attachment-only answers (multi=%s)",
    (multiSelect) => {
      const withAttachments = { ...question, multiSelect };
      expect(
        resolvePendingUserInputAnswer(withAttachments, {
          customAnswer: "Answer",
          attachmentCount: 1,
          attachmentsBlocked: true,
        }),
      ).toBeNull();
      expect(
        buildPendingUserInputAnswers([withAttachments], { q: { attachmentCount: 1 } }),
      ).toEqual({ q: "" });
      expect(
        buildPendingUserInputAnswers([{ ...withAttachments, allowCustomAnswer: false }], {
          q: { attachmentCount: 1 },
        }),
      ).toBeNull();
    },
  );
});

describe("shared option validation", () => {
  const labelOnly = {
    id: "scope",
    options: [{ label: "Orchestration-first" }, { label: "Node.js" }],
  };

  it("matches a trimmed label only for an option without a value", () => {
    expect(resolvePendingUserInputAnswer(labelOnly, { selectedOptionValues: [" Node.js "] })).toBe(
      "Node.js",
    );
    expect(
      resolvePendingUserInputAnswer(question, { selectedOptionValues: ["One", "unknown"] }),
    ).toBeNull();
  });

  it("leaves the draft alone for an unknown option and reports the selected one", () => {
    const first = togglePendingUserInputOptionSelection(question, undefined, "  exact	");
    expect(isPendingUserInputOptionSelected(question, first, "  exact	")).toBe(true);
    expect(isPendingUserInputOptionSelected(question, first, "two")).toBe(false);
    expect(togglePendingUserInputOptionSelection(question, first, "One")).toBe(first);
  });

  it("keeps the draft when typing into a question that accepts only offered options", () => {
    const optionsOnly = { ...question, allowCustomAnswer: false };
    const draft = { selectedOptionValues: ["two"] };
    expect(setPendingUserInputCustomAnswer(draft, "Other", optionsOnly)).toBe(draft);
    expect(setPendingUserInputCustomAnswer(undefined, "Other", optionsOnly)).toEqual({});
  });
});

describe("appendAnswerToDraft", () => {
  // The case web and mobile both run when Stop returns typed answers to the thread draft.
  it("keeps every answer after a blank line, even one equal to the draft's last paragraph", () => {
    const joined = ["Yes", "Yes"].reduce(appendAnswerToDraft, "Draft\n\nYes\n");
    expect(joined).toBe("Draft\n\nYes\n\nYes\n\nYes");
  });

  it("skips blank answers and starts an empty draft with the answer", () => {
    expect(appendAnswerToDraft("Draft", "  ")).toBe("Draft");
    expect(appendAnswerToDraft(" ", " Yes ")).toBe("Yes");
  });
});

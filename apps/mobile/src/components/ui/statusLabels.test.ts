import { createRequire } from "node:module";
import { describe, expect, it } from "vite-plus/test";

import { fallbackTranslate, type SafeGTFn } from "../../i18n/safeGT";
import koCatalog from "../../i18n/translations/ko.json";
import {
  localizeComputerUseStatus,
  localizeComputerUseVerdict,
  localizeHandoffKind,
  localizeMergeMethod,
  localizeNoteStatus,
  localizeRunOutcome,
  localizeStatusOrProse,
  localizeSubagentStepLabel,
  localizeThreadGroupRole,
  localizeThreadStatus,
} from "./statusLabels";

const requireFromHere = createRequire(import.meta.url);
const { hashSource } = requireFromHere("generaltranslation/id") as {
  readonly hashSource: (input: {
    readonly source: string;
    readonly context?: string;
    readonly dataFormat: "ICU";
  }) => string;
};

const koMap = koCatalog as Record<string, string>;

const koGt: SafeGTFn = (source, options) => {
  const key = hashSource({
    source,
    ...(typeof options?.$context === "string" ? { context: options.$context } : {}),
    dataFormat: "ICU",
  });
  return koMap[key] ?? fallbackTranslate(source, options);
};

describe("statusLabels", () => {
  it("formats raw thread and subagent status tokens in English and Korean without leaking snake_case", () => {
    expect(localizeThreadStatus("running", fallbackTranslate)).toBe("Running");
    expect(localizeThreadStatus("in_progress", fallbackTranslate)).toBe("Working");
    expect(localizeThreadStatus("needs_attention", fallbackTranslate)).toBe("Needs you");
    expect(localizeThreadStatus("interrupted", fallbackTranslate)).toBe("Interrupted");
    expect(localizeThreadStatus("custom_sync_state", fallbackTranslate)).toBe("Custom sync state");

    // Korean translations must resolve from ko.json (not raw English enum slugs)
    expect(localizeThreadStatus("running", koGt)).not.toBe("running");
    expect(localizeThreadStatus("running", koGt)).not.toBe("Running");
    expect(localizeThreadStatus("in_progress", koGt)).not.toBe("in_progress");
    expect(localizeThreadStatus("needs_attention", koGt)).not.toBe("needs_attention");
  });

  it("localizes known status tokens in localizeStatusOrProse while preserving multi-word prose", () => {
    expect(localizeStatusOrProse("running", fallbackTranslate)).toBe("Running");
    expect(localizeStatusOrProse("needs_human", fallbackTranslate)).toBe("Needs you");
    expect(localizeStatusOrProse("Waiting for reviewer approval on PR #42", fallbackTranslate)).toBe(
      "Waiting for reviewer approval on PR #42",
    );
    expect(localizeStatusOrProse("   ", fallbackTranslate)).toBe("");
  });

  it("localizes note statuses matching the NoteStatus contract", () => {
    expect(localizeNoteStatus("idea", fallbackTranslate)).toBe("idea");
    expect(localizeNoteStatus("doing", fallbackTranslate)).toBe("doing");
    expect(localizeNoteStatus("done", fallbackTranslate)).toBe("done");
    expect(localizeNoteStatus("idea", koGt)).not.toBe("idea");
    expect(localizeNoteStatus("doing", koGt)).not.toBe("doing");
    expect(localizeNoteStatus("done", koGt)).not.toBe("done");
  });

  it("localizes orchestration roles, handoff kinds, subagent steps, computer-use states, outcomes, and merge methods", () => {
    expect(localizeThreadGroupRole("coordinator", fallbackTranslate)).toBe("Coordinator");
    expect(localizeThreadGroupRole("coordinator", koGt)).not.toBe("Coordinator");

    expect(localizeHandoffKind("ssh_auth", fallbackTranslate)).toBe("SSH");
    expect(localizeHandoffKind("provider_oauth", fallbackTranslate)).toBe("Provider sign-in");
    expect(localizeHandoffKind("provider_oauth", koGt)).not.toBe("Provider sign-in");
    expect(localizeHandoffKind("two_factor", fallbackTranslate)).toBe("Two-factor authentication");

    expect(localizeSubagentStepLabel("tool_call", fallbackTranslate)).toBe("Tool call");
    expect(localizeSubagentStepLabel("file_edit", fallbackTranslate)).toBe("File edit");
    expect(localizeSubagentStepLabel("tool_call", koGt)).not.toBe("Tool call");

    expect(localizeComputerUseStatus("unsettled", fallbackTranslate)).toBe("Needs check");
    expect(localizeComputerUseStatus("unsettled", koGt)).not.toBe("Needs check");

    expect(localizeComputerUseVerdict("timed_out", fallbackTranslate)).toBe("Timed out");
    expect(localizeComputerUseVerdict("refused", fallbackTranslate)).toBe("Refused");
    expect(localizeComputerUseVerdict("refused", koGt)).not.toBe("Refused");

    expect(localizeRunOutcome("no_op", fallbackTranslate)).toBe("No changes");
    expect(localizeRunOutcome("no_op", koGt)).not.toBe("No changes");

    expect(localizeMergeMethod("fast-forward", fallbackTranslate)).toBe("Fast-forward");
    expect(localizeMergeMethod("squash", fallbackTranslate)).toBe("Squash");
    expect(localizeMergeMethod("fast-forward", koGt)).not.toBe("Fast-forward");
  });
});

// Shared golden vectors with crates/goat2-client-core: crates/goat2-client-core/tests/fixtures/runtime-rules.json runs
// here through the runtime zone's rules and in Rust through crates/goat2-client-core/tests/runtime_rules_golden.rs.
import { replaySharedGolden } from "@goat2/client/testing/shared-golden";
import { MessageId, type GitStackedAction, type ModelSelection } from "@goat2/contracts";
import { describe, expect, it } from "vitest";
import { modelSelectionsEqual } from "./shared/model.ts";
import { toolOutputIndicatesFailure } from "./shared/toolOutput.ts";
import { requiresDefaultBranchConfirmation } from "./state/gitActions.ts";
import { resolveUserMessagePresentation } from "./userMessage.ts";

const answers = await replaySharedGolden("tests/fixtures/runtime-rules.json", {
  defaultBranchConfirmation: (input: { readonly action: GitStackedAction; readonly isDefaultBranch: boolean }) =>
    requiresDefaultBranchConfirmation(input.action, input.isDefaultBranch),
  modelSelectionMatch: (input: { readonly left: ModelSelection; readonly right: ModelSelection }) =>
    modelSelectionsEqual(input.left, input.right),
  toolOutputFailure: (input: { readonly text: string }) => toolOutputIndicatesFailure(input.text),
  legacyAutomation: (input: { readonly id: string; readonly text: string }) => {
    const shown = resolveUserMessagePresentation({ id: MessageId.make(input.id), role: "user", text: input.text, createdBy: "agent" });
    return shown.attribution === "automation" ? { text: shown.text, taskId: shown.scheduledTaskId ?? null } : null;
  },
});

describe("runtime rule golden vectors (shared with crates/goat2-client-core)", () => {
  it.each(answers.map((a) => [a.section + " / " + a.name, a] as const))("%s", (_name, answer) => {
    expect(answer.actual).toEqual(answer.expected);
  });
});

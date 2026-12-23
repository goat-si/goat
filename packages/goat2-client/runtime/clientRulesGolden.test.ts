// Shared golden vectors with crates/goat2-client-core: crates/goat2-client-core/tests/fixtures/runtime-rules.json runs
// here through the runtime zone's rules and in Rust through crates/goat2-client-core/tests/runtime_rules_golden.rs.
import { MessageId, type ModelSelection } from "@goat2/contracts";
import { describe, expect, it } from "vitest";
import { replaySharedGolden } from "../src/testing/sharedGolden.test-utils.ts";
import { draftModelPickMatchesThread } from "./shared/model.ts";
import { toolOutputIndicatesFailure } from "./shared/toolOutput.ts";
import { resolveUserMessagePresentation } from "./userMessage.ts";

const answers = await replaySharedGolden("tests/fixtures/runtime-rules.json", {
  modelSelectionMatch: (input: { readonly left: ModelSelection; readonly right: ModelSelection }) =>
    draftModelPickMatchesThread(input.left, input.right),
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

import { ProviderInstanceId } from "@goat2/contracts";
import { describe, expect, it } from "vite-plus/test";

import {
  applyClaudePromptEffortPrefix,
  createModelSelection,
  pickModelSelection,
} from "./model.ts";

describe("applyClaudePromptEffortPrefix", () => {
  it("keeps slash commands intact when ultrathink is selected", () => {
    expect(applyClaudePromptEffortPrefix("/compact", "ultrathink")).toBe("/compact");
    expect(applyClaudePromptEffortPrefix(" /compact keep recent errors ", "ultrathink")).toBe(
      "/compact keep recent errors",
    );
    expect(applyClaudePromptEffortPrefix(" /review src/model.ts ", "ultrathink")).toBe(
      "/review src/model.ts",
    );
    expect(applyClaudePromptEffortPrefix("/security-review", "ultrathink")).toBe(
      "/security-review",
    );
    expect(applyClaudePromptEffortPrefix("/plugin:skill run", "ultrathink")).toBe(
      "/plugin:skill run",
    );
    expect(applyClaudePromptEffortPrefix("/deploy.prod to staging", "ultrathink")).toBe(
      "/deploy.prod to staging",
    );
  });

  it("still adds the ultrathink prefix to ordinary prompts", () => {
    expect(applyClaudePromptEffortPrefix("Investigate this failure", "ultrathink")).toBe(
      "Ultrathink:\nInvestigate this failure",
    );
    expect(applyClaudePromptEffortPrefix("/home/sam/app.ts crashed on load", "ultrathink")).toBe(
      "Ultrathink:\n/home/sam/app.ts crashed on load",
    );
  });
});

it("retains traits only for the same model and provider instance", () => {
  const instanceId = ProviderInstanceId.make("codex");
  const selection = createModelSelection(instanceId, "model-a", [
    { id: "reasoningEffort", value: "high" },
  ]);
  expect(pickModelSelection(selection, instanceId, "model-a")).toEqual(selection);
  expect(pickModelSelection(selection, instanceId, "model-b")).toEqual({
    instanceId,
    model: "model-b",
  });
  const other = ProviderInstanceId.make("other");
  expect(pickModelSelection(selection, other, "model-a")).toEqual({
    instanceId: other,
    model: "model-a",
  });
  expect(pickModelSelection(null, instanceId, "model-a")).toEqual({ instanceId, model: "model-a" });
  expect(pickModelSelection(null, instanceId, "model-a", selection)).toEqual(selection);
  expect(pickModelSelection(selection, other, "model-a", selection)).toEqual({
    instanceId: other,
    model: "model-a",
  });
});

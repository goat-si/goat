import { expect, it } from "vitest";
import { fallbackTextGenerationModelSelection } from "./serverSettingsTextGeneration.ts";

it("uses Big Pickle when only OpenCode is enabled", () => {
  expect(
    fallbackTextGenerationModelSelection({}, (instanceId) => instanceId === "opencode"),
  ).toEqual({ instanceId: "opencode", model: "opencode/big-pickle" });
});

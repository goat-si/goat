import { ProviderInstanceId } from "@goat2/contracts";
import { expect, it } from "vitest";
import { createModelSelection } from "@goat2/client/runtime/shared/model";
import { fallbackTextGenerationModelSelection } from "./serverSettingsTextGeneration.ts";

it("settings normalization picks OmO's default model", () => {
  const omo = ProviderInstanceId.make("omo");
  expect(fallbackTextGenerationModelSelection({}, (instanceId) => instanceId === omo)).toEqual(
    createModelSelection(omo, "default"),
  );
});

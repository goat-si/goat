import * as Schema from "effect/Schema";
import { expect, it } from "vite-plus/test";
import { ServerSettings, ServerSettingsPatch } from "./settings.ts";

it("defaults streaming checkpoints off and accepts explicit settings updates", () => {
  const decodeSettings = Schema.decodeUnknownSync(ServerSettings);
  const decodePatch = Schema.decodeUnknownSync(ServerSettingsPatch);
  expect(decodeSettings({}).streamingCheckpoints).toBe(false);
  expect(decodeSettings({ streamingCheckpoints: true }).streamingCheckpoints).toBe(true);
  expect(decodePatch({ streamingCheckpoints: true })).toEqual({ streamingCheckpoints: true });
  expect(() => decodePatch({ streamingCheckpoints: "true" })).toThrow();
});

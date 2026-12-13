import * as Schema from "effect/Schema";
import { describe, expect, it } from "vite-plus/test";
import { SETTINGS_ACCESS } from "./agentSurface/settingsAccess.ts";
import {
  MAX_ALLOWED_MODEL_PROVIDERS,
  normalizeAllowedModelProvider,
} from "./allowedModelProviders.ts";
import { ServerSettings, ServerSettingsPatch } from "./settings.ts";

const decodeServerSettings = Schema.decodeUnknownSync(ServerSettings);
const decodeServerSettingsPatch = Schema.decodeUnknownSync(ServerSettingsPatch);

describe("allowedModelProviders settings contract", () => {
  it("defaults to empty (unrestricted) and normalizes valid entries", () => {
    expect(decodeServerSettings({}).allowedModelProviders).toEqual([]);
    expect(
      decodeServerSettingsPatch({
        allowedModelProviders: [" codex ", "claudeAgent", "antigravity:pro_1"],
      }),
    ).toEqual({
      allowedModelProviders: ["codex", "claudeAgent", "antigravity:pro_1"],
    });
  });

  it("rejects blank, control-char, path-like, or oversized lists fail-closed", () => {
    for (const bad of ["", "   ", "codex\n", "a b", "foo/bar", "../etc", "a;b"]) {
      expect(normalizeAllowedModelProvider(bad)).toBeNull();
      expect(() => decodeServerSettingsPatch({ allowedModelProviders: [bad] })).toThrow();
    }
    const tooMany = Array.from({ length: MAX_ALLOWED_MODEL_PROVIDERS + 1 }, (_, i) => `p${i}`);
    expect(() => decodeServerSettingsPatch({ allowedModelProviders: tooMany })).toThrow();
  });

  it("classifies allowedModelProviders as person-only in SETTINGS_ACCESS", () => {
    expect(SETTINGS_ACCESS.allowedModelProviders.access).toBe("person");
  });
});

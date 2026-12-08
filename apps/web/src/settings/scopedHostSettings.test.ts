import { describe, expect, it } from "vitest";
import {
  DEFAULT_HOST_SETTINGS as CLIENT_DEFAULT_HOST_SETTINGS,
  DEFAULT_TEXT_GENERATION_MODEL_SELECTION as CLIENT_DEFAULT_TEXT_GENERATION_MODEL_SELECTION,
} from "@goat2/client";
import { DEFAULT_HOST_SETTINGS, DEFAULT_TEXT_GENERATION_MODEL_SELECTION } from "./scopedHostSettings.ts";

// The fields the hand-kept web copy left out before it moved to @goat2/client (P3-2).
const FIELDS_THE_WEB_COPY_MISSED = [
  "computerUseEnabled",
  "cuaStrictInputGuards",
  "showAgentCursor",
  "cursorNameLabel",
  "cursorWindowBorder",
  "memoryEnabled",
  "memorySyncEnabled",
  "memoryEpisodicRetention",
  "memoryDreamEnabled",
  "memoryDreamRequireL1Approval",
  "memorySemanticEnabled",
  "automaticGitFetchInterval",
  "tailscaleProxyRouting",
  "cliProxyEnabled",
  "pullRequestWatchPolicy",
] as const;

describe("scopedHostSettings defaults", () => {
  it("are the shared @goat2/client HostSettings defaults, every field included", () => {
    expect(DEFAULT_HOST_SETTINGS).toEqual(CLIENT_DEFAULT_HOST_SETTINGS);
    expect(Object.keys(DEFAULT_HOST_SETTINGS).sort()).toEqual(Object.keys(CLIENT_DEFAULT_HOST_SETTINGS).sort());
    expect(DEFAULT_TEXT_GENERATION_MODEL_SELECTION).toEqual(CLIENT_DEFAULT_TEXT_GENERATION_MODEL_SELECTION);
  });

  it("carry the 15 fields the old web copy dropped, with the host's values", () => {
    expect(FIELDS_THE_WEB_COPY_MISSED).toHaveLength(15);
    for (const field of FIELDS_THE_WEB_COPY_MISSED) {
      expect(DEFAULT_HOST_SETTINGS, field).toHaveProperty(field);
      expect(DEFAULT_HOST_SETTINGS[field], field).toEqual(CLIENT_DEFAULT_HOST_SETTINGS[field]);
    }
    expect(DEFAULT_HOST_SETTINGS.computerUseEnabled).toBe(true);
    expect(DEFAULT_HOST_SETTINGS.memoryEpisodicRetention).toBe("90d");
    expect(DEFAULT_HOST_SETTINGS.automaticGitFetchInterval).toBe(30_000);
  });
});

import { describe, expect, it } from "vite-plus/test";
import * as Schema from "effect/Schema";
import { ServerSettings } from "./settings.ts";
import { ProviderHostCloudReadiness, ProviderHostProviderState } from "./providerHostSync.ts";

describe("retired provider compatibility", () => {
  it("decodes old provider settings", () => {
    const settings = Schema.decodeUnknownSync(ServerSettings)({ providerInstances: {
      cursor: { driver: "cursor", enabled: false },
      cursorCloud: { driver: "cursorCloud", enabled: false },
      "gemini-cli": { driver: "gemini-cli", enabled: false },
      "acp-gemini": { driver: "acpRegistry", config: { agentId: "gemini" }, enabled: false },
    } });
    expect(Object.keys(settings.providerInstances)).toEqual(["cursor", "cursorCloud", "gemini-cli", "acp-gemini"]);
  });

  it("decodes old host provider states and readiness payloads", () => {
    const decode = Schema.decodeUnknownSync(ProviderHostProviderState);
    for (const driver of ["cursor", "gemini-cli"]) {
      expect(decode({ driver, displayName: driver, installed: true, version: null,
        auth: "unknown", installMethod: "manual", loginMethod: "terminal" }).driver).toBe(driver);
    }
    const cell = { instanceId: "test", ready: false, activeRuns: 0 };
    expect(() => Schema.decodeUnknownSync(ProviderHostCloudReadiness)({
      claudeCloud: cell, cursorCloud: cell, devinCloud: cell,
    })).not.toThrow();
  });
});

import { describe, expect, it } from "vite-plus/test";
import * as Schema from "effect/Schema";
import { ServerSettings } from "./settings.ts";
import { CloudHoldersInput, CloudHoldersResult, CloudLaunchInput, CloudRunSummary } from "./cloudAgents.ts";
import {
  ProviderHostCloudReadiness,
  ProviderHostProviderState,
  ProviderSyncInput,
  ProviderSyncState,
} from "./providerHostSync.ts";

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

  it("decodes what an older host still reports, and refuses a new action", () => {
    const holders = [
      { provider: "cursorCloud", host: null, ready: true, runtime: "current" },
      { provider: "claudeCloud", host: null, ready: true, runtime: "current" },
    ];
    expect(Schema.decodeUnknownSync(CloudHoldersResult)({ holders }).holders).toHaveLength(2);
    const run = { threadId: "t1", provider: "cursorCloud", instanceId: "cursorCloud", title: "Old run",
      status: "succeeded", tracking: "polled", repository: "goat-si/goat", registered: true, updatedAt: "2026-12-01T00:00:00Z" };
    expect(Schema.decodeUnknownSync(CloudRunSummary)(run).provider).toBe("cursorCloud");
    const sync = { syncId: "s1", driver: "cursor", version: null, login: true,
      startedAt: "2026-12-01T00:00:00Z", done: false, hosts: [] };
    expect(Schema.decodeUnknownSync(ProviderSyncState)(sync).driver).toBe("cursor");

    expect(() => Schema.decodeUnknownSync(ProviderSyncInput)({ driver: "cursor" })).toThrow();
    expect(() => Schema.decodeUnknownSync(CloudHoldersInput)({ provider: "cursorCloud" })).toThrow();
    const launch = { provider: "cursorCloud", repo: "goat-si/goat", prompt: "go" };
    expect(() => Schema.decodeUnknownSync(CloudLaunchInput)(launch)).toThrow();
  });
});

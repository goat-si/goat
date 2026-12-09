import assert from "node:assert/strict";
import { describe, it } from "node:test";
import { createSecretFence } from "./AutomationSecretFence.ts";

describe("secret fence: hibernation poster view (P4-E)", () => {
  it("lists every secret filled in any thread, once", () => {
    const fence = createSecretFence();
    assert.deepEqual(fence.allFilledSecrets(), []);
    const fill = (threadKey: string, runtimeTabId: string, secrets: string[]) =>
      fence.recordFill({ runtimeTabId, threadKey, origin: "https://example.com", failClosed: false, loaderIds: ["l"], historyEntryIds: [1], secrets });
    fill("thread-a", "tab-a", ["alpha-secret", "shared-secret"]);
    fill("thread-b", "tab-b", ["shared-secret", "beta-secret"]);
    assert.deepEqual([...fence.allFilledSecrets()].sort(), ["alpha-secret", "beta-secret", "shared-secret"]);
    assert.equal(fence.hasTabFence("tab-a"), true);
    assert.equal(fence.hasTabFence("tab-c"), false);
    fence.clear();
    assert.deepEqual(fence.allFilledSecrets(), []);
  });
});

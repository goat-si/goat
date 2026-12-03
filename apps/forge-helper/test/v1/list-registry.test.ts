import assert from "node:assert/strict";
import { test } from "node:test";
import { createV1Driver, parseV1Settings } from "../../src/drivers/registry.ts";
import type { ProviderRuntime } from "../../src/drivers/runtime.ts";

test("list rejects missing credentials and leaves non-GitHub providers unavailable", async () => {
  const runtime = { dispose: async () => {} } as unknown as ProviderRuntime;
  const driver = createV1Driver(parseV1Settings(undefined), { runtime, factories: {
    gitlab: async () => ({ kind: "gitlab", status: async () => { throw Error("unused"); }, getPullRequest: async () => { throw Error("unused"); }, getPullRequestDetail: async () => { throw Error("unused"); } }),
  } });
  const signal = new AbortController().signal;
  const key = { cwd: "/repo", host: "git.example", repository: "a/b", scopeId: "scope", state: "all", involvement: "all", limit: 20 } as const;
  try {
    await assert.rejects(driver.listPullRequests!(key, signal, {}), { code: "unauthenticated" });
    await assert.rejects(driver.listPullRequests!(key, signal, { credential: { provider: "gitlab", origin: "https://git.example", account: null, sourceFingerprint: "fixture", value: "fixture-only" } }), { code: "unavailable" });
  } finally { await driver.dispose(); }
});

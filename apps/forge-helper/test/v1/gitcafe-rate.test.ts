import { test } from "node:test";
import assert from "node:assert/strict";
import { makeProviderRuntime } from "../../src/drivers/runtime.ts";
import { createGitCafeAdapter } from "../../src/drivers/gitcafe.ts";
import { settingsWith } from "../support/fakes.ts";

const snapshot = { provider: "gitcafe", origin: "https://git.cafe", account: "alice", sourceFingerprint: "synthetic-a", value: "synthetic-secret" };
const key = { cwd: "/", host: "git.cafe", repository: "acme/repo", number: 7 };

test("GitCafe forwards a 429 and Retry-After without provider text", async () => {
  const retryAt = Math.floor((Date.now() + 180_000) / 1000) * 1000;
  const fetch = globalThis.fetch;
  globalThis.fetch = (async (input) => {
    assert.equal(new URL(input instanceof Request ? input.url : String(input)).origin, "https://git.cafe");
    return new Response("synthetic-private", { status: 429, headers: { "retry-after": new Date(retryAt).toUTCString() } });
  }) as typeof globalThis.fetch;
  const runtime = makeProviderRuntime({ get: () => settingsWith() });
  try {
    const adapter = await createGitCafeAdapter(runtime);
    for (const invoke of [() => adapter.getPullRequest(key, snapshot, new AbortController().signal),
      () => adapter.status({ credential: snapshot }, new AbortController().signal)]) {
      await assert.rejects(invoke(), (error: any) => error.code === "rate_limited" && error.retryAt === retryAt && !error.message.includes("private"));
    }
  } finally { await runtime.dispose(); globalThis.fetch = fetch; }
});

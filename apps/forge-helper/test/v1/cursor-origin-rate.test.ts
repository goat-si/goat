import { test } from "node:test";
import assert from "node:assert/strict";
import { makeProviderRuntime } from "../../src/drivers/runtime.ts";
import { createCursorOriginAdapter } from "../../src/drivers/cursor-origin.ts";
import { settingsWith } from "../support/fakes.ts";

const snapshot = { provider: "cursor-origin", origin: "https://origin.cursor.com", account: "alice", sourceFingerprint: "synthetic-a", value: "synthetic-secret" };
const key = { cwd: "/", host: "origin.cursor.com", repository: "acme/repo", number: 7 };

test("Cursor Origin forwards a 429 and Retry-After without provider text", async () => {
  const retryAt = Math.floor((Date.now() + 180_000) / 1000) * 1000;
  const fetch = globalThis.fetch;
  globalThis.fetch = (async (input) => {
    assert.equal(new URL(input instanceof Request ? input.url : String(input)).origin, "https://api.cursor.com");
    return new Response("synthetic-private", { status: 429, headers: { "retry-after": new Date(retryAt).toUTCString() } });
  }) as typeof globalThis.fetch;
  const runtime = makeProviderRuntime({ get: () => settingsWith() });
  try {
    const adapter = await createCursorOriginAdapter(runtime);
    for (const invoke of [() => adapter.getPullRequest(key, snapshot, new AbortController().signal),
      () => adapter.getPullRequestDetail(key, snapshot, new AbortController().signal)]) {
      await assert.rejects(invoke(), (error: any) => error.code === "rate_limited" && error.retryAt === retryAt && !error.message.includes("private"));
    }
  } finally { await runtime.dispose(); globalThis.fetch = fetch; }
});

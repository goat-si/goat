import { test } from "node:test";
import assert from "node:assert/strict";
import { createServer } from "node:http";
import { once } from "node:events";
import { makeProviderRuntime } from "../../src/drivers/runtime.ts";
import { createAzureDevOpsAdapter } from "../../src/drivers/azure-devops.ts";

test("Azure DevOps advertises its unproven activation and refuses before any request", async () => {
  let calls = 0;
  const server = createServer((_req, res) => { calls++; res.writeHead(302, { location: "http://127.0.0.1:1/stolen" }); res.end(); });
  server.listen(0, "127.0.0.1"); await once(server, "listening");
  const address = server.address(); assert.ok(address && typeof address !== "string");
  const origin = `http://127.0.0.1:${address.port}`;
  const runtime = makeProviderRuntime({ get: () => ({ sourceControlHosts: {} }) as any });
  const credential = { provider: "azure-devops", origin, account: "test", sourceFingerprint: "one", value: "synthetic-token" };
  const key = { cwd: "/", host: new URL(origin).host, repository: "org/project/repo", number: 7 };
  const signal = new AbortController().signal;
  try {
    const adapter = await createAzureDevOpsAdapter(runtime);
    const status = await adapter.status({ credential }, signal);
    assert.equal(status.status, "missing"); assert.match(status.detail!, /unavailable/);
    await assert.rejects(adapter.getPullRequest(key, credential, signal), (error: any) => error.code === "unavailable");
    await assert.rejects(adapter.getPullRequestDetail(key, credential, signal), (error: any) => error.code === "unavailable");
    assert.equal(calls, 0);
    const aborted = new AbortController(); aborted.abort();
    await assert.rejects(adapter.getPullRequest(key, credential, aborted.signal), (error: any) => error.code === "cancelled");
  } finally { await runtime.dispose(); server.close(); }
});

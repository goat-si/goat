import { test } from "node:test";
import assert from "node:assert/strict";
import { createServer } from "node:http";
import { once } from "node:events";
import { makeProviderRuntime } from "../../src/drivers/runtime.ts";

test("Bitbucket comment writes do not replay a redirected request", async () => {
  const { createBitbucketAdapter } = await import("../../src/drivers/bitbucket.ts");
  const calls: string[] = [];
  const server = createServer((req, res) => { calls.push(req.method ?? ""); res.writeHead(307, { location: "/replayed" }); res.end(); });
  server.listen(0, "127.0.0.1"); await once(server, "listening");
  const address = server.address(); assert.ok(address && typeof address !== "string");
  const origin = `http://127.0.0.1:${address.port}`;
  process.env.GOAT_BITBUCKET_API_BASE_URL = `${origin}/2.0`;
  const runtime = makeProviderRuntime({ get: () => ({ sourceControlHosts: {} }) as never, trustedHosts: () => [new URL(origin).host] });
  try {
    const adapter = await createBitbucketAdapter(runtime);
    const key = { cwd: "/", host: new URL(origin).host, repository: "acme/web", number: 7 };
    const credential = { provider: "bitbucket", origin, account: "test", sourceFingerprint: "fixture", value: "synthetic", secretKind: "accessToken" as const };
    await assert.rejects(adapter.writePullRequest!("pr.comment", key, { body: "hello" }, credential, new AbortController().signal));
    assert.equal(calls.filter((method) => method === "POST").length, 1);
  } finally { await runtime.dispose(); server.closeAllConnections(); server.close(); delete process.env.GOAT_BITBUCKET_API_BASE_URL; }
});

test("Bitbucket comment sends one request using its admitted credential", async () => {
  const { createBitbucketAdapter } = await import("../../src/drivers/bitbucket.ts");
  const calls: Array<{ path: string; method: string; auth: string | undefined }> = [];
  const server = createServer((req, res) => { calls.push({ path: req.url ?? "", method: req.method ?? "", auth: req.headers.authorization }); res.setHeader("content-type", "application/json"); res.end("{}"); });
  server.listen(0, "127.0.0.1"); await once(server, "listening");
  const address = server.address(); assert.ok(address && typeof address !== "string");
  const origin = `http://127.0.0.1:${address.port}`;
  process.env.GOAT_BITBUCKET_API_BASE_URL = `${origin}/2.0`;
  const runtime = makeProviderRuntime({ get: () => ({ sourceControlHosts: {} }) as never, trustedHosts: () => [new URL(origin).host] });
  try {
    const adapter = await createBitbucketAdapter(runtime);
    const key = { cwd: "/", host: new URL(origin).host, repository: "acme/web", number: 7 };
    const credential = { provider: "bitbucket", origin, account: "test", sourceFingerprint: "fixture", value: "synthetic", secretKind: "accessToken" as const };
    await adapter.writePullRequest!("pr.comment", key, { body: "hello" }, credential, new AbortController().signal);
    assert.equal(calls.length, 1);
    assert.deepEqual(calls[0], { path: "/2.0/repositories/acme/web/pullrequests/7/comments", method: "POST", auth: "Bearer synthetic" });
  } finally { await runtime.dispose(); server.closeAllConnections(); server.close(); delete process.env.GOAT_BITBUCKET_API_BASE_URL; }
});

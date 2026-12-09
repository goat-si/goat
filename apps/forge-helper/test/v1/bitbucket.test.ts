import { test } from "node:test";
import assert from "node:assert/strict";
import { createServer } from "node:http";
import { once } from "node:events";
import { makeProviderRuntime } from "../../src/drivers/runtime.ts";
import { driver } from "../../../../packages/v1/source-control-bitbucket/src/server/driver.ts";
import { settingsWith } from "../support/fakes.ts";

test("Bitbucket adapter scopes credentials, redirects and failures to each real-driver call", async () => {
  const { createBitbucketAdapter } = await import("../../src/drivers/bitbucket.ts");
  let foreign = 0;
  const other = createServer((_req, res) => { foreign++; res.end("{}"); });
  other.listen(0, "127.0.0.1"); await once(other, "listening");
  const oa = other.address(); assert.ok(oa && typeof oa !== "string");
  const seen: Array<{ path: string; auth: string | undefined }> = [];
  let mode = "ok";
  let started!: () => void;
  const requestStarted = new Promise<void>((resolve) => { started = resolve; });
  const server = createServer((req, res) => {
    const path = req.url ?? ""; const auth = req.headers.authorization;
    seen.push({ path, auth });
    if (mode === "abort") { started(); return; }
    if (path.includes("/pullrequests/7?") || path === "/2.0/renamed") {
      if (mode === "cross") { res.writeHead(302, { location: `http://127.0.0.1:${oa.port}/stolen` }); res.end(); return; }
      if (mode === "same" && path !== "/2.0/renamed") { res.writeHead(302, { location: "/2.0/renamed" }); res.end(); return; }
      if (mode === "401" || mode === "404") { res.writeHead(Number(mode)); res.end("synthetic-error"); return; }
      if (mode === "malformed") { res.end("{broken"); return; }
      if (mode === "rate" && auth === "Bearer synthetic-one") { res.writeHead(429); res.end(); return; }
      const owner = auth === "Bearer synthetic-one" ? "one" : auth === "Bearer synthetic-two" ? "two" : auth === "Bearer synthetic-rotated" ? "rotated" : "basic";
      res.end(JSON.stringify({ id: 7, title: owner, description: "body", state: "OPEN", created_on: "2026-01-01T00:00:00Z", updated_on: "2026-01-01T00:00:00Z", source: { branch: { name: "feature" }, commit: { hash: "abcdef0" } }, destination: { branch: { name: "main" } }, links: { html: { href: mode === "wrong-url" ? "https://other.test/acme/web/pull-requests/7" : `http://${req.headers.host}/acme/web/pull-requests/7` } } })); return;
    }
    if (mode === "bad-checks" && path.includes("/statuses")) { res.end("{broken"); return; }
    res.setHeader("content-type", "application/json");
    if (path === "/2.0/user") res.end(JSON.stringify({ nickname: "viewer" }));
    else res.end(JSON.stringify({ values: [] }));
  });
  server.listen(0, "127.0.0.1"); await once(server, "listening");
  const address = server.address(); assert.ok(address && typeof address !== "string");
  const origin = `http://127.0.0.1:${address.port}`;
  process.env.GOAT_BITBUCKET_API_BASE_URL = `${origin}/2.0`;
  process.env.GOAT_BITBUCKET_ACCESS_TOKEN = "synthetic-ambient";
  const runtime = makeProviderRuntime({ get: () => settingsWith({ bitbucket: { accessToken: "synthetic-stale", apiToken: "synthetic-stale", email: "wrong@example.test" } }), trustedHosts: () => [new URL(origin).host] });
  const snapshot = (value: string, account: string | null = null, secretKind: "accessToken" | "apiToken" = "accessToken") => ({ provider: "bitbucket", origin, account, sourceFingerprint: value, secretKind, value });
  const key = { cwd: "/", host: new URL(origin).host, repository: "acme/web", number: 7 };
  const signal = new AbortController().signal;
  try {
    const adapter = await createBitbucketAdapter(runtime);
    assert.deepEqual((await adapter.status({ credential: snapshot("synthetic-one") }, signal)).auth, { status: "authenticated", account: "viewer", host: key.host, detail: null });
    const [one, two] = await Promise.all([adapter.getPullRequestDetail(key, snapshot("synthetic-one"), signal), adapter.getPullRequestDetail(key, snapshot("synthetic-two"), signal)]);
    assert.equal(one.summary.title, "one"); assert.equal(two.summary.title, "two"); assert.equal(one.body, "body");
    assert.equal((await adapter.getPullRequest(key, snapshot("synthetic-rotated"), signal)).title, "rotated");
    assert.equal((await adapter.getPullRequest(key, snapshot("synthetic-api", "person@example.test", "apiToken"), signal)).title, "basic");
    assert.equal((await adapter.getPullRequest(key, snapshot("synthetic-one", "person@example.test", "accessToken"), signal)).title, "one");
    const { secretKind: _kind, ...untyped } = snapshot("synthetic-one", "person@example.test");
    const beforeInvalidKinds = seen.length;
    await assert.rejects(adapter.getPullRequest(key, untyped, signal), (error: any) => error.code === "unavailable");
    await assert.rejects(adapter.getPullRequest(key, { ...untyped, secretKind: "unknown" } as never, signal), (error: any) => error.code === "unavailable");
    assert.equal(seen.length, beforeInvalidKinds);
    assert.ok(seen.some((x) => x.auth === `Basic ${Buffer.from("person@example.test:synthetic-api").toString("base64")}`));
    for (const token of ["synthetic-one", "synthetic-two"]) assert.ok(seen.filter((x) => x.auth === `Bearer ${token}`).length >= 5);
    assert.ok(seen.every((x) => !x.auth?.includes("synthetic-ambient") && !x.auth?.includes("synthetic-stale")));
    for (const [condition, code] of [["malformed", "transport"], ["wrong-url", "transport"], ["401", "unavailable"], ["404", "not_found"], ["cross", "transport"]] as const) {
      mode = condition;
      const before = seen.length;
      await assert.rejects(adapter.getPullRequest(key, snapshot("synthetic-one"), signal), (error: any) => error.code === code && !error.message.includes("synthetic"));
      if (condition === "401" || condition === "404") assert.equal(seen.length - before, 1);
    }
    assert.equal(foreign, 0);
    mode = "bad-checks";
    await assert.rejects(adapter.getPullRequestDetail(key, snapshot("synthetic-one"), signal), (error: any) => error.code === "transport");
    mode = "same";
    assert.equal((await adapter.getPullRequest(key, snapshot("synthetic-one"), signal)).title, "one");
    assert.ok(seen.some((x) => x.path === "/2.0/renamed" && x.auth === "Bearer synthetic-one"));
    const count = seen.length;
    await assert.rejects(adapter.getPullRequest({ ...key, host: "wrong.test" }, snapshot("synthetic-one"), signal), (error: any) => error.code === "unavailable");
    assert.equal(seen.length, count);
    await assert.rejects(adapter.getPullRequest(key, { ...snapshot("synthetic-one"), origin: origin.replace("http:", "https:") }, signal), (error: any) => error.code === "transport");
    assert.equal(seen.length, count);
    mode = "rate";
    await assert.rejects(adapter.getPullRequest(key, snapshot("synthetic-one"), signal), (error: any) => error.code === "rate_limited");
    const afterRateLimit = seen.length;
    await assert.rejects(adapter.getPullRequest(key, snapshot("synthetic-one"), signal), (error: any) => error.code === "rate_limited" && typeof error.retryAt === "number");
    assert.equal(seen.length, afterRateLimit);
    assert.equal((await adapter.getPullRequest(key, snapshot("synthetic-two"), signal)).title, "two");
    assert.equal((await adapter.getPullRequest(key, snapshot("synthetic-rotated"), signal)).title, "rotated");
    mode = "abort";
    const controller = new AbortController();
    const operation = adapter.getPullRequest(key, snapshot("synthetic-two"), controller.signal);
    await requestStarted; controller.abort();
    await assert.rejects(operation, (error: any) => error.code === "cancelled");
  } finally {
    await runtime.dispose(); server.closeAllConnections(); server.close(); other.close();
    delete process.env.GOAT_BITBUCKET_API_BASE_URL; delete process.env.GOAT_BITBUCKET_ACCESS_TOKEN;
  }
});

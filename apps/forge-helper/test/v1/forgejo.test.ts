import { test } from "node:test";
import assert from "node:assert/strict";
import { createServer } from "node:http";
import { once } from "node:events";
import { makeProviderRuntime, requestCredential, type ProviderRuntime } from "../../src/drivers/runtime.ts";
import type * as EffectType from "effect/Effect";
import { driver } from "../../../../packages/v1/source-control-forgejo/src/server/driver.ts";
import { settingsWith } from "../support/fakes.ts";

test("Forgejo comment writes do not replay a redirected request", async () => {
  const { createForgejoAdapter } = await import("../../src/drivers/forgejo.ts");
  let calls = 0;
  const server = createServer((_req, res) => { calls++; res.writeHead(307, { location: "/replayed" }); res.end(); });
  server.listen(0, "127.0.0.1"); await once(server, "listening");
  const address = server.address(); assert.ok(address && typeof address !== "string");
  const origin = `http://127.0.0.1:${address.port}`;
  const runtime = makeProviderRuntime({ get: () => ({ sourceControlHosts: {} }) as never });
  try {
    const adapter = await createForgejoAdapter(runtime);
    const key = { cwd: "/", host: new URL(origin).host, repository: "acme/web", number: 7 };
    const credential = { provider: "forgejo", origin, account: "test", sourceFingerprint: "fixture", value: "synthetic" };
    await assert.rejects(adapter.writePullRequest!("pr.comment", key, { body: "hello" }, credential, new AbortController().signal));
    assert.equal(calls, 1);
  } finally { await runtime.dispose(); server.closeAllConnections(); server.close(); }
});

// The pinned driver's old fj/tea account lookup cannot use this snapshot. This test exercises
// the real pull-request provider, not a mock implementation of the provider interface.
test("real Forgejo summary sends only the admitted credential to the admitted host", async () => {
  const calls: string[] = [];
  const server = createServer((req, res) => {
    calls.push(String(req.headers.authorization));
    res.setHeader("content-type", "application/json");
    res.end(JSON.stringify({ number: 7, title: "Synthetic", body: "body", html_url: "https://example.test/pr/7", user: { login: "test" }, state: "open", merged: false, head: { ref: "feature", sha: "head", repo: null }, base: { ref: "main", sha: "base", repo: null }, created_at: "2026-01-01T00:00:00Z", updated_at: "2026-01-01T00:00:00Z", closed_at: null, merged_at: null, labels: [] }));
  });
  server.listen(0, "127.0.0.1"); await once(server, "listening");
  const address = server.address(); assert.ok(address && typeof address !== "string");
  const origin = `http://127.0.0.1:${address.port}`;
  const runtime = makeProviderRuntime({ get: () => settingsWith() });
  try {
    const instance = await runtime.build(driver.make);
    const credential = { provider: "forgejo", origin, account: "test", sourceFingerprint: "one", value: "synthetic-one" };
    const result = await runtime.run(instance.pullRequests!.getChangeRequestSummary!({ cwd: "/", repository: "acme/web", host: new URL(origin).host, number: 7 }), { credential: requestCredential(credential), signal: new AbortController().signal });
    assert.equal(result.title, "Synthetic");
    assert.deepEqual(calls, ["token synthetic-one"]);
  } finally { await runtime.dispose(); server.close(); }
});

test("Forgejo adapter isolates accounts and rotation, maps errors, enforces redirects, and cancels", async () => {
  const { createForgejoAdapter } = await import("../../src/drivers/forgejo.ts");
  let foreign = 0;
  const other = createServer((_req, res) => { foreign++; res.end("{}"); });
  other.listen(0, "127.0.0.1"); await once(other, "listening");
  const otherAddress = other.address(); assert.ok(otherAddress && typeof otherAddress !== "string");
  const seen: Array<{ path: string; auth: string | undefined }> = [];
  let mode = "ok";
  let started!: () => void;
  let requestStarted = new Promise<void>((resolve) => { started = resolve; });
  const server = createServer((req, res) => {
    const path = req.url ?? "";
    seen.push({ path, auth: req.headers.authorization });
    if (mode === "abort") { started(); return; }
    if (path.startsWith("/api/v1/repos/acme/web/pulls/7")) {
      if (mode === "cross") { res.writeHead(302, { location: `http://127.0.0.1:${otherAddress.port}/stolen` }); res.end(); return; }
      if (mode === "same") { res.writeHead(302, { location: "/api/v1/renamed" }); res.end(); return; }
      if (mode === "401" || mode === "404" || mode === "429") { res.writeHead(Number(mode)); res.end("synthetic-error-body"); return; }
      if (mode === "malformed") { res.end("{broken"); return; }
    }
    res.setHeader("content-type", "application/json");
    if (path === "/api/v1/user") res.end(JSON.stringify({ login: req.headers.authorization?.endsWith("two") ? "second" : "first" }));
    else if (path.startsWith("/api/v1/repos/acme/web/statuses/")) res.end("[]");
    else if (path.startsWith("/api/v1/repos/acme/web/branches/")) res.end("{}");
    else if (path === "/api/v1/repos/acme/web") res.end(JSON.stringify({ full_name: "acme/web", permissions: { push: true, admin: false } }));
    else res.end(JSON.stringify({ number: 7, title: req.headers.authorization?.endsWith("one") ? "one" : req.headers.authorization?.endsWith("two") ? "two" : "rotated", body: "body", html_url: mode === "wrong-url" ? "https://other.test/acme/web/pulls/7" : `http://${req.headers.host}/acme/web/pulls/7`, user: { login: "test" }, state: "open", merged: false, head: { ref: "feature", sha: "head", repo: null }, base: { ref: "main", sha: "base", repo: null }, created_at: "2026-01-01T00:00:00Z", updated_at: "2026-01-01T00:00:00Z", closed_at: null, merged_at: null, labels: [] }));
  });
  server.listen(0, "127.0.0.1"); await once(server, "listening");
  const address = server.address(); assert.ok(address && typeof address !== "string");
  const origin = `http://127.0.0.1:${address.port}`;
  const runtime = makeProviderRuntime({ get: () => settingsWith() });
  const snapshot = (value: string) => ({ provider: "forgejo", origin, account: "account", sourceFingerprint: value, value });
  const key = { cwd: "/", host: new URL(origin).host, repository: "acme/web", number: 7 };
  const signal = new AbortController().signal;
  try {
    const adapter = await createForgejoAdapter(runtime);
    assert.deepEqual((await adapter.status({ credential: snapshot("synthetic-two") }, signal)).auth, { status: "authenticated", account: "second", host: key.host, detail: null });
    const [one, two] = await Promise.all([adapter.getPullRequestDetail(key, snapshot("synthetic-one"), signal), adapter.getPullRequestDetail(key, snapshot("synthetic-two"), signal)]);
    assert.equal(one.summary.title, "one"); assert.equal(two.summary.title, "two");
    assert.equal(one.body, "body"); assert.equal(one.headSha, "head");
    assert.equal((await adapter.getPullRequest(key, snapshot("synthetic-rotated"), signal)).title, "rotated");
    for (const token of ["synthetic-one", "synthetic-two"]) {
      assert.ok(seen.filter((x) => x.auth === `token ${token}`).length >= 5);
    }
    for (const [condition, code] of [["malformed", "transport"], ["wrong-url", "transport"], ["401", "unavailable"], ["404", "not_found"], ["429", "rate_limited"], ["cross", "transport"]] as const) {
      mode = condition;
      const before = seen.length;
      await assert.rejects(adapter.getPullRequest(key, snapshot("synthetic-one"), signal), (error: any) => error.code === code && !error.message.includes("synthetic"));
      if (condition === "401" || condition === "404" || condition === "429") assert.equal(seen.length - before, 1);
    }
    assert.equal(foreign, 0);
    mode = "same";
    assert.equal((await adapter.getPullRequest(key, snapshot("synthetic-one"), signal)).title, "one");
    assert.ok(seen.some((call) => call.path === "/api/v1/renamed" && call.auth === "token synthetic-one"));
    const count = seen.length;
    await assert.rejects(adapter.getPullRequest({ ...key, host: "wrong.test" }, snapshot("synthetic-one"), signal), (error: any) => error.code === "unavailable");
    assert.equal(seen.length, count);
    mode = "abort";
    const controller = new AbortController();
    const operation = adapter.getPullRequest(key, snapshot("synthetic-one"), controller.signal);
    await requestStarted; controller.abort();
    await assert.rejects(operation, (error: any) => error.code === "cancelled");
  } finally { await runtime.dispose(); server.closeAllConnections(); server.close(); other.close(); }
});

test("Forgejo forwards rate limits and provider-reported retry deadlines", async () => {
  const Effect = await import("effect/Effect");
  const { createForgejoAdapter } = await import("../../src/drivers/forgejo.ts");
  const retryAt = Date.now() + 120_000;
  const failure = { reason: "rate-limited", retryAt };
  const fail = () => Effect.fail(failure);
  const fakeDriver = { pullRequests: { getChangeRequestSummary: fail, getChangeRequest: fail, getViewer: fail } };
  // Both runtime.build calls (the driver and ForgejoCli) get the fake driver; the adapter reads only its pullRequests.
  const runtime: ProviderRuntime = {
    build: async <A>() => fakeDriver as A,
    // The failing operations need none of the runtime's services.
    run: async <A, E>(effect: EffectType.Effect<A, E, unknown>) => Effect.runPromise(effect as EffectType.Effect<A, E>),
    dispose: async () => {},
  };
  const adapter = await createForgejoAdapter(runtime);
  const credential = { provider: "forgejo", origin: "https://forge.example.test", account: "alice", sourceFingerprint: "synthetic", value: "synthetic-token" };
  const key = { cwd: "/", host: "forge.example.test", repository: "acme/web", number: 7 };
  const signal = new AbortController().signal;
  for (const operation of [
    () => adapter.getPullRequest(key, credential, signal),
    () => adapter.getPullRequestDetail(key, credential, signal),
    () => adapter.status({ cwd: key.cwd, credential }, signal),
  ]) {
    await assert.rejects(operation(), (error: any) => {
      assert.equal(error.code, "rate_limited"); assert.equal(error.retryAt, retryAt);
      assert.equal(error.message, "Forge rate limit reached"); return true;
    });
  }
});

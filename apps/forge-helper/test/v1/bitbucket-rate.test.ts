import { test } from "node:test";
import assert from "node:assert/strict";
import { makeProviderRuntime } from "../../src/drivers/runtime.ts";
import { createBitbucketAdapter } from "../../src/drivers/bitbucket.ts";
import { createV1Driver, parseV1Settings } from "../../src/drivers/registry.ts";
import { settingsWith } from "../support/fakes.ts";

const snapshot = (account: string, fingerprint = account) => ({ provider: "bitbucket", origin: "https://bitbucket.org", account, sourceFingerprint: fingerprint, secretKind: "accessToken" as const, value: "synthetic-secret" });
const key = { cwd: "/", host: "bitbucket.org", repository: "acme/web", number: 7 };
const signal = new AbortController().signal;

test("Bitbucket exports and restores a credential-scoped 429 pause across helper generations", async () => {
  const retryAt = Math.floor((Date.now() + 180_000) / 1000) * 1000;
  const fetch = globalThis.fetch;
  let calls = 0;
  let limited = true;
  globalThis.fetch = (async (input) => {
    const url = new URL(input instanceof Request ? input.url : String(input));
    assert.equal(url.origin, "https://api.bitbucket.org"); calls++;
    if (limited) return new Response("synthetic-private", { status: 429, headers: { "retry-after": new Date(retryAt).toUTCString() } });
    if (url.pathname === "/2.0/user") return Response.json({ nickname: "viewer" });
    if (url.pathname.endsWith("/pullrequests/7")) return Response.json({ id: 7, title: "ok", description: "body", state: "OPEN", created_on: "2026-01-01T00:00:00Z", updated_on: "2026-01-01T00:00:00Z", source: { branch: { name: "feature" }, commit: { hash: "abcdef0" } }, destination: { branch: { name: "main" } }, links: { html: { href: "https://bitbucket.org/acme/web/pull-requests/7" } } });
    return Response.json({ values: [] });
  }) as typeof globalThis.fetch;
  const makeDriver = () => {
    const runtime = makeProviderRuntime({ get: () => settingsWith() });
    return createV1Driver(parseV1Settings(undefined), { runtime, factories: { bitbucket: createBitbucketAdapter } });
  };
  const first = makeDriver();
  let second: ReturnType<typeof makeDriver> | undefined;
  try {
    const alice = snapshot("alice");
    let refusal: any;
    try { await first.getPullRequest(key, signal, { credential: alice }); } catch (error) { refusal = error; }
    await assert.rejects(first.getProviderStatus!({ credential: alice }, signal), (error: any) => error.code === "rate_limited" && error.retryAt === retryAt);
    const pauses = await first.pauseUpdates!(alice, signal);
    assert.deepEqual(pauses, [{ mechanism: "rate-limit-backoff", until: retryAt }]);
    assert.ok(refusal && refusal.code === "rate_limited" && refusal.retryAt === retryAt && !refusal.message.includes("private"));
    await first.dispose();
    limited = false;
    second = makeDriver();
    await second.restorePauses!(alice, pauses, signal);
    const before = calls;
    await assert.rejects(second.getPullRequest(key, signal, { credential: alice }), (error: any) => error.code === "rate_limited" && error.retryAt === retryAt);
    assert.equal(calls, before);
    assert.equal((await second.getPullRequest(key, signal, { credential: snapshot("bob") })).title, "ok");
    assert.equal((await second.getPullRequest(key, signal, { credential: snapshot("alice", "rotated") })).title, "ok");
    assert.deepEqual(await second.pauseUpdates!(snapshot("bob"), signal), []);
    await assert.rejects(second.restorePauses!(alice, [{ mechanism: "primary-quota-reserve", until: retryAt }], signal), (error: any) => error.code === "bad_request");
    await second.restorePauses!(alice, [{ mechanism: "rate-limit-backoff", until: retryAt - 1000 }], signal);
    assert.deepEqual(await second.pauseUpdates!(alice, signal), pauses);
  } finally { await first.dispose(); if (second) await second.dispose(); globalThis.fetch = fetch; }
});

test("Bitbucket exports its fallback backoff when 429 has no Retry-After", async () => {
  const fetch = globalThis.fetch;
  let calls = 0;
  globalThis.fetch = (async (input) => {
    assert.equal(new URL(input instanceof Request ? input.url : String(input)).origin, "https://api.bitbucket.org");
    calls++; return new Response("synthetic-private", { status: 429 });
  }) as typeof globalThis.fetch;
  const runtime = makeProviderRuntime({ get: () => settingsWith() });
  const driver = createV1Driver(parseV1Settings(undefined), { runtime, factories: { bitbucket: createBitbucketAdapter } });
  const alice = snapshot("alice");
  try {
    const before = Date.now();
    await assert.rejects(driver.getPullRequest(key, signal, { credential: alice }), (error: any) => error.code === "rate_limited" && error.retryAt === undefined);
    const pauses = await driver.pauseUpdates!(alice, signal);
    assert.equal(pauses.length, 1);
    assert.equal(pauses[0]?.mechanism, "rate-limit-backoff");
    assert.ok(pauses[0]!.until >= before + 30_000);
    assert.ok(!JSON.stringify(pauses).includes("synthetic"));
    await assert.rejects(driver.getPullRequest(key, signal, { credential: alice }), (error: any) => error.code === "rate_limited" && error.retryAt === pauses[0]!.until);
    assert.equal(calls, 1);
  } finally { await driver.dispose(); globalThis.fetch = fetch; }
});

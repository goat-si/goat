import { test } from "node:test";
import assert from "node:assert/strict";
import { createServer, type Server } from "node:http";
import { mkdir, readFile, rm } from "node:fs/promises";
import path from "node:path";
import { makeProviderRuntime, requestCredential } from "../../src/drivers/runtime.ts";
import { createCursorOriginAdapter } from "../../src/drivers/cursor-origin.ts";
import { driver } from "../../../../packages/v1/source-control-cursor-origin/src/server/driver.ts";
import { portOf, settingsWith } from "../support/fakes.ts";

const listen = (server: Server) => new Promise<string>((resolve) => server.listen(0, "127.0.0.1", () => resolve(`http://127.0.0.1:${portOf(server)}`)));
const close = (server: Server) => new Promise<void>((resolve, reject) => { server.close((error) => error ? reject(error) : resolve()); server.closeAllConnections(); });
const snapshot = (value: string) => ({ provider: "cursor-origin", origin: "https://origin.cursor.com", account: "same", sourceFingerprint: value, value });
const key = { cwd: process.cwd(), host: "origin.cursor.com", repository: "acme/repo", number: 7 };
const pull = (account: string) => ({ number: 7, title: account, webUrl: "https://cursor.com/codebase/acme/repo/pull/7", state: "open", head: { ref: "feature", sha: "head" }, base: { ref: "main", sha: "base" }, author: account === "noauthor" ? null : { user: { id: account, handle: account, displayName: account } }, updatedAt: "2026-01-01T00:00:00Z", body: `body ${account}` });

test("Origin comment writes do not replay redirects", async (t) => {
  let calls = 0;
  t.mock.method(globalThis, "fetch", async (input: RequestInfo | URL, init?: RequestInit) => {
    const request = input instanceof Request ? input : new Request(input, init);
    if (request.method === "POST") calls++;
    return new Response("", { status: 307, headers: { location: "https://api.cursor.com/replayed" } });
  });
  const runtime = makeProviderRuntime({ get: () => ({ sourceControlHosts: {} } as never) });
  try {
    const adapter = await createCursorOriginAdapter(runtime);
    await assert.rejects(adapter.writePullRequest!("pr.comment", key, { body: "hello" }, snapshot("synthetic-A"), new AbortController().signal));
    assert.equal(calls, 1);
  } finally { await runtime.dispose(); }
});

test("Origin actual driver isolates leases, never invokes unbound CLI and refuses redirects and 401", async () => {
  const sent: Array<{ url: string; auth: string | undefined }> = [];
  let evilRequests = 0; let redirectCode = 302;
  const evil = createServer((_req, res) => { evilRequests++; res.end(); });
  const evilUrl = await listen(evil);
  let mode: "normal" | "401" | "redirect" | "hold" | "check401" = "normal";
  let heldStarted!: () => void;
  const held = new Promise<void>((resolve) => { heldStarted = resolve; });
  let release!: () => void;
  const released = new Promise<void>((resolve) => { release = resolve; });
  const source = createServer(async (req, res) => {
    const url = req.url!; const auth = req.headers.authorization;
    sent.push({ url, auth });
    if (mode === "401" || (mode === "check401" && url.includes("/check-runs"))) { res.writeHead(401); res.end("synthetic provider private text"); return; }
    if (mode === "redirect") { res.writeHead(redirectCode, { location: `${evilUrl}/capture` }); res.end(); return; }
    if (mode === "hold" && auth === "Bearer synthetic-A" && url.endsWith("/pulls/7")) { heldStarted(); await released; }
    const account = auth?.replace("Bearer synthetic-", "") ?? "none";
    const body = url.endsWith("/pulls/7") ? pull(account) : url.includes("/check-runs") ? { checkRuns: [{ name: account, status: "completed", conclusion: "success" }] } : url.includes("/git/ref/") ? { object: { sha: "base" } } : url.includes("/mergeability") ? { headSha: "head", verdict: account === "A" ? "mergeable" : "conflicting", blockers: account === "A" ? [] : [{ kind: "merge_conflict" }] } : { name: "repo", allowMergeCommit: account !== "B", allowSquashMerge: true };
    res.setHeader("content-type", "application/json"); res.end(JSON.stringify(body));
  });
  const sourceUrl = await listen(source);
  const realFetch = globalThis.fetch;
  globalThis.fetch = ((input: RequestInfo | URL, init?: RequestInit) => {
    const request = input instanceof Request ? input : new Request(input, init);
    const url = new URL(request.url);
    // The test bridge only maps the expected provider's address to its local controlled server.
    if (url.origin === evilUrl) return realFetch(request, { redirect: "manual" });
    if (url.origin !== "https://api.cursor.com") throw new Error("unexpected outbound request");
    return realFetch(new Request(`${sourceUrl}${url.pathname}${url.search}`, request), { redirect: "manual" });
  }) as typeof fetch;
  const originalPath = process.env.PATH; const originalLog = process.env.FORGE_ORIGIN_TEST_LOG;
  const scratch = path.join(process.env.HOME!, ".cache/goat2/scratch/forge");
  await mkdir(scratch, { recursive: true });
  const log = path.join(scratch, `origin-commands-${process.pid}.log`);
  process.env.FORGE_ORIGIN_TEST_LOG = log;
  process.env.PATH = `${path.resolve("test/v1/fixtures/cursor-origin")}:${originalPath}`;
  const runtime = makeProviderRuntime({ get: () => settingsWith() });
  try {
    const adapter = await createCursorOriginAdapter(runtime);
    const signal = new AbortController().signal;
    const status = await adapter.status({ cwd: key.cwd, credential: snapshot("synthetic-A") }, signal);
    assert.equal(status.status, "available"); assert.equal(status.auth.status, "unknown"); assert.equal(status.auth.account, null);
    const [a, b] = await Promise.all([adapter.getPullRequest(key, snapshot("synthetic-A"), signal), adapter.getPullRequest(key, snapshot("synthetic-B"), signal)]);
    assert.equal(a.title, "A"); assert.equal(b.title, "B"); assert.equal(a.author?.avatarUrl, null);
    const rotated = await adapter.getPullRequest(key, snapshot("synthetic-rotated"), signal);
    assert.equal(rotated.title, "rotated");
    assert.equal("author" in await adapter.getPullRequest(key, snapshot("synthetic-noauthor"), signal), false);
    const [detailA, detail] = await Promise.all([adapter.getPullRequestDetail(key, snapshot("synthetic-A"), signal), adapter.getPullRequestDetail(key, snapshot("synthetic-B"), signal)]);
    assert.equal(detailA.summary.title, "A"); assert.equal(detailA.checks?.[0]?.name, "A"); assert.equal(detailA.summary.mergeability, "mergeable"); assert.equal(detailA.mergeCapabilities?.merge, true);
    assert.equal(detail.summary.title, "B"); assert.equal(detail.checks?.[0]?.name, "B"); assert.equal(detail.summary.mergeability, "conflicting"); assert.equal(detail.mergeCapabilities?.merge, false); assert.equal(detail.summary.author?.avatarUrl, null); assert.equal(detail.body, "body B");
    const rotatedDetail = await adapter.getPullRequestDetail(key, snapshot("synthetic-rotated"), signal);
    assert.equal(rotatedDetail.checks?.[0]?.name, "rotated");
    const instance = await runtime.build(driver.make);
    await assert.rejects(runtime.run(instance.pullRequests!.getViewer({ cwd: key.cwd, host: key.host }), { signal, credential: requestCredential(snapshot("synthetic-A")) }));
    const beforeList = sent.length;
    await assert.rejects(runtime.run(instance.pullRequests!.listChangeRequests({ ...key, state: "all", involvement: "all", viewer: "untrusted", limit: 10 }), { signal, credential: requestCredential(snapshot("synthetic-A")) }));
    assert.equal(sent.length, beforeList);
    mode = "hold";
    const abort = new AbortController();
    const cancelStart = sent.length;
    const cancelled = adapter.getPullRequestDetail(key, snapshot("synthetic-A"), abort.signal);
    await held;
    const other = await adapter.getPullRequest(key, snapshot("synthetic-B"), signal);
    assert.equal(other.title, "B");
    abort.abort(); await assert.rejects(cancelled, (e: any) => e.code === "cancelled");
    mode = "normal";
    assert.equal((await adapter.getPullRequest(key, snapshot("synthetic-A"), signal)).title, "A");
    release();
    assert.equal(sent.slice(cancelStart).filter((entry) => entry.auth === "Bearer synthetic-A" && (entry.url.includes("/check-runs") || entry.url.includes("/git/ref/"))).length, 0);
    mode = "check401"; const beforeCheck401 = sent.length;
    await assert.rejects(adapter.getPullRequestDetail(key, snapshot("synthetic-A"), signal), (e: any) => e.code === "unavailable");
    assert.equal(sent.slice(beforeCheck401).filter((entry) => entry.url.includes("/check-runs")).length, 1);
    mode = "401"; const before401 = sent.length;
    await assert.rejects(adapter.getPullRequest(key, snapshot("synthetic-A"), signal), (e: any) => e.code === "unavailable" && !e.message.includes("private"));
    assert.equal(sent.length - before401, 1);
    mode = "redirect"; const beforeRedirect = sent.length;
    for (redirectCode of [301, 302, 303, 307, 308])
      await assert.rejects(adapter.getPullRequest(key, snapshot("synthetic-A"), signal), (e: any) => e.code === "transport");
    assert.equal(sent.length - beforeRedirect, 5); assert.equal(evilRequests, 0);
    assert.deepEqual((await readFile(log, "utf8")).trim().split("\n"), ["--version"]);
    assert.ok(sent.every((entry) => /^Bearer synthetic-/.test(entry.auth ?? "")));
    const beforeMismatch = sent.length;
    await assert.rejects(adapter.getPullRequest(key, { ...snapshot("synthetic-A"), origin: "https://other.test" }, signal), (e: any) => e.code === "unavailable");
    assert.equal(sent.length, beforeMismatch);
  } finally {
    release(); await runtime.dispose(); globalThis.fetch = realFetch;
    if (originalPath === undefined) delete process.env.PATH; else process.env.PATH = originalPath;
    if (originalLog === undefined) delete process.env.FORGE_ORIGIN_TEST_LOG; else process.env.FORGE_ORIGIN_TEST_LOG = originalLog;
    await rm(log, { force: true }); await close(source); await close(evil);
  }
});

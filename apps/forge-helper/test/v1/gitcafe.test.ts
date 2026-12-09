import { test } from "node:test";
import assert from "node:assert/strict";
import { createServer, type Server } from "node:http";
import { makeProviderRuntime } from "../../src/drivers/runtime.ts";
import { createGitCafeAdapter } from "../../src/drivers/gitcafe.ts";
import { portOf, settingsWith } from "../support/fakes.ts";

const listen = (server: Server) => new Promise<string>((resolve) => server.listen(0, "127.0.0.1", () => resolve(`http://127.0.0.1:${portOf(server)}`)));
const close = (server: Server) => new Promise<void>((resolve, reject) => { server.close((error) => error ? reject(error) : resolve()); server.closeAllConnections(); });
const snapshot = (value: string) => ({ provider: "gitcafe", origin: "https://git.cafe", account: "same", sourceFingerprint: value, value });
const key = { cwd: process.cwd(), host: "git.cafe", repository: "acme/repo", number: 7 };
const pull = (account: string) => ({ id: "pr_one", number: 7, title: account, state: "open", draft: false, sourceBranch: "feature", targetBranch: "main", headOid: null, author: { kind: "local", actorId: "act_one", handle: account, displayName: null, avatarUrl: null }, createdAt: "2026-01-01T00:00:00Z", updatedAt: "2026-01-01T00:00:00Z", version: 1, description: `body ${account}`, closedAt: null, mergedAt: null, sourceRepo: null, capabilities: { comment: true, review: true, merge: true, edit: true, moderate: true } });

test("GitCafe comment writes never replay a redirected request", async (t) => {
  let writes = 0;
  t.mock.method(globalThis, "fetch", async (input: RequestInfo | URL, init?: RequestInit) => {
    const request = input instanceof Request ? input : new Request(input, init);
    if (request.method === "POST") writes++;
    return new Response("", { status: 307, headers: { location: "https://git.cafe/api/replayed" } });
  });
  const runtime = makeProviderRuntime({ get: () => ({ sourceControlHosts: {} }) as never });
  try {
    const adapter = await createGitCafeAdapter(runtime);
    await assert.rejects(adapter.writePullRequest!("pr.comment", key, { body: "hello" }, snapshot("synthetic-A"), new AbortController().signal));
    assert.equal(writes, 1);
  } finally { await runtime.dispose(); }
});

test("GitCafe actual driver uses only the admitted snapshot for status, summary and detail", async () => {
  const sent: Array<{ url: string; auth: string | undefined }> = [];
  let evilRequests = 0; let redirectCode = 302;
  const evil = createServer((_req, res) => { evilRequests++; res.end(); }); const evilUrl = await listen(evil);
  let mode: "normal" | "401" | "redirect" | "stats" | "stats401" = "normal";
  const source = createServer((req, res) => {
    const url = req.url!; const auth = req.headers.authorization; sent.push({ url, auth });
    if (mode === "401") { res.writeHead(401); res.end("private provider text"); return; }
    if (mode === "stats401" && url.includes("/changes?")) { res.writeHead(401); res.end("private provider text"); return; }
    if (mode === "redirect") { res.writeHead(redirectCode, { location: `${evilUrl}/capture` }); res.end(); return; }
    const account = auth?.replace("Bearer synthetic-", "") ?? "none";
    const body = url.startsWith("/api/auth/principal") ? { actorId: "actor", handle: account } : url.endsWith("/pulls/7") ? { ...pull(account), ...((mode === "stats" || mode === "stats401") ? { headOid: "same-head", observedBaseOid: "same-base" } : {}) } : url.includes("/changes?") ? { version: 1, headOid: "same-head", comparisonBaseOid: "same-base", items: [{ path: "file", additions: account === "A" ? 1 : 2, deletions: 0 }], next: null } : url.endsWith("/status") ? { merge: { conflicts: "none", fastForward: null, strategies: ["merge"] }, checks: { pending: 0, failing: 0, total: 0 } } : { items: [], next: null };
    res.setHeader("content-type", "application/json"); res.end(JSON.stringify(body));
  }); const sourceUrl = await listen(source);
  const realFetch = globalThis.fetch;
  globalThis.fetch = ((input: RequestInfo | URL, init?: RequestInit) => {
    const request = input instanceof Request ? input : new Request(input, init); const url = new URL(request.url);
    if (url.origin === evilUrl) return realFetch(request, { redirect: "manual" });
    if (url.origin !== "https://git.cafe") throw new Error("unexpected outbound request");
    return realFetch(new Request(`${sourceUrl}${url.pathname}${url.search}`, request), { redirect: "manual" });
  }) as typeof fetch;
  const previous = process.env.CAFE_TOKEN; process.env.CAFE_TOKEN = "synthetic-ambient";
  const runtime = makeProviderRuntime({ get: () => settingsWith({ gitcafe: { token: "synthetic-saved-ambient" } }) });
  try {
    const adapter = await createGitCafeAdapter(runtime); const signal = new AbortController().signal;
    const [statusA, statusB] = await Promise.all([adapter.status({ credential: snapshot("synthetic-A") }, signal), adapter.status({ credential: snapshot("synthetic-B") }, signal)]);
    assert.equal(statusA.auth.account, "A"); assert.equal(statusB.auth.account, "B");
    const [a, b] = await Promise.all([adapter.getPullRequest(key, snapshot("synthetic-A"), signal), adapter.getPullRequest(key, snapshot("synthetic-B"), signal)]);
    assert.equal(a.title, "A"); assert.equal(b.title, "B");
    const detail = await adapter.getPullRequestDetail(key, snapshot("synthetic-rotated"), signal);
    assert.equal(detail.summary.title, "rotated"); assert.equal(detail.body, "body rotated");
    mode = "stats";
    const statsA = await adapter.getPullRequest(key, snapshot("synthetic-A"), signal);
    const statsB = await adapter.getPullRequest(key, snapshot("synthetic-B"), signal);
    assert.equal(statsA.additions, 1); assert.equal(statsB.additions, 2);
    mode = "stats401"; const beforeStats401 = sent.length;
    await assert.rejects(adapter.getPullRequest(key, snapshot("synthetic-A"), signal), (e: any) => e.code === "unavailable");
    assert.equal(sent.slice(beforeStats401).filter((entry) => entry.url.includes("/changes?")).length, 1);
    mode = "401"; const before401 = sent.length;
    await assert.rejects(adapter.getPullRequest(key, snapshot("synthetic-A"), signal), (e: any) => e.code === "unavailable" && !e.message.includes("private"));
    assert.equal(sent.length - before401, 1);
    mode = "redirect"; const beforeRedirect = sent.length;
    for (redirectCode of [301, 302, 303, 307, 308])
      await assert.rejects(adapter.getPullRequest(key, snapshot("synthetic-A"), signal), (e: any) => e.code === "transport");
    assert.equal(sent.length - beforeRedirect, 5); assert.equal(evilRequests, 0);
    assert.ok(sent.every((entry) => entry.auth !== "Bearer synthetic-ambient" && entry.auth !== "Bearer synthetic-saved-ambient"));
    const beforeMismatch = sent.length;
    await assert.rejects(adapter.getPullRequest(key, { ...snapshot("synthetic-A"), origin: "https://other.test" }, signal), (e: any) => e.code === "unavailable");
    assert.equal(sent.length, beforeMismatch);
  } finally {
    await runtime.dispose(); globalThis.fetch = realFetch;
    if (previous === undefined) delete process.env.CAFE_TOKEN; else process.env.CAFE_TOKEN = previous;
    await close(source); await close(evil);
  }
});

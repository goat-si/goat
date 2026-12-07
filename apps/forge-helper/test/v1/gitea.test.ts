import { test } from "node:test";
import assert from "node:assert/strict";
import { createServer, type IncomingMessage, type ServerResponse } from "node:http";
import { once } from "node:events";
import { makeProviderRuntime } from "../../src/drivers/runtime.ts";
import { headQueryBranch } from "../../src/drivers/gitea-branch.ts";
import { ForgeError } from "../../src/protocol.ts";

// A fake Gitea/Forgejo server on loopback; nothing here reaches a real forge.
function pull(number: number, branch: string, options: { head?: string | null; state?: string; updated?: string; host: string }) {
  const headRepo = options.head === undefined ? "acme/web" : options.head;
  return {
    number, title: `PR ${number}`, body: null, html_url: `http://${options.host}/acme/web/pulls/${number}`,
    user: { login: "author" }, state: options.state ?? "open", merged: false,
    head: { ref: branch, label: branch, sha: "a".repeat(40), repo: headRepo === null ? null : { full_name: headRepo } },
    base: { ref: "main", label: "main", sha: "b".repeat(40), repo: { full_name: "acme/web" } },
    created_at: "2026-12-01T00:00:00Z", updated_at: options.updated ?? `2026-12-0${(number % 9) + 1}T00:00:00Z`,
    closed_at: null, merged_at: null, labels: [],
  };
}

async function fixture(handler: (url: URL, req: IncomingMessage, res: ServerResponse, host: string) => void) {
  const seen: Array<{ path: string; auth: string | undefined }> = [];
  let host = "";
  const server = createServer((req, res) => {
    const url = new URL(req.url ?? "/", `http://${host}`);
    seen.push({ path: url.pathname + url.search, auth: req.headers.authorization });
    res.setHeader("content-type", "application/json");
    handler(url, req, res, host);
  });
  server.listen(0, "127.0.0.1"); await once(server, "listening");
  const address = server.address(); assert.ok(address && typeof address !== "string");
  host = `127.0.0.1:${address.port}`;
  const origin = `http://${host}`;
  const runtime = makeProviderRuntime({ get: () => ({ sourceControlHosts: {} }) as never });
  const { createForgejoAdapter } = await import("../../src/drivers/forgejo.ts");
  const adapter = await createForgejoAdapter(runtime);
  const credential = { provider: "forgejo", origin, account: "me", sourceFingerprint: "fixture", value: "synthetic-gitea-token" };
  const list = (overrides: Record<string, unknown> = {}) => adapter.listPullRequests!({
    cwd: "/", host, repository: "acme/web", scopeId: "scope", state: "open", involvement: "all", limit: 50,
    query: "head:feature/login", ...overrides,
  } as never, credential, new AbortController().signal);
  const close = async () => { await runtime.dispose(); server.closeAllConnections(); server.close(); };
  return { seen, list, close, host: () => host };
}

test("head query parsing refuses option-like and malformed branches", () => {
  assert.equal(headQueryBranch(undefined), undefined);
  assert.equal(headQueryBranch("is:open"), undefined);
  assert.equal(headQueryBranch("head:feature/login"), "feature/login");
  for (const bad of ["head:-x", "head:a..b", "head:a:b", "head:a~1"]) {
    assert.throws(() => headQueryBranch(bad), (error) => error instanceof ForgeError && error.code === "bad_request");
  }
});

test("branch lookup uses the head filter and drops a stranger's fork with the same branch name", async () => {
  const f = await fixture((url, _req, res, host) => {
    if (url.pathname === "/api/v1/repos/acme/web/pulls" && url.searchParams.get("head") === "feature/login") {
      res.end(JSON.stringify([pull(7, "feature/login", { host }), pull(8, "feature/login", { host, head: "stranger/web" }), pull(9, "feature/login", { host, head: null })]));
    } else { res.writeHead(500); res.end("{}"); }
  });
  try {
    const page = await f.list();
    assert.deepEqual(page.items.map((item) => item.number), [7]);
    assert.equal(page.items[0]!.headBranch, "feature/login");
    assert.equal(page.truncated, false);
    assert.equal(page.continues, false);
    assert.equal(f.seen.length, 1);
    assert.match(f.seen[0]!.path, /state=open/);
    assert.ok(f.seen.every((call) => call.auth === "token synthetic-gitea-token"));
  } finally { await f.close(); }
});

test("a server that ignores head is scanned page by page, following its link header", async () => {
  const f = await fixture((url, _req, res, host) => {
    const page = Number(url.searchParams.get("page"));
    if (url.searchParams.has("head")) { res.end(JSON.stringify([pull(1, "other", { host })])); return; }
    if (page === 1) {
      res.setHeader("link", `<http://${host}/api/v1/repos/acme/web/pulls?page=2>; rel="next"`);
      res.end(JSON.stringify([pull(2, "other", { host }), pull(3, "unrelated", { host })]));
    } else if (page === 2) {
      res.end(JSON.stringify([pull(4, "feature/login", { host })]));
    } else { res.writeHead(500); res.end("{}"); }
  });
  try {
    const page = await f.list();
    assert.deepEqual(page.items.map((item) => item.number), [4]);
    assert.equal(page.truncated, false);
    assert.equal(f.seen.filter((call) => !call.path.includes("head=")).length, 2);
  } finally { await f.close(); }
});

test("a capped scan without a match reports truncated, never a complete miss", async () => {
  const f = await fixture((url, _req, res, host) => {
    const page = Number(url.searchParams.get("page"));
    res.setHeader("link", `<http://${host}/api/v1/repos/acme/web/pulls?page=${page + 1}>; rel="next"`);
    res.end(JSON.stringify([pull(100 + page, "other", { host })]));
  });
  try {
    const page = await f.list();
    assert.deepEqual(page.items, []);
    assert.equal(page.truncated, true);
    assert.equal(f.seen.length, 1 + 5);
  } finally { await f.close(); }
});

test("filters the Forgejo list cannot honour are refused, and authored lists by the viewer", async () => {
  const f = await fixture((url, _req, res, host) => {
    if (url.pathname === "/api/v1/user") { res.end(JSON.stringify({ login: "me" })); return; }
    if (url.pathname === "/api/v1/repos/acme/web/pulls") { res.end(JSON.stringify(url.searchParams.get("poster") === "me" ? [pull(5, "mine", { host })] : [])); return; }
    res.writeHead(500); res.end("{}");
  });
  try {
    const refused = (error: unknown) => error instanceof ForgeError && error.code === "bad_request";
    await assert.rejects(f.list({ state: "closed" }), refused);
    await assert.rejects(f.list({ involvement: "authored" }), refused);
    await assert.rejects(f.list({ query: "fix login" }), refused);
    await assert.rejects(f.list({ query: undefined, involvement: "reviewing" }), refused);
    assert.equal(f.seen.length, 0);
    const page = await f.list({ query: undefined, involvement: "authored" });
    assert.deepEqual(page.items.map((item) => item.number), [5]);
    assert.ok(f.seen.some((call) => call.path.includes("poster=me")));
  } finally { await f.close(); }
});

test("a rejected token is unauthenticated and a cross-origin redirect is not followed", async () => {
  let foreign = 0;
  const other = createServer((_req, res) => { foreign++; res.end("[]"); });
  other.listen(0, "127.0.0.1"); await once(other, "listening");
  const otherAddress = other.address(); assert.ok(otherAddress && typeof otherAddress !== "string");
  let mode = "401";
  const f = await fixture((_url, _req, res) => {
    if (mode === "401") { res.writeHead(401); res.end(JSON.stringify({ message: "synthetic-error-body" })); return; }
    res.writeHead(302, { location: `http://127.0.0.1:${otherAddress.port}/api/v1/repos/acme/web/pulls` }); res.end();
  });
  try {
    await assert.rejects(f.list(), (error) => error instanceof ForgeError && error.code === "unauthenticated" && !error.message.includes("synthetic"));
    mode = "redirect";
    await assert.rejects(f.list(), (error) => error instanceof ForgeError);
    assert.equal(foreign, 0);
  } finally { await f.close(); other.close(); }
});

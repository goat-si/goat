// Record independent helper processes against a scripted, loopback-only upstream.
import { createServer } from "node:http";
import { spawn } from "node:child_process";
import { once } from "node:events";
import { createInterface } from "node:readline";
import { writeFile } from "node:fs/promises";
import path from "node:path";

const root = path.resolve(import.meta.dirname, "../../../../../..");
const fixtures = path.resolve(import.meta.dirname, "..");
const token = "replay-wire-token-CANARY";
const { extraScenarios, zipStored, zipDeflated } = await import("./scenarios.ts");
const scenarios = [
  { provider: "azure-devops", name: "pr-diff-one-file", method: "pr.diff", status: 200, success: true, azureDiff: true },
  { provider: "bitbucket", name: "pr-diff-one-file", method: "pr.diff", status: 200, success: true, diff: true },
  ...["azure-devops", "bitbucket"].map(provider => ({ provider, name: "pr-timeline-empty", method: "pr.timeline", status: 200, success: true })),
  { provider: "azure-devops", name: "pr-list-empty", method: "pr.list", status: 200, success: true, list: true },
  ...["azure-devops", "bitbucket"].map(provider => ({ provider, name: "pr-update-success", method: "pr.update", status: 200, body: "{}", write: true, input: { title: "Updated title" } })),
  ...[
    ["pr.update_comment", { commentId: "3", kind: "issue-comment", body: "Updated comment" }],
    ["pr.reply_thread", { threadId: "3", body: "A reply" }],
    ["pr.set_thread_resolution", { threadId: "3", resolved: true }],
    ["pr.set_thread_resolution", { threadId: "3", resolved: false }],
    ["pr.run_action", { action: "close" }],
    ["pr.submit_review", { verdict: "approve", body: "", comments: [] }],
  ].map(([method, input], index) => ({ provider: "bitbucket", name: `write-${index + 1}-${method.replace(".", "-")}`, method, input, status: 200, body: "{}", write: true })),
  ...["azure-devops", "bitbucket"].map(provider => ({ provider, name: "pr-comment-success", method: "pr.comment", status: 200, body: "{}", write: true })),
  { provider: "azure-devops", name: "pr-get-api-version-negotiation", status: 200, success: true, negotiate: true },
  { provider: "azure-devops", name: "pr-get-sign-in-html", status: 200, body: "<html>Sign in</html>", html: true },
  ...["azure-devops", "bitbucket"].map(provider => ({ provider, name: "pr-get-wrong-number", status: 200, success: true, wrong: true })),
  { provider: "bitbucket", name: "pr-get-success-api-token", method: "pr.get", status: 200, success: true, apiToken: true },
  ...["azure-devops", "bitbucket"].flatMap(provider => ["pr.get", "pr.detail"].map(method => ({ provider, name: `${method.replace(".", "-")}-success`, method, status: 200, success: true }))),
  ...[401, 403, 404, 429].flatMap(status => ["azure-devops", "bitbucket"].map(provider => ({ provider, name: `pr-get-http-${status}`, status }))),
  ...["azure-devops", "bitbucket"].map(provider => ({ provider, name: "pr-get-malformed-json", status: 200, body: "{broken" })),
  ...["azure-devops", "bitbucket"].map(provider => ({ provider, name: "pr-get-redirect", status: 302, location: "http://127.0.0.1:1/redirected" })),
  ...extraScenarios,
];

const selected = scenarios.filter(item => process.argv.length <= 2 || process.argv.slice(2).includes(item.name));
if (!selected.length) throw new Error("no matching recorder scenarios");
for (const scenario of selected) {
  const exchanges = [];
  let origin = "";
  const server = createServer(async (req, res) => {
    const chunks = [];
    for await (const chunk of req) chunks.push(chunk);
    const expectedAuth = scenario.provider === "azure-devops"
      ? `Basic ${Buffer.from(`:${token}`).toString("base64")}`
      : scenario.apiToken ? `Basic ${Buffer.from(`person@example.test:${token}`).toString("base64")}` : `Bearer ${token}`;
    if (req.headers.authorization !== expectedAuth) throw new Error("unexpected upstream authorization");
    const headers = {};
    for (const name of ["authorization", "accept", "content-type"]) {
      const value = req.headers[name];
      // Basic encodes the entire credential and cannot use replay's textual placeholder.
      if (typeof value === "string" && !value.startsWith("Basic ")) headers[name] = value;
    }
    const request = { method: req.method, path: req.url, headers };
    const body = Buffer.concat(chunks).toString("utf8");
    // A JSON body is compared as JSON: providers serialize keys in their own order.
    let parsed: unknown;
    try { parsed = headers["content-type"]?.split(";")[0]?.trim() === "application/json" && body ? JSON.parse(body) : undefined; } catch { parsed = undefined; }
    if (parsed === undefined) request.body = body; else request.json = parsed;
    let responseBody = scenario.body ?? "";
    let routed: { status: number; body: string; type: string; headers?: Array<[string, string]> } | undefined;
    if (scenario.routes) {
      const line = `${req.method} ${req.url}`;
      const used = scenario.used ??= new Map();
      // A route answers once per listed occurrence; the last occurrence answers again.
      const index = scenario.routes.findIndex((route, at) => new RegExp(route[0]).test(line) && (used.get(at) ?? 0) < (route[4]?.times ?? Infinity));
      if (index === -1) throw new Error(`${scenario.name}: no route for ${line}`);
      used.set(index, (used.get(index) ?? 0) + 1);
      const [, status, bodyValue, type, options] = scenario.routes[index];
      const text = typeof bodyValue === "string" ? bodyValue : bodyValue instanceof Uint8Array ? null : JSON.stringify(bodyValue);
      routed = { status, body: text === null ? Buffer.from(bodyValue).toString("latin1") : text.replaceAll("@ORIGIN@", origin), type: type ?? "application/json", headers: options?.headers };
    }
    if (scenario.success) {
      const url = req.url ?? "";
      const bitbucket = scenario.provider === "bitbucket";
      const pullRequest = bitbucket ? {
        id: 7, title: "Change 7", description: "Body", state: "OPEN", created_on: "2026-01-01T00:00:00Z", updated_on: "2026-01-01T00:00:00Z",
        source: { branch: { name: "feature" }, commit: { hash: "abcdef0" } }, destination: { branch: { name: "main" } },
        links: { html: { href: `${origin}/acme/web/pull-requests/7` } },
      } : {
        pullRequestId: 7, title: "Change 7", description: "Body", status: "active", isDraft: false, mergeStatus: "succeeded",
        createdBy: { displayName: "Bob", uniqueName: "bob@example.test" }, reviewers: [], sourceRefName: "refs/heads/feature",
        targetRefName: "refs/heads/main", creationDate: "2026-01-01T00:00:00Z", lastMergeSourceCommit: { commitId: "a".repeat(40) },
        url: `${origin}/coll/proj/_apis/git/repositories/repo/pullRequests/7`,
        repository: { id: "r-id", name: "repo", project: { id: "99999999-8888-4777-8666-555555555555", name: "proj" } },
        _links: { web: { href: `${origin}/coll/proj/_git/repo/pullrequest/7` } },
      };
      if (scenario.wrong) {
        if (bitbucket) pullRequest.id = 8;
        else pullRequest.pullRequestId = 8;
      }
      responseBody = scenario.azureDiff && /\/iterations(?:\?|$)/.test(url)
        ? JSON.stringify({ value: [{ id: 1, sourceRefCommit: { commitId: "a".repeat(40) }, commonRefCommit: { commitId: "b".repeat(40) } }] })
        : scenario.azureDiff && /\/changes(?:\?|$)/.test(url)
        ? JSON.stringify({ changeEntries: [{ changeType: "edit", item: { path: "/a.txt", objectId: "c".repeat(40), originalObjectId: "d".repeat(40), gitObjectType: "blob" } }] })
        : scenario.azureDiff && /\/items\?/.test(url)
        ? JSON.stringify({ content: url.includes("a".repeat(40)) ? "new\n" : "old\n", contentMetadata: { isBinary: false } })
        : scenario.diff && /\/diff(?:\?|$)/.test(url)
        ? "diff --git a/a.txt b/a.txt\nindex 1111111..2222222 100644\n--- a/a.txt\n+++ b/a.txt\n@@ -1 +1 @@\n-old\n+new\n"
        : JSON.stringify(/pullrequests\/7(?:\?|$)/i.test(url) ? pullRequest : bitbucket ? { values: [] } : { value: [] });
    }
    const negotiate = scenario.negotiate && exchanges.length === 0;
    const response = routed ? { status: routed.status, headers: [["content-type", routed.type], ...(routed.headers ?? [])], body: routed.body } : { status: negotiate ? 400 : scenario.azureDiff && (req.url ?? "").includes("/blobs") ? 404 : scenario.status,
      headers: [["content-type", scenario.html ? "text/html" : "application/json"]],
      body: negotiate ? JSON.stringify({ typeKey: "VssVersionOutOfRangeException" }) : responseBody };
    if (!routed && scenario.location) response.headers.push(["location", scenario.location]);
    if (!routed && scenario.status === 429) response.headers.push(["retry-after", "30"]);
    exchanges.push({ request, response });
    res.writeHead(response.status, Object.fromEntries(response.headers));
    if (routed && response.headers[0][1] === "application/zip") {
      const bytes = Buffer.from(response.body, "latin1");
      exchanges[exchanges.length - 1].response = { status: response.status, headers: response.headers, bodyBase64: bytes.toString("base64") };
      res.end(bytes);
    } else res.end(response.body);
  });
  server.listen(0, "127.0.0.1");
  await once(server, "listening");
  const address = server.address();
  if (!address || typeof address === "string") throw new Error("loopback listener unavailable");
  origin = `http://127.0.0.1:${address.port}`;
  const host = new URL(origin).host;
  const bitbucket = scenario.provider === "bitbucket";
  const child = spawn(process.execPath, ["--import", path.join(root, "apps/forge-helper/test/support/v1Hooks.ts"), "--import", path.join(import.meta.dirname, "workspace-hooks.ts"), path.join(root, "apps/forge-helper/src/main.ts")], {
    cwd: root, env: { PATH: "/nonexistent", ...(bitbucket ? { GOAT_BITBUCKET_API_BASE_URL: `${origin}/2.0` } : {}) }, stdio: ["pipe", "pipe", "pipe"],
  });
  const exited = once(child, "exit");
  const lines = createInterface({ input: child.stdout })[Symbol.asyncIterator]();
  let stderr = "";
  child.stderr.on("data", chunk => { stderr += chunk; });
  async function call(id, method, params) {
    child.stdin.write(`${JSON.stringify({ id, method, params })}\n`);
    const line = await lines.next();
    if (line.done) throw new Error(`helper exited before ${method}: ${stderr}`);
    const reply = JSON.parse(line.value);
    if (reply.id !== id) throw new Error(`unexpected helper reply id: ${reply.id}`);
    return reply;
  }
  try {
    const settings = bitbucket ? { trustedHosts: { bitbucket: [host] } } : {};
    const initialized = await call(1, "initialize", { protocol: 1, driver: "v1", settings });
    if (!initialized.result) throw new Error(`initialize failed: ${JSON.stringify(initialized)}`);
    const credential = { provider: scenario.provider, origin, account: "person@example.test", sourceFingerprint: "fixture", value: token, ...(bitbucket ? { secretKind: scenario.apiToken ? "apiToken" : "accessToken" } : {}) };
    const params = scenario.providers ? { cwd: "/", credential } : { cwd: "/", host, repository: bitbucket ? "acme/web" : "coll/proj/_git/repo", ...(scenario.list ? { scopeId: "scope", state: "open", involvement: "all", limit: 10, ...(scenario.listParams ?? {}) } : { number: 7 }),
      credential, ...(scenario.write ? (scenario.input ?? { body: "Hello from fixture" }) : {}), ...(scenario.extra ?? {}) };
    const method = scenario.method ?? "pr.get";
    const reply = await call(2, method, params);
    if (!exchanges.length && !scenario.noRequest) throw new Error(`${scenario.name}: helper made no upstream request`);
    if (exchanges.length && scenario.noRequest) throw new Error(`${scenario.name}: helper made an upstream request`);
    if (scenario.expect && (reply.error?.code ?? "result") !== scenario.expect) throw new Error(`${scenario.name}: expected ${scenario.expect}, got ${JSON.stringify(reply.error ?? reply.result).slice(0, 300)}`);
    if (scenario.wrong && !reply.error) throw new Error(`${scenario.name}: helper accepted the wrong number`);
    const rpc = { method, params };
    if ((scenario.success || scenario.write) && !scenario.wrong && !scenario.expect && reply.error) throw new Error(`${scenario.name}: helper failed: ${reply.error.code}`);
    if (reply.error) rpc.error = ["bad_request", "result_unknown"].includes(reply.error.code) ? "transport" : reply.error.code;
    else if (Object.hasOwn(reply, "result")) rpc.result = reply.result;
    else throw new Error("helper returned neither result nor error");
    const fixture = { name: `${scenario.provider} ${scenario.name}`, provider: scenario.provider, rpc, exchanges };
    const replace = value => {
      if (typeof value === "string") return value.replaceAll(origin, "{{origin}}").replaceAll(host, "{{host}}").replaceAll(token, "{{token}}");
      if (Array.isArray(value)) return value.map(replace);
      if (value && typeof value === "object") return Object.fromEntries(Object.entries(value).map(([k, v]) => [k, k === "syncedAt" ? "{{syncedAt}}" : replace(v)]));
      return value;
    };
    await writeFile(path.join(fixtures, scenario.provider, `${scenario.name}.json`), `${JSON.stringify(replace(fixture), null, 2)}\n`);
    const shutdown = await call(3, "shutdown", {});
    if (!shutdown.result) throw new Error("helper shutdown failed");
    console.log(`${scenario.provider}/${scenario.name}: ${rpc.error ?? "success"}, ${exchanges.length} exchanges`);
  } finally {
    child.stdin.end();
    child.kill();
    await exited;
    server.closeAllConnections();
    await new Promise(resolve => server.close(resolve));
  }
}

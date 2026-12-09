import assert from "node:assert/strict";
import { execFileSync } from "node:child_process";
import { copyFile, mkdir, mkdtemp, readFile, rm, writeFile, chmod } from "node:fs/promises";
import { homedir } from "node:os";
import { join } from "node:path";
import { test } from "node:test";
import { makeProviderRuntime } from "../../src/drivers/runtime.ts";
import { makeGitLabAdapter, readGitLabCliCredential } from "../../src/drivers/gitlab.ts";
import { probeGitLabRedirects, resolveGitLabBinary } from "../../src/drivers/gitlabRedirectProbe.ts";
import { ForgeError, type CredentialSnapshot } from "../../src/protocol.ts";

const root = join(homedir(), ".cache", "goat2", "scratch", "forge");
const fixture = new URL("./fixtures/gitlab/fake-glab.mjs", import.meta.url);
const signal = () => new AbortController().signal;
async function setup(t: { after: (fn: () => Promise<void>) => void }) {
  await mkdir(root, { recursive: true });
  const dir = await mkdtemp(join(root, "gitlab-test-"));
  t.after(async () => { await rm(dir, { recursive: true, force: true }); });
  const bin = join(dir, "fake-glab.mjs"), repo = join(dir, "repo");
  await copyFile(fixture, bin); await chmod(bin, 0o755); await mkdir(repo);
  execFileSync("git", ["init", "--quiet", repo]);
  execFileSync("git", ["-C", repo, "remote", "add", "origin", "https://git.example.test:8443/team/repo.git"]);
  const configure = async (values: Record<string, unknown>) => writeFile(join(dir, "config.json"), JSON.stringify(values));
  await configure({ mode: "pass", cliToken: "synthetic-cli" });
  const calls = async () => {
    try { return (await readFile(join(dir, "calls.jsonl"), "utf8")).trim().split("\n").filter(Boolean).map((x) => JSON.parse(x)); }
    catch { return []; }
  };
  return { dir, bin, repo, configure, calls };
}
const key = (cwd: string) => ({ cwd, host: "git.example.test:8443", repository: "team/repo", number: 7 });
const credential = (value: string): CredentialSnapshot => ({ provider: "gitlab", origin: "https://git.example.test:8443", account: value, sourceFingerprint: `configured-${value}`, value });
const code = (expected: string) => (error: unknown) => error instanceof ForgeError && error.code === expected && !error.message.includes("synthetic");

test("comment write uses the admitted GitLab destination with a fake HTTP transport", async (t) => {
  const f = await setup(t);
  const runtime = makeProviderRuntime({ get: () => ({ sourceControlHosts: {} } as never) });
  t.after(() => runtime.dispose());
  const adapter = await makeGitLabAdapter(runtime, { executable: f.bin });
  assert.ok(adapter.writePullRequest);
  const permissions = await adapter.writePullRequest("pr.capabilities", key(f.repo), {}, credential("synthetic-A"), signal());
  assert.ok(permissions && typeof permissions === "object" && "viewerPermissions" in permissions);
  assert.ok(!(permissions as { viewerPermissions: { actions: string[] } }).viewerPermissions.actions.includes("merge"));
  await f.configure({ mode: "pass", canMerge: true });
  const allowed = await adapter.writePullRequest("pr.capabilities", key(f.repo), {}, credential("synthetic-A"), signal());
  assert.ok((allowed as { viewerPermissions: { actions: string[] } }).viewerPermissions.actions.includes("merge"));
  const requests: Array<{ url: string; method: string; redirect: RequestRedirect | undefined; authorization: string | null }> = [];
  t.mock.method(globalThis, "fetch", async (url: RequestInfo | URL, init?: RequestInit) => {
    requests.push({ url: String(url), method: init?.method ?? "GET", redirect: init?.redirect, authorization: new Headers(init?.headers).get("authorization") });
    return new Response("{}", { status: 200 });
  });
  await adapter.writePullRequest("pr.comment", key(f.repo), { body: "hello" }, credential("synthetic-A"), signal());
  const calls = (await f.calls()).filter((c) => c.args[1]?.includes("merge_requests/7/notes"));
  assert.equal(calls.length, 0);
  assert.equal(requests.length, 1);
  assert.equal(requests[0]?.url, "https://git.example.test:8443/api/v4/projects/team%2Frepo/merge_requests/7/notes");
  assert.equal(requests[0]?.method, "POST");
  assert.equal(requests[0]?.redirect, "manual");
  assert.equal(requests[0]?.authorization, "Bearer synthetic-A");
});

test("GitLab actions never invoke an unproven CLI write", async (t) => {
  const f = await setup(t);
  const runtime = makeProviderRuntime({ get: () => ({ sourceControlHosts: {} } as never) });
  t.after(() => runtime.dispose());
  const adapter = await makeGitLabAdapter(runtime, { executable: f.bin });
  const before = (await f.calls()).length;
  let requests = 0;
  t.mock.method(globalThis, "fetch", async (_url: RequestInfo | URL, init?: RequestInit) => { requests++; assert.equal(init?.redirect, "manual"); return new Response("{}", { status: 200 }); });
  await adapter.writePullRequest!("pr.run_action", key(f.repo), { action: "close" }, credential("synthetic-A"), signal());
  assert.equal(requests, 1);
  assert.equal((await f.calls()).length, before);
  const result = await adapter.writePullRequest!("pr.capabilities", key(f.repo), {}, credential("synthetic-A"), signal()) as { capabilities: { actions: string[]; comment: boolean } };
  assert.ok(result.capabilities.actions.includes("close"));
  assert.equal(result.capabilities.comment, true);
});

test("GitLab disable auto merge uses one non-redirecting admitted API request", async (t) => {
  const f = await setup(t);
  const runtime = makeProviderRuntime({ get: () => ({ sourceControlHosts: {} } as never) });
  t.after(() => runtime.dispose());
  const adapter = await makeGitLabAdapter(runtime, { executable: f.bin });
  const requests: Array<{ url: string; method: string; redirect: RequestRedirect | undefined }> = [];
  t.mock.method(globalThis, "fetch", async (url: RequestInfo | URL, init?: RequestInit) => {
    requests.push({ url: String(url), method: init?.method ?? "GET", redirect: init?.redirect });
    return new Response("{}", { status: 200 });
  });
  await adapter.writePullRequest!("pr.run_action", key(f.repo), { action: "disable-auto-merge" }, credential("synthetic-A"), signal());
  assert.equal(requests.length, 1);
  assert.equal(requests[0]?.url, "https://git.example.test:8443/api/v4/projects/team%2Frepo/merge_requests/7/cancel_merge_when_pipeline_succeeds");
  assert.equal(requests[0]?.method, "POST");
  assert.equal(requests[0]?.redirect, "manual");
});

test("GitLab pinned merge never invokes the CLI and sends the expected SHA once", async (t) => {
  const f = await setup(t);
  const runtime = makeProviderRuntime({ get: () => ({ sourceControlHosts: {} } as never) });
  t.after(() => runtime.dispose());
  const adapter = await makeGitLabAdapter(runtime, { executable: f.bin });
  const requests: Array<{ url: string; body: string | null; redirect: RequestRedirect | undefined }> = [];
  t.mock.method(globalThis, "fetch", async (url: RequestInfo | URL, init?: RequestInit) => {
    requests.push({ url: String(url), body: typeof init?.body === "string" ? init.body : null, redirect: init?.redirect });
    return new Response("{}", { status: 200 });
  });
  await adapter.writePullRequest!("pr.run_action", key(f.repo), { action: "merge", mergeMethod: "squash", headSha: "abcdef123" }, credential("synthetic-A"), signal());
  assert.equal(requests.length, 1);
  assert.equal(requests[0]?.url, "https://git.example.test:8443/api/v4/projects/team%2Frepo/merge_requests/7/merge");
  assert.equal(requests[0]?.redirect, "manual");
  assert.deepEqual(JSON.parse(requests[0]!.body!), { sha: "abcdef123", squash: true, auto_merge: false });
  assert.ok(!(await f.calls()).some((entry) => entry.args[0] === "mr"));
});

test("redirect gate covers GET and POST, refuses any cross-origin request and inconclusive or failed probes", async (t) => {
  const f = await setup(t);
  const binary = await resolveGitLabBinary(f.bin); assert.ok(binary);
  for (const [mode, reason] of [["pass", "passed"], ["leak", "leak"], ["follow-clean", "leak"], ["indeterminate", "indeterminate"], ["failure", "failure"]] as const) {
    await f.configure({ mode });
    const result = await probeGitLabRedirects(binary, signal());
    assert.equal(result.reason, reason); assert.equal(result.passed, mode === "pass");
    if (mode === "pass") {
      const seen = (await readFile(join(f.dir, "probes.jsonl"), "utf8")).trim().split("\n").map((line) => JSON.parse(line));
      assert.deepEqual(seen, ["GET", "POST"].flatMap((method) => [301, 302, 303, 307, 308].map((status) => ({ method, status }))));
    }
  }
});

test("pinned driver binds simultaneous accounts and destination, bypasses caches, and normalizes results", async (t) => {
  const f = await setup(t);
  const runtime = makeProviderRuntime({ get: () => ({ sourceControlHosts: {} } as never) });
  t.after(() => runtime.dispose());
  const adapter = await makeGitLabAdapter(runtime, { executable: f.bin });
  const status = await adapter.status({}, signal()); assert.equal(status.status, "available"); assert.equal(status.detail, null);
  const a = credential("synthetic-A"), b = credential("synthetic-B");
  const auth = await adapter.status({ cwd: f.repo, credential: { ...a, account: "alice" } }, signal());
  assert.deepEqual(auth.auth, { status: "authenticated", account: "alice", host: "git.example.test:8443", detail: null });
  const [one, two] = await Promise.all([adapter.getPullRequestDetail(key(f.repo), a, signal()), adapter.getPullRequestDetail(key(f.repo), b, signal())]);
  assert.equal(one.summary.title, "Title A"); assert.equal(two.summary.title, "Title B");
  assert.equal(one.summary.state, "open"); assert.equal(one.summary.number, 7);
  assert.equal(one.body, "A description"); assert.equal(one.headSha, "abc123");
  assert.equal(one.reviewers?.[0]?.login, "reviewer"); assert.equal(one.summary.author?.login, "author");
  const summary = await adapter.getPullRequest(key(f.repo), a, signal()); assert.equal(summary.title, "Title A");
  const diff = await adapter.getPullRequestDiff!(key(f.repo), a, signal());
  assert.match(diff.patch, /src\/a\.ts/);
  const launched = (await f.calls()).filter((call) => call.args[0] === "api");
  assert.ok(launched.some((x) => x.token === a.value)); assert.ok(launched.some((x) => x.token === b.value));
  for (const c of launched) {
    assert.equal(c.host, "git.example.test:8443"); assert.equal(c.args.at(-2), "--hostname"); assert.equal(c.args.at(-1), c.host);
    assert.equal(c.access, ""); assert.equal(c.oauth, ""); assert.notEqual(c.home, process.env.HOME);
    if (process.env.GOAT_TEST_CANARY !== undefined) assert.equal(c.ambient, "");
    if (c.stdin) assert.equal(JSON.parse(c.stdin).variables.fullPath, "team/repo");
  }
  const before = (await f.calls()).length;
  await assert.rejects(adapter.getPullRequest(key(f.repo), { ...a, origin: "https://git.example.test" }, signal()), code("bad_request"));
  await assert.rejects(adapter.getPullRequest(key(f.repo), { ...a, provider: "github" }, signal()), code("bad_request"));
  await assert.rejects(adapter.getPullRequest({ ...key(f.repo), repository: "team/other" }, a, signal()), code("bad_request"));
  assert.equal((await f.calls()).length, before);
  execFileSync("git", ["-C", f.repo, "remote", "add", "upstream", "https://other.test/team/repo.git"]);
  await assert.rejects(adapter.getPullRequest(key(f.repo), a, signal()), code("bad_request"));
  assert.equal((await f.calls()).length, before);
});

test("CLI snapshots are read for the exact host and rotation or expired login refuses launch", async (t) => {
  const f = await setup(t);
  const runtime = makeProviderRuntime({ get: () => ({ sourceControlHosts: {} } as never) });
  t.after(() => runtime.dispose());
  const adapter = await makeGitLabAdapter(runtime, { executable: f.bin });
  const binary = await resolveGitLabBinary(f.bin); assert.ok(binary);
  const snapshot = await readGitLabCliCredential({ runtime, binary, cwd: f.repo, origin: "https://git.example.test:8443", account: "alice" });
  assert.ok(!JSON.stringify(snapshot).includes("synthetic-cli"));
  assert.equal(snapshot.value, "synthetic-cli"); assert.equal(snapshot.account, "alice");
  await assert.rejects(readGitLabCliCredential({ runtime, binary, cwd: f.repo, origin: "https://git.example.test:8443", account: "bob" }), code("unavailable"));
  await adapter.getPullRequest(key(f.repo), snapshot, signal());
  const before = (await f.calls()).filter((c) => c.args[0] === "api").length;
  await f.configure({ mode: "pass", cliToken: "synthetic-rotated" });
  await assert.rejects(adapter.getPullRequest(key(f.repo), snapshot, signal()), code("unavailable"));
  assert.equal((await f.calls()).filter((c) => c.args[0] === "api").length, before);
  const rotated = await readGitLabCliCredential({ runtime, binary, cwd: f.repo, origin: "https://git.example.test:8443", account: "alice" });
  assert.notEqual(rotated.sourceFingerprint, snapshot.sourceFingerprint);
  assert.equal((await adapter.getPullRequest(key(f.repo), rotated, signal())).title, "Title B");
  await f.configure({ mode: "pass", expired: true });
  const auth = await adapter.status({ cwd: f.repo, credential: { ...credential("synthetic-A"), account: "alice" } }, signal());
  assert.equal(auth.auth.status, "unauthenticated");
  await assert.rejects(readGitLabCliCredential({ runtime, binary, cwd: f.repo, origin: "https://git.example.test:8443", account: "alice" }), code("unavailable"));
  await assert.rejects(adapter.getPullRequest(key(f.repo), credential("synthetic-A"), signal()), code("unavailable"));
  for (const c of (await f.calls()).filter((x) => x.args[0] === "auth")) {
    assert.deepEqual(c.args, ["auth", "token", "--hostname", "git.example.test:8443"]); assert.equal(c.token, "");
  }
});

test("cancellation interrupts a running fake glab child", async (t) => {
  const f = await setup(t);
  const runtime = makeProviderRuntime({ get: () => ({ sourceControlHosts: {} } as never) }); t.after(() => runtime.dispose());
  const adapter = await makeGitLabAdapter(runtime, { executable: f.bin });
  await f.configure({ mode: "pass", stall: true });
  const controller = new AbortController();
  const pending = adapter.getPullRequest(key(f.repo), credential("synthetic-A"), controller.signal);
  const outcome = pending.then(() => null, (error) => error);
  const readyBy = Date.now() + 10_000;
  let started: any;
  while (Date.now() < readyBy) {
    started = (await f.calls()).find((c) => c.args[1]?.includes("merge_requests/"));
    if (started) break;
    await new Promise((resolve) => setTimeout(resolve, 20));
  }
  assert.ok(started, "fake glab did not prove it started");
  controller.abort();
  assert.ok(code("cancelled")(await outcome));
  assert.throws(() => process.kill(started.pid, 0), { code: "ESRCH" });
});

test("credential canaries in title, body and URL cause fixed refusals", async (t) => {
  const f = await setup(t);
  const runtime = makeProviderRuntime({ get: () => ({ sourceControlHosts: {} } as never) }); t.after(() => runtime.dispose());
  const adapter = await makeGitLabAdapter(runtime, { executable: f.bin });
  const secret = credential('synthetic-"quoted"');
  for (const field of ["title", "body", "url"]) {
    await f.configure({ mode: "pass", echo: field });
    await assert.rejects(adapter.getPullRequestDetail(key(f.repo), secret, signal()), code("transport"));
  }
});

test("returned PR host, repository and number must match the admitted target", async (t) => {
  const f = await setup(t);
  const runtime = makeProviderRuntime({ get: () => ({ sourceControlHosts: {} } as never) }); t.after(() => runtime.dispose());
  const adapter = await makeGitLabAdapter(runtime, { executable: f.bin });
  for (const mismatch of ["host", "repository", "number", "record"]) {
    await f.configure({ mode: "pass", mismatch });
    await assert.rejects(adapter.getPullRequest(key(f.repo), credential("synthetic-A"), signal()), code("transport"));
  }
});

test("unbound numeric pipeline project is refused before dispatch", async (t) => {
  const f = await setup(t);
  const runtime = makeProviderRuntime({ get: () => ({ sourceControlHosts: {} } as never) }); t.after(() => runtime.dispose());
  const adapter = await makeGitLabAdapter(runtime, { executable: f.bin });
  await f.configure({ mode: "pass", pipeline: true, projectId: 456 });
  await assert.rejects(adapter.getPullRequestDetail(key(f.repo), credential("synthetic-A"), signal()), code("unavailable"));
  assert.ok(!(await f.calls()).some((c) => c.args[1]?.startsWith("projects/123/")));
  await f.configure({ mode: "pass", pipeline: true, projectId: 123 });
  assert.equal((await adapter.getPullRequestDetail(key(f.repo), credential("synthetic-A"), signal())).summary.number, 7);
  assert.ok((await f.calls()).some((c) => c.args[1]?.startsWith("projects/123/pipelines/11/bridges")));
});

test("raw provider output accepts exactly 8,000,000 bytes and rejects the next byte", async (t) => {
  const f = await setup(t);
  const runtime = makeProviderRuntime({ get: () => ({ sourceControlHosts: {} } as never) });
  t.after(() => runtime.dispose());
  const adapter = await makeGitLabAdapter(runtime, { executable: f.bin });
  await f.configure({ mode: "pass", rawBytes: 8_000_000 });
  assert.equal((await adapter.getPullRequest(key(f.repo), credential("synthetic-A"), signal())).title, "Title A");
  await f.configure({ mode: "pass", rawBytes: 8_000_001 });
  await assert.rejects(adapter.getPullRequest(key(f.repo), credential("synthetic-A"), signal()), code("payload_too_large"));
});

const diffCalls = async (f: { calls: () => Promise<Array<{ args: string[] }>> }) =>
  (await f.calls()).map((c) => c.args[1] ?? "").filter((path) => path.includes("/merge_requests/7/diffs?")).map((path) => path.split("?")[1]);

test("a GitLab diff page above 8,000,000 bytes is re-read as aligned smaller pages, nothing dropped", async (t) => {
  const f = await setup(t);
  const runtime = makeProviderRuntime({ get: () => ({ sourceControlHosts: {} } as never) });
  t.after(() => runtime.dispose());
  const adapter = await makeGitLabAdapter(runtime, { executable: f.bin });
  // 45 files of 400 kB: page 1 (30 files, about 12 MB) overflows; page 2 (15 files, about 6 MB) fits.
  await f.configure({ mode: "pass", cliToken: "synthetic-cli", diffFiles: 45, diffBytes: 400_000 });
  const first = await adapter.getPullRequestDiff!(key(f.repo), credential("synthetic-A"), signal());
  const names = (patch: string) => [...patch.matchAll(/^diff --git a\/src\/file-(\d+)\.ts /gmu)].map((m) => Number(m[1]));
  assert.deepEqual(names(first.patch), Array.from({ length: 30 }, (_, i) => i));
  assert.equal(first.nextCursor, "2");
  assert.deepEqual(await diffCalls(f), ["per_page=30&page=1", "per_page=15&page=1", "per_page=15&page=2"]);
  const second = await adapter.getPullRequestDiff!({ ...key(f.repo), cursor: "2" }, credential("synthetic-A"), signal());
  assert.deepEqual(names(second.patch), Array.from({ length: 15 }, (_, i) => 30 + i));
  assert.equal(second.nextCursor, null);
});

test("a single GitLab diff file above 8,000,000 bytes stays payload_too_large", async (t) => {
  const f = await setup(t);
  const runtime = makeProviderRuntime({ get: () => ({ sourceControlHosts: {} } as never) });
  t.after(() => runtime.dispose());
  const adapter = await makeGitLabAdapter(runtime, { executable: f.bin });
  await f.configure({ mode: "pass", cliToken: "synthetic-cli", diffFiles: 2, diffBytes: 8_100_000 });
  await assert.rejects(adapter.getPullRequestDiff!(key(f.repo), credential("synthetic-A"), signal()), code("payload_too_large"));
  // 30 -> 15 -> 5 -> 1 item per page, stopping at the first single item that cannot fit.
  assert.deepEqual(await diffCalls(f), ["per_page=30&page=1", "per_page=15&page=1", "per_page=5&page=1", "per_page=1&page=1"]);
});

test("a reassembled GitLab page above the 16 MiB budget is refused, never truncated", async (t) => {
  const f = await setup(t);
  const runtime = makeProviderRuntime({ get: () => ({ sourceControlHosts: {} } as never) });
  t.after(() => runtime.dispose());
  const adapter = await makeGitLabAdapter(runtime, { executable: f.bin });
  // 30 files of 600 kB: every 5-file sub-page fits, but the whole page is about 18 MB.
  await f.configure({ mode: "pass", cliToken: "synthetic-cli", diffFiles: 30, diffBytes: 600_000 });
  await assert.rejects(adapter.getPullRequestDiff!(key(f.repo), credential("synthetic-A"), signal()), code("payload_too_large"));
});

test("a GitLab sub-page with bytes that are not UTF-8 is refused", async (t) => {
  const f = await setup(t);
  const runtime = makeProviderRuntime({ get: () => ({ sourceControlHosts: {} } as never) });
  t.after(() => runtime.dispose());
  const adapter = await makeGitLabAdapter(runtime, { executable: f.bin });
  await f.configure({ mode: "pass", cliToken: "synthetic-cli", diffFiles: 45, diffBytes: 400_000, invalidUtf8: true });
  await assert.rejects(adapter.getPullRequestDiff!(key(f.repo), credential("synthetic-A"), signal()), code("transport"));
});

test("missing CLI and failed activation remain unavailable", async (t) => {
  const f = await setup(t);
  const runtime = makeProviderRuntime({ get: () => ({ sourceControlHosts: {} } as never) }); t.after(() => runtime.dispose());
  const missing = await makeGitLabAdapter(runtime, { executable: join(f.dir, "no-such-glab") });
  assert.equal((await missing.status({}, signal())).status, "missing");
  await assert.rejects(missing.getPullRequest(key(f.repo), credential("synthetic-A"), signal()), code("unavailable"));
  await f.configure({ mode: "leak" });
  const unsafe = await makeGitLabAdapter(runtime, { executable: f.bin });
  assert.match((await unsafe.status({}, signal())).detail ?? "", /unavailable/);
  await assert.rejects(unsafe.getPullRequest(key(f.repo), credential("synthetic-A"), signal()), code("unavailable"));
  await f.configure({ mode: "pass" });
  const bound = await makeGitLabAdapter(runtime, { executable: f.bin });
  await writeFile(f.bin, "\n// replaced after probe\n", { flag: "a" });
  assert.match((await bound.status({}, signal())).detail ?? "", /unavailable/);
  await assert.rejects(bound.getPullRequest(key(f.repo), credential("synthetic-A"), signal()), code("unavailable"));
});


test("GitLab capabilities preserve reported and omitted auto-merge metadata", async (t) => {
  const f = await setup(t);
  const runtime = makeProviderRuntime({ get: () => ({ sourceControlHosts: {} } as never) });
  t.after(() => runtime.dispose());
  const adapter = await makeGitLabAdapter(runtime, { executable: f.bin });
  await f.configure({ mode: "pass", cliToken: "synthetic-cli", autoMerge: true });
  const result = await adapter.writePullRequest!("pr.capabilities", key(f.repo), {}, credential("synthetic-A"), signal()) as Record<string, unknown>;
  assert.equal(result.autoMergeEnabled, true);
  assert.equal(result.autoMergeMethod, "squash");
  assert.equal(Object.hasOwn(result, "workflowApprovalsRequired"), false);
  assert.equal(Object.hasOwn(result, "accountId"), false);
  await f.configure({ mode: "pass", cliToken: "synthetic-cli" });
  const absent = await adapter.writePullRequest!("pr.capabilities", key(f.repo), {}, credential("synthetic-A"), signal()) as Record<string, unknown>;
  assert.equal(Object.hasOwn(absent, "autoMergeEnabled"), false);
  assert.equal(Object.hasOwn(absent, "autoMergeMethod"), false);
});

for (const [field, expected] of [["autoMergeEnabled", true], ["autoMergeMethod", "squash"]] as const) {
  test(`GitLab capability field ${field}`, async (t) => {
    const f = await setup(t);
    const runtime = makeProviderRuntime({ get: () => ({ sourceControlHosts: {} } as never) });
    t.after(() => runtime.dispose());
    const adapter = await makeGitLabAdapter(runtime, { executable: f.bin });
    await f.configure({ mode: "pass", cliToken: "synthetic-cli", autoMerge: true });
    const result = await adapter.writePullRequest!("pr.capabilities", key(f.repo), {}, credential("synthetic-A"), signal()) as Record<string, unknown>;
    assert.equal(result[field], expected);
  });
}

/** A host data folder that happens to sit inside an unrelated checkout. */
async function contextInsideForeignCheckout(f: { dir: string }) {
  const outer = join(f.dir, "outer");
  await mkdir(outer);
  execFileSync("git", ["init", "--quiet", outer]);
  execFileSync("git", ["-C", outer, "remote", "add", "origin", "https://other.test/team/elsewhere.git"]);
  const context = join(outer, "goat-data");
  await mkdir(context);
  return { outer, context };
}

test("reads from the host credential context bind to the URL project without a checkout", async (t) => {
  const f = await setup(t);
  const { outer, context } = await contextInsideForeignCheckout(f);
  const runtime = makeProviderRuntime({ get: () => ({ sourceControlHosts: {} } as never) });
  t.after(() => runtime.dispose());
  const options = { executable: f.bin, credentialContext: context };
  const adapter = await makeGitLabAdapter(runtime, options);
  const a = credential("synthetic-A");
  assert.equal((await adapter.getPullRequest(key(context), a, signal())).title, "Title A");
  const detail = await adapter.getPullRequestDetail(key(context), a, signal());
  assert.equal(detail.summary.number, 7);
  assert.equal(detail.summary.title, "Title A");
  const launched = (await f.calls()).filter((c) => c.args[0] === "api");
  assert.ok(launched.length > 0);
  for (const c of launched) {
    assert.equal(c.args.at(-2), "--hostname");
    assert.equal(c.args.at(-1), "git.example.test:8443");
    assert.ok(c.args[1] === "graphql" || c.args[1].startsWith("projects/team%2Frepo"), c.args[1]);
    if (c.stdin) assert.equal(JSON.parse(c.stdin).variables.fullPath, "team/repo");
    assert.ok(!c.cwd.startsWith(outer), "glab ran inside the unrelated checkout: " + c.cwd);
    assert.ok(c.ceiling, "git discovery is fenced for glab");
    assert.ok(c.cwd.startsWith(c.ceiling), "the ceiling stops discovery right above glab's folder");
  }
});

test("the credential context relaxes nothing for other folders, real checkouts or writes", async (t) => {
  const f = await setup(t);
  const { context } = await contextInsideForeignCheckout(f);
  const plain = join(f.dir, "plain");
  await mkdir(plain);
  const runtime = makeProviderRuntime({ get: () => ({ sourceControlHosts: {} } as never) });
  t.after(() => runtime.dispose());
  const options = { executable: f.bin, credentialContext: context };
  const adapter = await makeGitLabAdapter(runtime, options);
  const a = credential("synthetic-A");
  const apiCalls = async () => (await f.calls()).filter((c) => c.args[0] === "api").length;
  const before = await apiCalls();
  // A folder that is not the context and not a checkout still needs a matching checkout.
  await assert.rejects(adapter.getPullRequest(key(plain), a, signal()), code("unavailable"));
  // A real checkout whose remotes name another project is still refused.
  execFileSync("git", ["-C", f.repo, "remote", "add", "upstream", "https://other.test/team/repo.git"]);
  await assert.rejects(adapter.getPullRequest(key(f.repo), a, signal()), code("bad_request"));
  // Writes never run from the context.
  let requests = 0;
  t.mock.method(globalThis, "fetch", async () => { requests++; return new Response("{}", { status: 200 }); });
  await assert.rejects(adapter.writePullRequest!("pr.comment", key(context), { body: "hello" }, a, signal()), code("unavailable"));
  assert.equal(requests, 0);
  assert.equal(await apiCalls(), before);
});

test("the glab login for the credential context is read in a private folder", async (t) => {
  const f = await setup(t);
  const { outer, context } = await contextInsideForeignCheckout(f);
  const runtime = makeProviderRuntime({ get: () => ({ sourceControlHosts: {} } as never) });
  t.after(() => runtime.dispose());
  const options = { executable: f.bin, credentialContext: context };
  const adapter = await makeGitLabAdapter(runtime, options);
  const identity = await adapter.resolveGitLabCliCredential({ cwd: context, origin: "https://git.example.test:8443", account: "alice" }, signal());
  assert.equal(identity.account, "alice");
  const glab = (await f.calls()).filter((c) => c.args[0] === "auth" || c.args[0] === "api");
  assert.ok(glab.length > 0);
  for (const c of glab) {
    assert.ok(!c.cwd.startsWith(outer), "glab ran inside the unrelated checkout: " + c.cwd);
    assert.ok(c.ceiling, "git discovery is fenced for glab");
  }
});

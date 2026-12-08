import assert from "node:assert/strict";
import { test } from "node:test";

import { createServer } from "../src/server.ts";

const credential = {
  provider: "github", origin: "https://example.test", account: null,
  sourceFingerprint: "opaque-fingerprint", value: "credential-canary-739",
};
const key = { cwd: "/repo", host: "example.test", repository: "org/repo", number: 7 };
const summary = {
  host: key.host, repository: key.repository, number: key.number, url: "https://example.test/pr/7",
  state: "open", title: "credential-canary-739", headBranch: "head", baseBranch: "main", isDraft: false,
  updatedAt: null, syncedAt: "now", author: { login: "a", name: null, avatarUrl: null },
};

test("a credential found in successful PR content is refused without any result", async () => {
  const responses: Array<Record<string, unknown>> = [];
  const server = createServer({
    makeDriver: () => ({ getPullRequest: async () => summary }),
    write: (line, done) => { responses.push(JSON.parse(line) as Record<string, unknown>); done(); },
    diagnostic: () => {}, exit: () => {},
  });
  server.handleLine(JSON.stringify({ id: 1, method: "initialize", params: { protocol: 1, driver: "real" } }));
  await new Promise((resolve) => setImmediate(resolve));
  server.handleLine(JSON.stringify({ id: 2, method: "pr.get", params: { ...key, credential } }));
  await new Promise((resolve) => setImmediate(resolve));
  assert.deepEqual(responses.find((frame) => frame.id === 2), {
    id: 2, error: { code: "transport", message: "Forge request failed" },
  });
  await server.close();
});

import { inspect } from "node:util";
import type { PullRequestSummary } from "@goat2/contracts-rs";
import { FakeForgeDriver } from "../src/fake.ts";
import { ForgeError, rememberGitLabCliToken, type ForgeDriver, type ForgeProviderStatus, type ForgeRequestContext, type PullRequestDetail } from "../src/protocol.ts";
import { isActivity, isDetail, isProviderStatus, parseCredential, parseProviderRequest, parsePullRequestRequest } from "../src/validation.ts";
import { toDetail } from "../src/drivers/mapping.ts";
import type { ProviderChangeRequestDetail } from "../../../packages/v1/source-control-core/src/server/PullRequestProvider.ts";

const cleanSummary: PullRequestSummary = { ...summary, title: "safe title" };
const detail: PullRequestDetail = {
  summary: cleanSummary, body: "description", headSha: "abc123",
  reviewers: [{ login: "reviewer", name: null, avatarUrl: null, isBot: false }],
  checks: [{ name: "test", status: "success", description: null, url: null, required: true }],
  mergeCapabilities: { merge: true, squash: true, rebase: false, "fast-forward": false },
};
const status: ForgeProviderStatus = {
  kind: "github", label: "GitHub", status: "available", version: null,
  installHint: "Install gh", detail: null,
  auth: { status: "unknown", account: null, host: null, detail: null },
};
const fixed = (code: string, message: string) => ({ code, message });
const tick = () => new Promise<void>((resolve) => setImmediate(resolve));

test("detail accepts a merge queue removal and rejects invalid events", () => {
  const removal = { id: "event-1", removedAt: "2026-01-01T00:00:00Z", reason: "checks failed" };
  assert.equal(isDetail({ ...detail, mergeQueueRemoval: removal }), true);
  assert.equal(isDetail({ ...detail, mergeQueueRemoval: { ...removal, id: "" } }), false);
});

test("provider detail maps the latest merge queue removal", () => {
  const removal = { id: "event-1", removedAt: "2026-01-01T00:00:00Z", reason: "checks failed" };
  const provider = { ...summary, number: 7, body: "", reviewers: [], checks: [],
    mergeCapabilities: { merge: true, squash: true, rebase: true }, mergeQueueRemoval: removal } as unknown as ProviderChangeRequestDetail;
  assert.deepEqual(toDetail({ ...key, host: "github.com" }, provider, "now").mergeQueueRemoval, removal);
  assert.equal(toDetail(key, provider, "now").mergeQueueRemoval, undefined);
});

test("activity carries stable remarks and rejects malformed or secret-bearing replies", async () => {
  const activity = {
    viewer: "agent", commentsTruncated: false, reviewThreadsTruncated: false,
    checkRuns: [{ id: "run:1", name: "build", author: "actions", status: "completed", conclusion: "success",
      startedAt: "2026-01-01T00:00:00Z", completedAt: "2026-01-01T00:01:00Z", url: null }],
    comments: [{ id: "review:1", kind: "review" as const, author: { login: "reviewer", name: null, avatarUrl: null },
      body: "looks good", createdAt: "2026-01-01T00:00:00Z", editedAt: null, url: null, path: null, reviewState: "APPROVED" }],
  };
  assert.equal(isActivity(activity), true);
  assert.equal(isActivity({ ...activity, comments: [{ ...activity.comments[0], id: "" }] }), false);
  assert.equal(isActivity({ ...activity, commentsTruncated: undefined }), false);
  assert.equal(isActivity({ ...activity, checkRuns: [{ ...activity.checkRuns[0], id: "" }] }), false);
  let result = activity;
  const h = makeHarness({ getPullRequest: async () => cleanSummary, getPullRequestActivity: async () => result });
  h.send(1, "initialize", { protocol: 1, driver: "real" }); await tick();
  h.send(2, "pr.activity", { ...key, credential }); await tick();
  assert.deepEqual(h.responses.find((frame) => frame.id === 2), { id: 2, result: activity });
  result = { ...activity, comments: [{ ...activity.comments[0]!, body: credential.value }] };
  h.send(3, "pr.activity", { ...key, credential }); await tick();
  assert.deepEqual(h.responses.find((frame) => frame.id === 3), { id: 3, error: fixed("transport", "Forge request failed") });
  await h.server.close();
});

function makeHarness(driver: ForgeDriver, name = "real") {
  const responses: Array<Record<string, unknown>> = [];
  const diagnostics: string[] = [];
  const exits: number[] = [];
  const server = createServer({
    makeDriver: (selected) => selected === name ? driver : undefined,
    write: (line, done) => { responses.push(JSON.parse(line) as Record<string, unknown>); done(); },
    diagnostic: (message) => diagnostics.push(message), exit: (code) => exits.push(code),
  });
  const send = (id: number, method: string, params?: unknown) => server.handleLine(JSON.stringify({ id, method, params }));
  return { server, responses, diagnostics, exits, send };
}

test("credential admission is closed, normalized, paired and value-safe", () => {
  const accepted = parseCredential({
    ...credential, credentialId: "60ad2200-6ea9-4890-8ba1-8a32e532a1ed", generation: 1,
  });
  assert.equal(accepted.value, credential.value);
  assert.equal(accepted.account, null);
  assert.equal(Object.isFrozen(accepted), true);
  assert.doesNotMatch(inspect(accepted), /credential-canary-739/);
  assert.doesNotMatch(JSON.stringify(accepted), /credential-canary-739/);
  assert.equal(Object.hasOwn({ ...accepted }, "value"), false);
  for (const invalid of [
    { ...credential, value: "" }, { ...credential, value: null }, { ...credential, account: "" },
    { ...credential, account: undefined }, { ...credential, provider: "GitHub" },
    { ...credential, provider: "github\n" }, { ...credential, sourceFingerprint: "" },
    { ...credential, origin: "https://example.test/" }, { ...credential, origin: "https://EXAMPLE.test" },
    { ...credential, origin: "https://example.test:443" }, { ...credential, origin: "https://u:p@example.test" },
    { ...credential, origin: "https://example.test/path" }, { ...credential, origin: "https://example.test?x=1" },
    { ...credential, credentialId: "60ad2200-6ea9-4890-8ba1-8a32e532a1ed" },
    { ...credential, generation: 1 }, { ...credential, credentialId: "bad", generation: 1 },
    { ...credential, credentialId: "60ad2200-6ea9-4890-8ba1-8a32e532a1ed", generation: 0 },
    { ...credential, credentialId: "60ad2200-6ea9-4890-8ba1-8a32e532a1ed", generation: 2 ** 53 },
    { ...credential, extra: credential.value },
  ]) {
    assert.throws(() => parseCredential(invalid), { code: "bad_request", message: "Invalid request" });
  }
  assert.throws(() => parsePullRequestRequest({ ...key, credential: { ...credential, origin: "https://example.test:8443" } }));
  assert.equal(parsePullRequestRequest({ ...key, host: "example.test:8443", credential: { ...credential, origin: "https://example.test:8443" } }).key.host, "example.test:8443");
  assert.throws(() => parsePullRequestRequest({ ...key, credential: null }));
  assert.throws(() => parseProviderRequest({ credential: null }));
  assert.throws(() => parseProviderRequest({ cwd: null }));
  assert.throws(() => parseProviderRequest({ extra: credential.value }));
});

test("private detail and status DTOs enforce nested closed and nullable fields", () => {
  assert.equal(isDetail(detail), true);
  assert.equal(isDetail({ summary: { ...cleanSummary, author: undefined } }), false);
  const { author: _author, ...withoutAuthor } = cleanSummary;
  assert.equal(isDetail({ summary: withoutAuthor }), true);
  assert.equal(isDetail({ ...detail, body: "", headSha: "abc" }), true);
  for (const invalid of [
    { ...detail, extra: true }, { ...detail, body: null }, { ...detail, headSha: null },
    { ...detail, headSha: " " }, { ...detail, reviewers: null },
    { ...detail, reviewers: [{ login: "x", name: null }] },
    { ...detail, reviewers: [{ login: "x", name: null, avatarUrl: null, unknown: true }] },
    { ...detail, checks: [{ name: "test", status: "success", url: null }] },
    { ...detail, checks: [{ name: "test", status: "bad", description: null, url: null }] },
    { ...detail, checks: [{ name: "test", status: "success", description: null, url: null, required: null }] },
    { ...detail, checks: [{ name: "test", status: "success", description: null, url: null, extra: true }] },
    { ...detail, mergeCapabilities: { merge: true, squash: false, rebase: true, "fast-forward": null } },
    { ...detail, mergeCapabilities: { merge: true, squash: false, rebase: true, extra: true } },
    { ...detail, summary: { ...cleanSummary, changedFiles: 4_294_967_296 } },
  ]) assert.equal(isDetail(invalid), false);
  assert.equal(isDetail({ ...detail, summary: { ...cleanSummary, changedFiles: 4_294_967_295 } }), true);
  assert.equal(isProviderStatus(status), true);
  assert.equal(isProviderStatus({ ...status, auth: { ...status.auth, status: "authenticated" }, tokenDiagnostics: { kind: "classic", missingScopes: ["workflow"] } }), true);
  for (const tokenDiagnostics of [{ kind: "github-app", missingScopes: ["repo"] }, { kind: "classic", missingScopes: ["repo", "repo"] }, { kind: "classic", missingScopes: ["private"] }, { kind: "unknown", extra: "secret" }]) assert.equal(isProviderStatus({ ...status, auth: { ...status.auth, status: "authenticated" }, tokenDiagnostics }), false);
  for (const invalid of [
    { ...status, extra: true }, { ...status, executable: null }, { ...status, version: undefined },
    { ...status, auth: { ...status.auth, account: "guessed" } },
    { ...status, auth: { ...status.auth, status: "unexpected" } },
    { ...status, auth: { ...status.auth, extra: true } },
    { ...status, auth: { ...status.auth, accounts: [{ host: "h", account: "a", active: true, authenticated: true }] } },
    { ...status, auth: { ...status.auth, status: "authenticated", accounts: [{ host: "h", account: "a", active: true, authenticated: true, extra: 1 }] } },
  ]) assert.equal(isProviderStatus(invalid), false);
  assert.equal(isProviderStatus({ ...status, auth: { ...status.auth, status: "authenticated", account: "a", accounts: [{ host: "h", account: "a", active: true, authenticated: true }] } }), true);
});

test("real operations require snapshots, preserve per-call contexts and verify result identity", async () => {
  const captured: ForgeRequestContext[] = [];
  let response: PullRequestSummary = cleanSummary;
  const h = makeHarness({
    getPullRequest: async (_key, _signal, context) => { captured.push(context); return response; },
    getPullRequestDetail: async (_key, _signal, context) => { captured.push(context); return detail; },
    getProviderStatus: async (context) => { captured.push(context); return [status]; },
  });
  h.send(1, "initialize", { protocol: 1, driver: "real" });
  await tick();
  h.send(2, "pr.get", key);
  h.send(3, "pr.detail", key);
  h.send(4, "forge.providers", {});
  h.send(5, "pr.get", { ...key, credential });
  h.send(6, "pr.detail", { ...key, credential: { ...credential, value: "other-credential", account: "other" } });
  await tick();
  assert.deepEqual(h.responses.find((item) => item.id === 2)?.result, cleanSummary);
  assert.deepEqual(h.responses.find((item) => item.id === 3)?.result, detail);
  assert.deepEqual(h.responses.find((item) => item.id === 4)?.result, [status]);
  assert.deepEqual(h.responses.find((item) => item.id === 5)?.result, cleanSummary);
  assert.deepEqual(h.responses.find((item) => item.id === 6)?.result, detail);
  assert.equal(captured.length, 5);
  assert.equal(captured[0]?.credential, undefined);
  assert.equal(captured[1]?.credential, undefined);
  assert.equal(captured[2]?.credential, undefined);
  assert.equal(captured[3]?.credential?.value, credential.value);
  assert.equal(captured[4]?.credential?.value, "other-credential");
  assert.equal(captured[4]?.credential?.account, "other");
  response = { ...cleanSummary, number: 8 };
  h.send(7, "pr.get", { ...key, credential });
  await tick();
  assert.deepEqual(h.responses.find((item) => item.id === 7)?.error, fixed("transport", "Forge request failed"));
  await h.server.close();
});

test("canary in title, body, URL, author and status refuses the complete success", async () => {
  let result: PullRequestDetail = detail;
  let statuses: ForgeProviderStatus[] = [status];
  const h = makeHarness({
    getPullRequest: async () => result.summary,
    getPullRequestDetail: async () => result,
    getProviderStatus: async () => statuses,
  });
  h.send(1, "initialize", { protocol: 1, driver: "real" });
  await tick();
  const variants: PullRequestDetail[] = [
    { ...detail, summary: { ...cleanSummary, title: `prefix ${credential.value} suffix` } },
    { ...detail, body: `prefix ${credential.value} suffix` },
    { ...detail, summary: { ...cleanSummary, url: `https://example.test/${credential.value}` } },
    { ...detail, summary: { ...cleanSummary, author: { login: credential.value, name: null, avatarUrl: null } } },
    { ...detail, reviewers: [{ login: "user", name: credential.value, avatarUrl: null }] },
    { ...detail, checks: [{ name: "test", status: "success", description: credential.value, url: null }] },
  ];
  let id = 10;
  for (const variant of variants) {
    result = variant;
    h.send(id++, "pr.detail", { ...key, credential });
    await tick();
  }
  statuses = [{ ...status, detail: credential.value }];
  h.send(id++, "forge.providers", { credential });
  await tick();
  for (const frame of h.responses.filter((item) => typeof item.id === "number" && item.id >= 10)) {
    assert.deepEqual(frame.error, fixed("transport", "Forge request failed"));
    assert.equal(Object.hasOwn(frame, "result"), false);
  }
  assert.equal(h.responses.filter((item) => typeof item.id === "number" && item.id >= 10).length, variants.length + 1);
  assert.doesNotMatch(JSON.stringify([h.responses, h.diagnostics]), /credential-canary-739/);
  await h.server.close();
});

test("provider failures use fixed errors and cannot emit exception contents", async () => {
  let cause: unknown = new Error(credential.value);
  const h = makeHarness({ getPullRequest: async () => { throw cause; } });
  h.send(1, "initialize", { protocol: 1, driver: "real" });
  await tick();
  h.send(2, "pr.get", { ...key, credential });
  await tick();
  for (const [id, code, message] of [
    [3, "payload_too_large", "This GitLab list is too large to load at once; narrow it with filters"],
    [4, "origin_viewer_unavailable", "Cursor Origin pull request lists are unavailable until the account can be verified."],
  ] as const) {
    cause = new ForgeError(code);
    h.send(id, "pr.get", { ...key, credential });
    await tick();
    assert.deepEqual(h.responses.find((frame) => frame.id === id)?.error, fixed(code, message));
  }
  assert.deepEqual(h.responses.find((frame) => frame.id === 2)?.error, fixed("transport", "Forge request failed"));
  h.send(5, "pr.get", { ...key, credential: { ...credential, extra: credential.value } });
  await tick();
  assert.deepEqual(h.responses.find((frame) => frame.id === 5)?.error, fixed("bad_request", "Invalid request"));
  assert.doesNotMatch(JSON.stringify([h.responses, h.diagnostics]), /credential-canary-739/);
  await h.server.close();
});

test("cancel aborts every read and shutdown waits for the cancelled operation to settle", async () => {
  for (const method of ["pr.get", "pr.detail", "forge.providers"] as const) {
    let signal: AbortSignal | undefined;
    let settle: (() => void) | undefined;
    const delayed = (received: AbortSignal, value: PullRequestSummary | PullRequestDetail | ForgeProviderStatus[]) => {
      signal = received;
      return new Promise<typeof value>((resolve) => { settle = () => resolve(value); });
    };
    const h = makeHarness({
      getPullRequest: (_key, received) => delayed(received, cleanSummary) as Promise<PullRequestSummary>,
      getPullRequestDetail: (_key, received) => delayed(received, detail) as Promise<PullRequestDetail>,
      getProviderStatus: (_context, received) => delayed(received, [status]) as Promise<ForgeProviderStatus[]>,
    });
    h.send(1, "initialize", { protocol: 1, driver: "real" });
    await tick();
    h.send(2, method, method === "forge.providers" ? { credential } : { ...key, credential });
    h.send(3, "cancel", { targetId: 2 });
    await tick();
    assert.equal(signal?.aborted, true, method);
    assert.equal(h.responses.some((item) => item.id === 2 || item.id === 3), false);
    h.send(4, "shutdown", {});
    await tick();
    assert.equal(h.responses.some((item) => item.id === 4), false, method);
    assert.deepEqual(h.exits, []);
    assert.ok(settle);
    settle();
    await tick();
    assert.deepEqual(h.responses.find((item) => item.id === 2)?.error, fixed("cancelled", "Forge request cancelled"));
    assert.deepEqual(h.responses.find((item) => item.id === 3)?.result, {});
    assert.deepEqual(h.responses.find((item) => item.id === 4)?.result, {});
    assert.equal(h.responses.filter((item) => item.id === 2).length, 1);
    assert.deepEqual(h.exits, [0]);
  }
});

test("cancel responses wait for driver cleanup", async () => {
  let finish!: () => void;
  let observed!: AbortSignal;
  const h = makeHarness({ getPullRequest: (_key, signal) => {
    observed = signal;
    return new Promise((resolve) => { finish = () => resolve(cleanSummary); });
  } });
  h.send(1, "initialize", { protocol: 1, driver: "real" }); await tick();
  h.send(2, "pr.get", { ...key, credential });
  h.send(3, "cancel", { targetId: 2 }); await tick();
  assert.equal(observed.aborted, true);
  assert.equal(h.responses.some((frame) => frame.id === 2 || frame.id === 3), false);
  finish(); await tick();
  assert.deepEqual(h.responses.find((frame) => frame.id === 2)?.error, fixed("cancelled", "Forge request cancelled"));
  assert.deepEqual(h.responses.find((frame) => frame.id === 3)?.result, {});
  await h.server.close();
});

test("fake retains summary access and reports unimplemented operations unavailable", async () => {
  const h = makeHarness(new FakeForgeDriver({ pullRequests: [cleanSummary] }), "fake");
  h.send(1, "initialize", { protocol: 1, driver: "fake" });
  await tick();
  h.send(2, "pr.get", key);
  h.send(3, "pr.detail", key);
  h.send(4, "forge.providers", {});
  await tick();
  assert.deepEqual(h.responses.find((item) => item.id === 2)?.result, cleanSummary);
  assert.deepEqual(h.responses.find((item) => item.id === 3)?.error, fixed("unavailable", "Forge driver unavailable"));
  assert.deepEqual(h.responses.find((item) => item.id === 4)?.error, fixed("unavailable", "Forge driver unavailable"));
  await h.server.close();
});

test("wire rejects malformed detail and provider results and does not forward their contents", async () => {
  let result: unknown = { ...detail, summary: { ...cleanSummary, repository: "wrong/repo" } };
  let statuses: unknown = [{ ...status, extra: "untrusted-result-canary" }];
  let calls = 0;
  const h = makeHarness({
    getPullRequest: async () => cleanSummary,
    getPullRequestDetail: async () => { calls += 1; return result as PullRequestDetail; },
    getProviderStatus: async () => statuses as ForgeProviderStatus[],
  });
  h.send(1, "initialize", { protocol: 1, driver: "real" });
  await tick();
  h.send(2, "pr.detail", { ...key, credential });
  h.send(3, "forge.providers", {});
  await tick();
  result = { ...detail, checks: [{ name: "test", status: "success", description: null, url: null, extra: "untrusted-result-canary" }] };
  statuses = [{ ...status, auth: { ...status.auth, detail: undefined } }];
  h.send(4, "pr.detail", { ...key, credential });
  h.send(5, "forge.providers", {});
  h.send(6, "pr.detail", { ...key, credential, extra: "untrusted-input-canary" });
  h.send(7, "forge.providers", { credential: null });
  await tick();
  for (const id of [2, 3, 4, 5]) assert.deepEqual(h.responses.find((item) => item.id === id)?.error, fixed("transport", "Forge request failed"));
  for (const id of [6, 7]) assert.deepEqual(h.responses.find((item) => item.id === id)?.error, fixed("bad_request", "Invalid request"));
  assert.equal(calls, 2);
  assert.doesNotMatch(JSON.stringify([h.responses, h.diagnostics]), /untrusted-(result|input)-canary/);
  await h.server.close();
});

test("credential kinds and helper-held GitLab identities are closed and value-free", () => {
  const bitbucket = { ...credential, provider: "bitbucket", account: "user@example.test", secretKind: "accessToken" };
  assert.equal(parseCredential(bitbucket).secretKind, "accessToken");
  assert.equal(parseCredential({ ...bitbucket, secretKind: "apiToken" }).secretKind, "apiToken");
  for (const bad of [{ ...bitbucket, secretKind: "other" }, { ...bitbucket, secretKind: undefined },
    { ...credential, secretKind: "apiToken" }]) assert.throws(() => parseCredential(bad), { code: "bad_request" });
  const cli = { provider: "gitlab", origin: "https://example.test", account: "alice", source: "glab-cli",
    sourceFingerprint: `glab-cli:${"a".repeat(64)}` };
  const parsed = parseCredential(cli);
  assert.equal(parsed.source, "glab-cli");
  assert.doesNotMatch(JSON.stringify(parsed), /value/);
  for (const bad of [{ ...cli, value: "canary" }, { ...cli, source: "other" },
    { ...cli, provider: "github" }, { ...cli, account: null }, { ...cli, sourceFingerprint: "glab-cli:bad" }]) {
    assert.throws(() => parseCredential(bad), { code: "bad_request" });
  }
});

test("v1 initialization forwards settings, remains closed, and rejects duplicate initialization", async () => {
  const calls: unknown[][] = [], replies: Array<Record<string, unknown>> = [];
  const server = createServer({
    makeDriver: (...args) => { calls.push(args); return { getPullRequest: async () => cleanSummary }; },
    write: (line, done) => { replies.push(JSON.parse(line)); done(); }, diagnostic: () => {}, exit: () => {},
  });
  const send = (id: number, driver: string, settings: unknown) => server.handleLine(JSON.stringify({ id, method: "initialize", params: { protocol: 1, driver, settings } }));
  send(1, "fake", {}); await tick();
  assert.deepEqual(replies[0]?.error, fixed("bad_request", "Invalid request"));
  send(2, "v1", { sourceControlHosts: {} }); await tick();
  assert.deepEqual(calls, [["v1", undefined, { sourceControlHosts: {} }]]);
  send(3, "v1", {}); await tick();
  assert.deepEqual(replies.find((x) => x.id === 3)?.error, fixed("bad_request", "Invalid request"));
  await server.close();
});

test("shutdown waits for disposal once and hides disposal errors", async () => {
  let release: (() => void) | undefined, called = 0;
  const h = makeHarness({ getPullRequest: async () => cleanSummary,
    dispose: () => { called++; return new Promise<void>((resolve) => { release = resolve; }); } });
  h.send(1, "initialize", { protocol: 1, driver: "real" }); await tick();
  h.send(2, "shutdown", {}); await tick();
  assert.equal(called, 1); assert.deepEqual(h.exits, []); assert.equal(h.responses.some((x) => x.id === 2), false);
  assert.ok(release); release(); await tick();
  assert.deepEqual(h.exits, [0]); assert.equal(called, 1);
  const bad = makeHarness({ getPullRequest: async () => cleanSummary, dispose: async () => { throw Error("CANARY-dispose"); } });
  bad.send(1, "initialize", { protocol: 1, driver: "real" }); await tick();
  await bad.server.close(); assert.doesNotMatch(JSON.stringify([bad.responses, bad.diagnostics]), /CANARY-dispose/);
});

test("CLI identity operation returns only closed metadata and is cancellable", async () => {
  const origin = "https://example.test", fp = `glab-cli:${"a".repeat(64)}`;
  let result: any = { provider: "gitlab", origin, account: "alice", sourceFingerprint: fp };
  const h = makeHarness({ getPullRequest: async () => cleanSummary, resolveGitLabCliCredential: async () => result });
  h.send(1, "initialize", { protocol: 1, driver: "real" }); await tick();
  h.send(2, "credential.gitlab_cli", { cwd: "/repo", origin, account: null }); await tick();
  assert.deepEqual(h.responses.find((x) => x.id === 2)?.result, result);
  result = { ...result, value: "CANARY-cli" };
  h.send(3, "credential.gitlab_cli", { cwd: "/repo", origin, account: null });
  h.send(4, "credential.gitlab_cli", { cwd: "/repo", origin, account: null, extra: true }); await tick();
  assert.deepEqual(h.responses.find((x) => x.id === 3)?.error, fixed("transport", "Forge request failed"));
  assert.deepEqual(h.responses.find((x) => x.id === 4)?.error, fixed("bad_request", "Invalid request"));
  assert.doesNotMatch(JSON.stringify(h.responses), /CANARY-cli/);
  await h.server.close();
  let aborted = false;
  const pending = makeHarness({ getPullRequest: async () => cleanSummary,
    resolveGitLabCliCredential: (_input, signal) => new Promise((_resolve, reject) => {
      signal.addEventListener("abort", () => { aborted = true; reject(new ForgeError("cancelled")); });
    }) });
  pending.send(1, "initialize", { protocol: 1, driver: "real" }); await tick();
  pending.send(2, "credential.gitlab_cli", { cwd: "/repo", origin, account: null });
  pending.send(3, "cancel", { targetId: 2 }); await tick();
  assert.equal(aborted, true);
  assert.deepEqual(pending.responses.find((x) => x.id === 2)?.error, fixed("cancelled", "Forge request cancelled"));
  await pending.server.close();
});

test("every provider response is checked against helper-held glab tokens", async () => {
  let token = "CLI-SECRET-CANARY";
  let title = token;
  const h = makeHarness({
    getPullRequest: async () => ({ ...cleanSummary, title }),
    resolveGitLabCliCredential: async ({ origin }) => {
      rememberGitLabCliToken(new URL(origin).host, token);
      return { provider: "gitlab", origin, account: "alice", sourceFingerprint: `glab-cli:${"f".repeat(64)}` };
    },
  });
  h.send(1, "initialize", { protocol: 1, driver: "real" }); await tick();
  h.send(2, "credential.gitlab_cli", { cwd: "/repo", origin: "https://example.test", account: null }); await tick();
  assert.ok(h.responses.find((x) => x.id === 2)?.result);
  h.send(3, "pr.get", { ...key, credential }); await tick();
  assert.deepEqual(h.responses.find((x) => x.id === 3)?.error, fixed("transport", "Forge request failed"));
  token = "CLI-ROTATED-CANARY";
  h.send(4, "credential.gitlab_cli", { cwd: "/repo", origin: "https://example.test", account: null }); await tick();
  h.send(5, "pr.get", { ...key, credential }); await tick();
  assert.ok(h.responses.find((x) => x.id === 5)?.result);
  title = token;
  h.send(6, "pr.get", { ...key, credential }); await tick();
  assert.deepEqual(h.responses.find((x) => x.id === 6)?.error, fixed("transport", "Forge request failed"));
  assert.doesNotMatch(JSON.stringify([h.responses, h.diagnostics]), /CLI-ROTATED-CANARY/);
  await h.server.close();
});

test("shutdown bounds disposal and fatal output failure starts disposal", async () => {
  let called = 0; const exits: number[] = [];
  const server = createServer({
    makeDriver: () => ({ getPullRequest: async () => cleanSummary, dispose: () => { called++; return new Promise<void>(() => {}); } }),
    write: (_line, done) => done(), diagnostic: () => {}, exit: (code) => exits.push(code), shutdownGraceMs: 20,
  });
  server.handleLine(JSON.stringify({ id: 1, method: "initialize", params: { protocol: 1, driver: "real" } })); await tick();
  await server.close(); assert.equal(called, 1); assert.equal(exits.length, 1);
  let fatalDispose = 0;
  const fatal = createServer({ makeDriver: () => ({ getPullRequest: async () => cleanSummary, dispose: async () => { fatalDispose++; } }),
    write: (line, done) => done(JSON.parse(line).id === 2 ? new Error("CANARY") : undefined), diagnostic: () => {}, exit: () => {} });
  fatal.handleLine(JSON.stringify({ id: 1, method: "initialize", params: { protocol: 1, driver: "real" } })); await tick();
  fatal.handleLine(JSON.stringify({ id: 2, method: "pr.get", params: key })); await tick();
  assert.equal(fatalDispose, 1);
});

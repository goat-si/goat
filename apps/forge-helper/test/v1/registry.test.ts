import { test } from "node:test";
import assert from "node:assert/strict";
import { builtInSourceControlDefinitions } from "@goat/source-control-definitions/registry";
import { createV1Driver, parseV1Settings } from "../../src/drivers/registry.ts";
import { ForgeError } from "../../src/protocol.ts";
import type { ProviderAdapter, ProviderAdapterFactory } from "../../src/drivers/types.ts";
import type { ProviderRuntime } from "../../src/drivers/runtime.ts";

const kinds = builtInSourceControlDefinitions.definitions.map((d) => d.kind);
const signal = new AbortController().signal;
const key = { cwd: "/", host: "example.test", repository: "a/b", number: 1 };
const credential = (provider: string) => ({ provider, origin: "https://example.test", account: null, sourceFingerprint: "synthetic", value: "synthetic-secret" });
const status = (kind: string) => ({ kind, label: kind, status: "available" as const, version: null, installHint: "Install", detail: null, auth: { status: "unknown" as const, account: null, host: null, detail: null } });
const errorCode = (code: string) => (error: unknown) => error instanceof ForgeError && error.code === code;

test("registry constructs providers independently, routes only the admitted provider and isolates status failures", async () => {
  const created: string[] = [], seen: string[] = [], statusCredentials: Array<[string, string | undefined]> = [];
  let disposed = 0;
  const runtime = { dispose: async () => { disposed++; } } as unknown as ProviderRuntime;
  const factories: Record<string, ProviderAdapterFactory> = {};
  for (const kind of kinds) factories[kind] = async (actual) => {
    assert.equal(actual, runtime); created.push(kind);
    if (kind === "forgejo") throw new Error("synthetic-construction-secret");
    return {
      kind,
      status: async (request) => { statusCredentials.push([kind, request.credential?.provider]); if (kind === "gitlab") throw new Error("synthetic-status-secret"); return status(kind); },
      getPullRequest: async (_key, snapshot) => { seen.push(`get:${snapshot.provider}`); return { title: kind } as never; },
      getPullRequestDetail: async (_key, snapshot) => { seen.push(`detail:${snapshot.provider}`); return { body: kind } as never; },
    } satisfies ProviderAdapter;
  };
  const driver = createV1Driver(parseV1Settings(undefined), { runtime, factories });
  assert.deepEqual(created, []);
  const [statuses] = await Promise.all([driver.getProviderStatus!({ credential: credential("github") }, signal), driver.getPullRequest(key, signal, { credential: credential("bitbucket") })]);
  assert.deepEqual([...created].sort(), [...kinds].sort());
  assert.deepEqual(statuses.map((s) => s.kind), kinds);
  assert.equal(statuses.find((s) => s.kind === "forgejo")?.status, "missing");
  assert.equal(statuses.find((s) => s.kind === "gitlab")?.status, "missing");
  assert.ok(!JSON.stringify(statuses).includes("synthetic"));
  assert.deepEqual(statusCredentials.filter(([, provider]) => provider !== undefined), [["github", "github"]]);
  assert.equal((await driver.getPullRequestDetail!(key, signal, { credential: credential("gitcafe") })).body, "gitcafe");
  assert.deepEqual(seen, ["get:bitbucket", "detail:gitcafe"]);
  await assert.rejects(driver.getPullRequest(key, signal, {}), errorCode("unavailable"));
  await assert.rejects(driver.getPullRequestDetail!(key, signal, { credential: credential("other") }), errorCode("unavailable"));
  await assert.rejects(driver.getPullRequest(key, signal, { credential: credential("forgejo") }), errorCode("unavailable"));
  await driver.dispose(); await driver.dispose(); assert.equal(disposed, 1);
});

test("cancelled status requests are not converted to missing providers", async () => {
  const controller = new AbortController(); controller.abort();
  const driver = createV1Driver(parseV1Settings(undefined));
  try { await assert.rejects(driver.getProviderStatus!({}, controller.signal), errorCode("cancelled")); }
  finally { await driver.dispose(); }
});

test("assigned and mentions list involvement is GitHub only", async () => {
  const runtime = { dispose: async () => {} } as unknown as ProviderRuntime;
  const driver = createV1Driver(parseV1Settings(undefined), { runtime, factories: {} });
  try {
    for (const involvement of ["assigned", "mentions"] as const) {
      await assert.rejects(driver.listPullRequests!({ cwd: "/repo", host: "example.test", repository: "a/b", scopeId: "scope", state: "all", involvement, limit: 20 }, signal, { credential: credential("gitlab") }), errorCode("unavailable"));
    }
  } finally { await driver.dispose(); }
});

test("settings admit only nonsecret provider fields and explicit trusted destinations", () => {
  const seed = { sourceControlHosts: { github: { hosts: { "github.example": { account: "alice", enabled: false } } }, bitbucket: { email: "alice@example.test" } }, trustedHosts: { bitbucket: ["api.example.test:8443"] } };
  const settings = parseV1Settings(seed);
  assert.deepEqual(settings.sourceControlHosts, seed.sourceControlHosts);
  assert.deepEqual(settings.trustedHosts, seed.trustedHosts);
  for (const invalid of [
    { sourceControlHosts: null }, { trustedHosts: null },
    { token: "synthetic-secret" }, { sourceControlHosts: { github: { tokens: { "github.com": "synthetic-secret" } } } },
    { sourceControlHosts: { bitbucket: { accessToken: "synthetic-secret" } } },
    { sourceControlHosts: { gitcafe: { token: "synthetic-secret" } } },
    { sourceControlHosts: { github: { hosts: { "github.com": { password: "synthetic-secret" } } } } },
    { sourceControlHosts: { github: { hosts: { "github.com": { enabled: "true" } } } } },
    { trustedHosts: { bitbucket: ["https://user:synthetic-secret@example.test"] } },
    { trustedHosts: { unknown: ["example.test"] } },
    { sourceControlHosts: { unknown: {} } },
  ]) {
    assert.throws(() => parseV1Settings(invalid), (error: unknown) => errorCode("bad_request")(error) && !String(error).includes("synthetic"));
  }
});

test("GitLab CLI identity is forwarded only to its adapter and remains value-free", async () => {
  const runtime = { dispose: async () => {} } as unknown as ProviderRuntime;
  const input = { cwd: "/tmp", origin: "https://gitlab.example", account: "alice" };
  const identity = { provider: "gitlab" as const, origin: input.origin, account: "alice", sourceFingerprint: "glab-cli:abc" };
  let calls = 0;
  const factories: Record<string, ProviderAdapterFactory> = Object.fromEntries(kinds.map((kind) => [kind, async () => ({
    kind, status: async () => status(kind), getPullRequest: async () => { throw new Error(); }, getPullRequestDetail: async () => { throw new Error(); },
    ...(kind === "gitlab" ? { resolveGitLabCliCredential: async (received: typeof input, actual: AbortSignal) => {
      calls++; assert.deepEqual(received, input); assert.equal(actual, signal); return identity;
    } } : {}),
  })]));
  const driver = createV1Driver(parseV1Settings(undefined), { runtime, factories });
  try {
    assert.deepEqual(await driver.resolveGitLabCliCredential!(input, signal), identity);
    assert.equal(calls, 1);
    const aborted = new AbortController(); aborted.abort();
    await assert.rejects(driver.resolveGitLabCliCredential!(input, aborted.signal), errorCode("cancelled"));
    assert.equal(calls, 1);
  } finally { await driver.dispose(); }
});

const bounded = async <T>(promise: Promise<T>): Promise<T> => {
  let timer: ReturnType<typeof setTimeout> | undefined;
  try {
    return await Promise.race([promise, new Promise<never>((_, reject) => { timer = setTimeout(() => reject(new Error("operation stalled behind construction")), 1000); })]);
  } finally { if (timer) clearTimeout(timer); }
};

test("blocked GitLab construction cannot pin a cancelled request or an unrelated GitHub read", async () => {
  let started!: () => void; let release!: () => void;
  const entered = new Promise<void>((resolve) => { started = resolve; });
  const blocked = new Promise<void>((resolve) => { release = resolve; });
  const created: string[] = [];
  const runtime = { dispose: async () => {} } as unknown as ProviderRuntime;
  const factories: Record<string, ProviderAdapterFactory> = Object.fromEntries(kinds.map((kind) => [kind, async () => {
    created.push(kind);
    if (kind === "gitlab") { started(); await blocked; }
    return { kind, status: async () => status(kind), getPullRequest: async () => ({ title: kind } as never), getPullRequestDetail: async () => ({ body: kind } as never) };
  }]));
  const driver = createV1Driver(parseV1Settings(undefined), { runtime, factories });
  const controller = new AbortController();
  const cancelled = driver.getPullRequest(key, controller.signal, { credential: credential("gitlab") });
  const stillWaiting = driver.getPullRequest(key, signal, { credential: credential("gitlab") });
  try {
    await bounded(entered);
    const githubAbort = new AbortController();
    const cancelledGithub = driver.getPullRequest(key, githubAbort.signal, { credential: credential("github") });
    githubAbort.abort(); controller.abort();
    await bounded(Promise.all([
      assert.rejects(cancelled, errorCode("cancelled")),
      assert.rejects(cancelledGithub, errorCode("cancelled")),
    ]));
    const [one, two] = await bounded(Promise.all([
      driver.getPullRequest(key, signal, { credential: credential("github") }),
      driver.getPullRequest(key, signal, { credential: credential("github") }),
    ]));
    assert.equal(one.title, "github"); assert.equal(two.title, "github");
    assert.deepEqual(created.sort(), ["github", "gitlab"]);
    release();
    assert.equal((await bounded(stillWaiting)).title, "gitlab");
  } finally { release(); await driver.dispose(); }
});

test("failed provider construction can be retried without rebuilding successful providers", async () => {
  const runtime = { dispose: async () => {} } as unknown as ProviderRuntime;
  let attempts = 0;
  const factories: Record<string, ProviderAdapterFactory> = { github: async () => {
    if (++attempts === 1) throw new Error("synthetic construction failure");
    return { kind: "github", status: async () => status("github"), getPullRequest: async () => ({ title: "github" } as never), getPullRequestDetail: async () => ({ body: "github" } as never) };
  } };
  const driver = createV1Driver(parseV1Settings(undefined), { runtime, factories });
  try {
    await assert.rejects(driver.getPullRequest(key, signal, { credential: credential("github") }), errorCode("unavailable"));
    assert.equal((await driver.getPullRequest(key, signal, { credential: credential("github") })).title, "github");
    assert.equal((await driver.getPullRequest(key, signal, { credential: credential("github") })).title, "github");
    assert.equal(attempts, 2);
  } finally { await driver.dispose(); }
});


test("provider status starts all constructors independently and can be cancelled while one is blocked", async () => {
  let release!: () => void; let othersReady!: () => void;
  const blocked = new Promise<void>((resolve) => { release = resolve; });
  const ready = new Promise<void>((resolve) => { othersReady = resolve; });
  const seen = new Set<string>();
  const runtime = { dispose: async () => {} } as unknown as ProviderRuntime;
  const factories: Record<string, ProviderAdapterFactory> = Object.fromEntries(kinds.map((kind) => [kind, async () => {
    seen.add(kind);
    if (seen.size === kinds.length) othersReady();
    if (kind === "gitlab") await blocked;
    return { kind, status: async () => status(kind), getPullRequest: async () => ({ title: kind } as never), getPullRequestDetail: async () => ({ body: kind } as never) };
  }]));
  const driver = createV1Driver(parseV1Settings(undefined), { runtime, factories });
  const controller = new AbortController();
  const waiting = driver.getProviderStatus!({}, controller.signal);
  try {
    await bounded(ready);
    controller.abort();
    await bounded(assert.rejects(waiting, errorCode("cancelled")));
    assert.equal(seen.size, 7);
  } finally { release(); await driver.dispose(); }
});

test("generation disposal aborts a shared in-progress GitLab construction probe", async () => {
  let started!: () => void, release!: () => void;
  const ready = new Promise<void>((resolve) => { started = resolve; });
  const blocked = new Promise<void>((resolve) => { release = resolve; });
  let generation: AbortSignal | undefined;
  let disposed = 0;
  const runtime = { dispose: async () => { disposed++; } } as unknown as ProviderRuntime;
  const factories: Record<string, ProviderAdapterFactory> = {
    gitlab: async (_runtime: ProviderRuntime, constructionSignal?: AbortSignal) => {
      generation = constructionSignal;
      constructionSignal?.addEventListener("abort", release, { once: true });
      started(); await blocked;
      if (constructionSignal?.aborted) throw new ForgeError("unavailable");
      return { kind: "gitlab", status: async () => status("gitlab"), getPullRequest: async () => ({ title: "gitlab" } as never), getPullRequestDetail: async () => ({ body: "gitlab" } as never) };
    },
  };
  const driver = createV1Driver(parseV1Settings(undefined), { runtime, factories });
  const controller = new AbortController();
  const cancelled = driver.getPullRequest(key, controller.signal, { credential: credential("gitlab") });
  const cancelledOutcome = cancelled.then(() => null, (error) => error);
  const waiting = driver.getPullRequest(key, signal, { credential: credential("gitlab") });
  const waitingOutcome = waiting.then(() => null, (error) => error);
  try {
    await ready;
    assert.ok(generation, "factory must receive the generation signal");
    controller.abort();
    assert.ok(errorCode("cancelled")(await cancelledOutcome));
    assert.equal(generation.aborted, false, "canceling one waiter must not abort shared construction");
    const disposing = driver.dispose();
    assert.equal(generation.aborted, true, "dispose must abort before awaiting the factory");
    await disposing;
    assert.ok(errorCode("unavailable")(await waitingOutcome));
    assert.equal(disposed, 1);
  } finally { controller.abort(); release(); await driver.dispose(); await cancelledOutcome; await waitingOutcome; }
});

test("v1 settings carry the host's credential context folder, absolute only", () => {
  const folder = process.platform === "win32" ? "C:\\goat\\data" : "/goat/data";
  const parsed = parseV1Settings({ credentialContext: folder }) as unknown as Record<string, unknown>;
  assert.equal(parsed.credentialContext, folder);
  assert.equal((parseV1Settings(undefined) as unknown as Record<string, unknown>).credentialContext, undefined);
  for (const bad of ["relative/data", "", 7, null]) {
    assert.throws(() => parseV1Settings({ credentialContext: bad }), errorCode("bad_request"));
  }
});

import assert from "node:assert/strict";
import { test } from "node:test";
import { HelperCredentialFence, MAX_PENDING, rememberGitLabCliToken, reserveGitLabCliTokenRead, type ForgeDriver } from "../src/protocol.ts";
import { createServer } from "../src/server.ts";

const host = "git.example.test";
const origin = `https://${host}`;
const key = { cwd: "/repo", host, repository: "team/repo", number: 7 };
const tokenA = "synthetic-token-alpha-canary";
const tokenB = "synthetic-token-bravo-canary";
const fingerprint = `glab-cli:${"a".repeat(64)}`;
const cli = { provider: "gitlab", origin, account: "alice", sourceFingerprint: fingerprint, source: "glab-cli" };
const github = { provider: "github", origin, account: "alice", sourceFingerprint: "github", value: "synthetic-other-credential" };

function fixture() {
  const responses: Array<any> = [];
  const diagnostics: string[] = [];
  let current = tokenA;
  let title = "normal";
  const pending: Array<() => void> = [];
  const driver: ForgeDriver = {
    resolveGitLabCliCredential: async () => {
      await Promise.resolve();
      rememberGitLabCliToken(host, current);
      return { provider: "gitlab", origin, account: "alice", sourceFingerprint: fingerprint };
    },
    getPullRequest: async (request, _signal, context) => {
      if (context.credential?.source === "glab-cli") {
        rememberGitLabCliToken(host, current);
        await new Promise<void>((resolve) => pending.push(resolve));
      }
      return { host: request.host, repository: request.repository, number: request.number, url: `${origin}/team/repo/pull/7`, state: "open", title: context.credential?.source === "glab-cli" ? "normal" : title,
        headBranch: "feature", baseBranch: "main", isDraft: false, updatedAt: null, syncedAt: "now" };
    },
  };
  const server = createServer({ makeDriver: () => driver,
    write: (line, done) => { responses.push(JSON.parse(line)); done(); },
    diagnostic: (line) => diagnostics.push(line), exit: () => {},
  });
  const send = (id: number, method: string, params: unknown) => server.handleLine(JSON.stringify({ id, method, params }));
  const wait = async (id: number) => {
    for (let attempt = 0; attempt < 1000; attempt++) {
      const response = responses.find((item) => item.id === id);
      if (response) return response;
      await new Promise<void>((resolve) => setImmediate(resolve));
    }
    assert.fail(`No response for ${id}`);
  };
  return { server, send, wait, responses, diagnostics, pending,
    setCurrent: (value: string) => { current = value; }, setTitle: (value: string) => { title = value; } };
}

test("CLI token rotations fence old values until all readers actually settle", async () => {
  const f = fixture();
  f.send(1, "initialize", { protocol: 1, driver: "real" }); await f.wait(1);
  f.send(2, "pr.get", { ...key, credential: cli });
  f.send(3, "pr.get", { ...key, credential: cli });
  assert.equal(f.pending.length, 2);
  f.setCurrent(tokenB);
  f.send(4, "credential.gitlab_cli", { cwd: key.cwd, origin, account: "alice" });
  assert.ok((await f.wait(4)).result);
  // A new request for the old identity must also hold A while the first readers do.
  f.send(11, "pr.get", { ...key, credential: cli });
  assert.equal(f.pending.length, 3);

  f.setTitle(tokenA); f.send(5, "pr.get", { ...key, credential: github });
  assert.deepEqual((await f.wait(5)).error, { code: "transport", message: "Forge request failed" });
  f.setTitle(tokenB); f.send(6, "pr.get", { ...key, credential: github });
  assert.equal((await f.wait(6)).error.code, "transport");

  // Cancellation and its response wait while the underlying operation still owns A.
  f.send(7, "cancel", { targetId: 2 });
  assert.equal(f.responses.some((r) => r.id === 2 || r.id === 7), false);
  f.pending[1]!(); await f.wait(3);
  f.setTitle(tokenA); f.send(8, "pr.get", { ...key, credential: github });
  assert.equal((await f.wait(8)).error.code, "transport");
  f.pending[0]!();
  assert.equal((await f.wait(2)).error.code, "cancelled"); await f.wait(7);
  await new Promise<void>((resolve) => setImmediate(resolve));
  f.send(9, "pr.get", { ...key, credential: github });
  assert.equal((await f.wait(9)).error.code, "transport");
  f.pending[2]!(); await f.wait(11);
  f.send(12, "pr.get", { ...key, credential: github });
  assert.equal((await f.wait(12)).result.title, tokenA);
  f.setTitle(tokenB); f.send(10, "pr.get", { ...key, credential: github });
  assert.equal((await f.wait(10)).error.code, "transport");

  // Repeated rotations on the same host retain only the current value after work settles.
  let previous = tokenB;
  for (let i = 0; i < 80; i++) {
    const next = `synthetic-rotated-token-${i}-unique`;
    f.setCurrent(next);
    f.send(100 + i * 2, "credential.gitlab_cli", { cwd: key.cwd, origin, account: "alice" });
    assert.ok((await f.wait(100 + i * 2)).result);
    f.setTitle(previous); f.send(101 + i * 2, "pr.get", { ...key, credential: github });
    assert.equal((await f.wait(101 + i * 2)).result.title, previous);
    previous = next;
  }
  f.setTitle(previous); f.send(300, "pr.get", { ...key, credential: github });
  assert.equal((await f.wait(300)).error.code, "transport");
  assert.doesNotMatch(JSON.stringify([f.responses.filter((r) => r.error), f.diagnostics]), /synthetic-token|synthetic-rotated/);
  await f.server.close();
});


test("CLI reads reserve bounded capacity before acquiring new values", () => {
  const fence = new HelperCredentialFence();
  const releases: Array<() => void> = [];
  fence.run(() => {
    for (let i = 0; i < MAX_PENDING * 4; i++) {
      const read = reserveGitLabCliTokenRead(host);
      read.remember(`synthetic-bounded-token-${i}-unique`);
      read.release();
    }
    assert.throws(() => reserveGitLabCliTokenRead(host), { code: "busy" });
    assert.throws(() => fence.retainCliForRequest(host), { code: "busy" });
  }, releases);
  assert.equal(fence.contains("synthetic-bounded-token-0-unique"), true);
  assert.equal(fence.contains(`synthetic-bounded-token-${MAX_PENDING * 4 - 1}-unique`), true);
  for (const release of releases) release();
  assert.equal(fence.contains("synthetic-bounded-token-0-unique"), false);
  assert.equal(fence.contains(`synthetic-bounded-token-${MAX_PENDING * 4 - 1}-unique`), true);
  const next: Array<() => void> = [];
  fence.run(() => {
    const read = reserveGitLabCliTokenRead(host);
    read.remember("synthetic-after-release"); read.release();
  }, next);
  for (const release of next) release();
  assert.equal(fence.contains(`synthetic-bounded-token-${MAX_PENDING * 4 - 1}-unique`), false);
  assert.equal(fence.contains("synthetic-after-release"), true);
  fence.clear();
  assert.equal(fence.contains("synthetic-after-release"), false);
});

test("concurrent first reads reserve the host limit before any token is read", () => {
  const fence = new HelperCredentialFence();
  const releases: Array<() => void> = [];
  fence.run(() => {
    const reads = Array.from({ length: MAX_PENDING }, (_, i) => reserveGitLabCliTokenRead(`host-${i}.example.test`));
    assert.throws(() => reserveGitLabCliTokenRead("overflow.example.test"), { code: "busy" });
    reads[0]!.release();
    const replacement = reserveGitLabCliTokenRead("replacement.example.test");
    replacement.remember("synthetic-replacement-token");
    replacement.release();
    for (const read of reads) read.release();
  }, releases);
  for (const release of releases) release();
  assert.equal(fence.contains("synthetic-replacement-token"), true);
  fence.clear();
});

test("an admitted CLI request fences the current token while waiting to reread it", async () => {
  let current = tokenA, title = "normal", release!: () => void;
  const gate = new Promise<void>((resolve) => { release = resolve; });
  const frames: any[] = [], waiters = new Map<number, (value: any) => void>();
  const server = createServer({ makeDriver: () => ({
    resolveGitLabCliCredential: async () => {
      rememberGitLabCliToken(host, current);
      return { provider: "gitlab", origin, account: "alice", sourceFingerprint: fingerprint };
    },
    getPullRequest: async (request, _signal, context) => {
      if (context.credential?.source === "glab-cli") { await gate; rememberGitLabCliToken(host, current); }
      return { host: request.host, repository: request.repository, number: request.number,
        url: `${origin}/team/repo/pull/7`, state: "open", title: context.credential?.source === "glab-cli" ? "normal" : title,
        headBranch: "feature", baseBranch: "main", isDraft: false, updatedAt: null, syncedAt: "now" };
    },
  }), write: (line, done) => { const frame = JSON.parse(line); frames.push(frame); waiters.get(frame.id)?.(frame); done(); },
  diagnostic: () => {}, exit: () => {} });
  const send = (id: number, method: string, params: unknown) => server.handleLine(JSON.stringify({ id, method, params }));
  const wait = (id: number): Promise<any> => {
    const found = frames.find((frame) => frame.id === id);
    return found ? Promise.resolve(found) : new Promise((resolve) => waiters.set(id, resolve));
  };
  try {
    send(1, "initialize", { protocol: 1, driver: "real" }); await wait(1);
    send(2, "credential.gitlab_cli", { cwd: key.cwd, origin, account: "alice" }); await wait(2);
    send(3, "pr.get", { ...key, credential: cli });
    current = tokenB;
    send(4, "credential.gitlab_cli", { cwd: key.cwd, origin, account: "alice" }); await wait(4);
    title = tokenA; send(5, "pr.get", { ...key, credential: github });
    assert.deepEqual((await wait(5)).error, { code: "transport", message: "Forge request failed" });
    release(); assert.ok((await wait(3)).result);
    send(6, "pr.get", { ...key, credential: github });
    assert.equal((await wait(6)).result.title, tokenA);
  } finally { release(); await server.close(); }
});

test("credentialFreeEnvironment preserves Windows mixed-case Path/SystemRoot without empty duplicates (child-env-missing-systemroot / env-path-vs-PATH-casing)", async () => {
  const { credentialFreeEnvironment } = await import("../src/drivers/gitlabRedirectProbe.ts");
  const inherited: NodeJS.ProcessEnv = {
    Path: "C:\\Windows\\System32;C:\\Tools",
    SystemRoot: "C:\\Windows",
    ComSpec: "C:\\Windows\\System32\\cmd.exe",
    Temp: "C:\\Users\\alice\\AppData\\Local\\Temp",
    UserProfile: "C:\\Users\\alice",
    GitLab_Token: "secret-mixed-case",
    SECRET_TOKEN: "must-blank",
  };
  const clean = credentialFreeEnvironment(true, inherited, "win32");
  // Must preserve values without leaving empty case-variant duplicates that clobber on Windows.
  assert.equal(clean["Path"], "C:\\Windows\\System32;C:\\Tools");
  assert.equal(clean["PATH"], undefined);
  assert.equal(clean["SystemRoot"], "C:\\Windows");
  assert.equal(clean["SYSTEMROOT"], undefined);
  assert.equal(clean["ComSpec"], "C:\\Windows\\System32\\cmd.exe");
  assert.equal(clean["Temp"], "C:\\Users\\alice\\AppData\\Local\\Temp");
  assert.equal(clean["UserProfile"], "C:\\Users\\alice");
  // Non-allowlisted and token variants must be blanked.
  assert.equal(clean["GitLab_Token"], "");
  assert.equal(clean["GITLAB_TOKEN"], "");
  assert.equal(clean["SECRET_TOKEN"], "");
});

test("resolveGitLabBinaryCandidates expands PATHEXT (.exe) and skips relative PATH entries on Windows", async () => {
  const { resolveGitLabBinaryCandidates } = await import("../src/drivers/gitlabRedirectProbe.ts");
  const candidates = resolveGitLabBinaryCandidates(
    "glab",
    { Path: ".;relative\\dir;\"C:\\Program Files\\glab\"", PATHEXT: ".EXE;.CMD" },
    "win32",
  );
  assert.deepEqual(candidates, [
    "C:\\Program Files\\glab\\glab.exe",
    "C:\\Program Files\\glab\\glab.EXE",
    "C:\\Program Files\\glab\\glab.cmd",
    "C:\\Program Files\\glab\\glab.CMD",
  ]);
});

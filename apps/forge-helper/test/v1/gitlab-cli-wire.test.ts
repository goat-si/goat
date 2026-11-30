import assert from "node:assert/strict";
import { execFileSync } from "node:child_process";
import { chmod, copyFile, mkdir, mkdtemp, readFile, rm, writeFile } from "node:fs/promises";
import { homedir } from "node:os";
import { join } from "node:path";
import { test } from "node:test";
import { makeGitLabAdapter } from "../../src/drivers/gitlab.ts";
import { makeProviderRuntime } from "../../src/drivers/runtime.ts";
import { createServer } from "../../src/server.ts";

const tick = () => new Promise<void>((resolve) => setImmediate(resolve));
test("CLI identity travels without its token and rotation refuses a wire read", async (t) => {
  const root = join(homedir(), ".cache", "goat2", "scratch", "forge"); await mkdir(root, { recursive: true });
  const dir = await mkdtemp(join(root, "gitlab-wire-"));
  t.after(async () => { await rm(dir, { recursive: true, force: true }); });
  const bin = join(dir, "fake-glab.mjs"), repo = join(dir, "repo");
  await copyFile(new URL("./fixtures/gitlab/fake-glab.mjs", import.meta.url), bin); await chmod(bin, 0o755); await mkdir(repo);
  execFileSync("git", ["init", "--quiet", repo]);
  execFileSync("git", ["-C", repo, "remote", "add", "origin", "https://git.example.test:8443/team/repo.git"]);
  const configure = (token: string) => writeFile(join(dir, "config.json"), JSON.stringify({ mode: "pass", cliToken: token }));
  await configure("synthetic-cli-canary");
  const runtime = makeProviderRuntime({ get: () => ({ sourceControlHosts: {} } as never) }); t.after(() => runtime.dispose());
  const adapter = await makeGitLabAdapter(runtime, { executable: bin });
  const responses: any[] = [];
  const server = createServer({ makeDriver: () => ({
    resolveGitLabCliCredential: adapter.resolveGitLabCliCredential,
    getPullRequest: (key, signal, context) => context.credential?.provider === "github"
      ? Promise.resolve({ host: key.host, repository: key.repository, number: key.number,
          url: `${originFor(key.host)}/pr/7`, state: "open", title: "synthetic-cli-canary", headBranch: "head", baseBranch: "main",
          isDraft: false, updatedAt: null, syncedAt: "now" })
      : adapter.getPullRequest(key, context.credential!, signal),
  }), write: (line, done) => { responses.push(JSON.parse(line)); done(); }, diagnostic: () => {}, exit: () => {} });
  const send = (id: number, method: string, params: unknown) => server.handleLine(JSON.stringify({ id, method, params }));
  const wait = async (id: number) => {
    const until = Date.now() + 20_000;
    while (!responses.some((x) => x.id === id)) { if (Date.now() > until) throw Error("response timeout"); await tick(); }
    return responses.find((x) => x.id === id);
  };
  send(1, "initialize", { protocol: 1, driver: "real" }); await wait(1);
  const origin = "https://git.example.test:8443";
  send(2, "credential.gitlab_cli", { cwd: repo, origin, account: null });
  const identity = (await wait(2)).result; assert.equal(identity.account, "alice");
  assert.doesNotMatch(JSON.stringify(identity), /synthetic-cli-canary|value/);
  const key = { cwd: repo, host: "git.example.test:8443", repository: "team/repo", number: 7 };
  send(6, "pr.get", { ...key, credential: { provider: "github", origin, account: "alice", sourceFingerprint: "github-identity", value: "other-synthetic" } });
  assert.equal((await wait(6)).error.code, "transport");
  const wireCredential = { ...identity, source: "glab-cli" };
  send(3, "pr.get", { ...key, credential: wireCredential }); assert.ok((await wait(3)).result);
  await configure("synthetic-rotated");
  const prior = (await readFile(join(dir, "calls.jsonl"), "utf8")).split("\n").filter((line) => line.includes('"api"')).length;
  send(4, "pr.get", { ...key, credential: wireCredential });
  assert.equal((await wait(4)).error.code, "unavailable");
  const after = (await readFile(join(dir, "calls.jsonl"), "utf8")).split("\n").filter((line) => line.includes('"api"')).length;
  assert.equal(after, prior);
  send(5, "credential.gitlab_cli", { cwd: repo, origin, account: "alice" });
  assert.notEqual((await wait(5)).result.sourceFingerprint, identity.sourceFingerprint);
  assert.doesNotMatch(JSON.stringify(responses), /synthetic-cli-canary|synthetic-rotated/);
  await server.close();
});

function originFor(host: string): string { return `https://${host}`; }

test("missing glab refuses the helper-held identity", async (t) => {
  const runtime = makeProviderRuntime({ get: () => ({ sourceControlHosts: {} } as never) }); t.after(() => runtime.dispose());
  const adapter = await makeGitLabAdapter(runtime, { executable: "/no/such/glab" });
  await assert.rejects(adapter.resolveGitLabCliCredential({ cwd: "/", origin: "https://example.test", account: null }, new AbortController().signal), { code: "unavailable" });
});

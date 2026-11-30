import assert from "node:assert/strict";
import { execFileSync } from "node:child_process";
import { chmod, copyFile, mkdir, mkdtemp, rm, writeFile } from "node:fs/promises";
import { homedir } from "node:os";
import { join } from "node:path";
import { test } from "node:test";
import { makeGitLabAdapter } from "../../src/drivers/gitlab.ts";
import { makeProviderRuntime } from "../../src/drivers/runtime.ts";
import { createServer } from "../../src/server.ts";

test("real GitLab adapter keeps a rotated CLI token fenced until the wire operation settles", async (t) => {
  const root = join(homedir(), ".cache", "goat2", "scratch", "forge");
  await mkdir(root, { recursive: true });
  const dir = await mkdtemp(join(root, "gitlab-rotation-"));
  t.after(async () => { await rm(dir, { recursive: true, force: true }); });
  const bin = join(dir, "fake-glab.mjs"), repo = join(dir, "repo");
  await copyFile(new URL("./fixtures/gitlab/fake-glab.mjs", import.meta.url), bin);
  await chmod(bin, 0o755); await mkdir(repo);
  execFileSync("git", ["init", "--quiet", repo]);
  execFileSync("git", ["-C", repo, "remote", "add", "origin", "https://git.example.test:8443/team/repo.git"]);
  const tokenA = "synthetic-cli-rotation-alpha", tokenB = "synthetic-cli-rotation-bravo";
  const configure = (cliToken: string) => writeFile(join(dir, "config.json"), JSON.stringify({ mode: "pass", cliToken }));
  await configure(tokenA);
  const runtime = makeProviderRuntime({ get: () => ({ sourceControlHosts: {} } as never) });
  t.after(() => runtime.dispose());
  const adapter = await makeGitLabAdapter(runtime, { executable: bin });
  const lines: any[] = [], waiters = new Map<number, (value: any) => void>();
  const diagnostics: string[] = [];
  let title = "normal", release!: () => void, ready!: () => void;
  const gate = new Promise<void>((resolve) => { release = resolve; });
  const started = new Promise<void>((resolve) => { ready = resolve; });
  t.after(() => release());
  const server = createServer({ makeDriver: () => ({
    resolveGitLabCliCredential: adapter.resolveGitLabCliCredential,
    getPullRequest: async (key, signal, context) => {
      if (context.credential?.source === "glab-cli") {
        const result = await adapter.getPullRequest(key, context.credential, signal);
        ready(); await gate;
        return result;
      }
      return { host: key.host, repository: key.repository, number: key.number,
        url: "https://git.example.test:8443/team/repo/pull/7", state: "open", title,
        headBranch: "head", baseBranch: "main", isDraft: false, updatedAt: null, syncedAt: "now" };
    },
  }), write: (line, done) => { const frame = JSON.parse(line); lines.push(frame); waiters.get(frame.id)?.(frame); done(); },
  diagnostic: (line) => diagnostics.push(line), exit: () => {} });
  const send = (id: number, method: string, params: unknown) => server.handleLine(JSON.stringify({ id, method, params }));
  const wait = (id: number): Promise<any> => {
    const found = lines.find((line) => line.id === id);
    return found ? Promise.resolve(found) : new Promise((resolve) => waiters.set(id, resolve));
  };
  const origin = "https://git.example.test:8443";
  const key = { cwd: repo, host: "git.example.test:8443", repository: "team/repo", number: 7 };
  const github = { provider: "github", origin, account: "alice", sourceFingerprint: "github", value: "synthetic-other-credential" };
  send(1, "initialize", { protocol: 1, driver: "real" }); await wait(1);
  send(2, "credential.gitlab_cli", { cwd: repo, origin, account: "alice" });
  const identity = (await wait(2)).result; assert.ok(identity);
  send(3, "pr.get", { ...key, credential: { ...identity, source: "glab-cli" } });
  await started;
  await configure(tokenB);
  send(4, "credential.gitlab_cli", { cwd: repo, origin, account: "alice" });
  assert.notEqual((await wait(4)).result.sourceFingerprint, identity.sourceFingerprint);
  title = tokenA; send(5, "pr.get", { ...key, credential: github });
  assert.equal((await wait(5)).error?.code, "transport");
  title = tokenB; send(6, "pr.get", { ...key, credential: github });
  assert.equal((await wait(6)).error?.code, "transport");
  release(); assert.ok((await wait(3)).result);
  title = tokenA; send(7, "pr.get", { ...key, credential: github });
  assert.equal((await wait(7)).result?.title, tokenA);
  assert.doesNotMatch(JSON.stringify([lines.filter((line) => line.error), diagnostics]), /synthetic-cli-rotation/);
  await server.close();
});

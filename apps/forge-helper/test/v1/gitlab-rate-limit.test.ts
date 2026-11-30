import assert from "node:assert/strict";
import { execFileSync } from "node:child_process";
import { chmod, mkdir, mkdtemp, readFile, rm, writeFile } from "node:fs/promises";
import { homedir } from "node:os";
import { join } from "node:path";
import { test } from "node:test";
import { makeGitLabAdapter } from "../../src/drivers/gitlab.ts";
import { makeProviderRuntime } from "../../src/drivers/runtime.ts";
import { createServer } from "../../src/server.ts";

test("GitLab glab rate limits become fixed typed wire errors", async (t) => {
  const root = join(homedir(), ".cache", "goat2", "scratch", "forge");
  await mkdir(root, { recursive: true });
  const dir = await mkdtemp(join(root, "gitlab-rate-limit-"));
  t.after(async () => { await rm(dir, { recursive: true, force: true }); });
  const bin = join(dir, "fake-glab.mjs"), repo = join(dir, "repo");
  const source = await readFile(new URL("./fixtures/gitlab/fake-glab.mjs", import.meta.url), "utf8");
  const marker = 'if (config.expired) { console.error("invalid_grant: synthetic provider output"); process.exitCode = 1; }';
  assert.ok(source.includes(marker));
  await writeFile(bin, source.replace(marker, `if (config.limited && (args[1].includes("merge_requests/") || (config.limited === "all" && args[1] === "user"))) { console.error("HTTP 429 too many requests synthetic-provider-canary"); process.exitCode = 1; } else ${marker}`));
  await chmod(bin, 0o755); await mkdir(repo);
  execFileSync("git", ["init", "--quiet", repo]);
  execFileSync("git", ["-C", repo, "remote", "add", "origin", "https://git.example.test:8443/team/repo.git"]);
  await writeFile(join(dir, "config.json"), JSON.stringify({ mode: "pass", limited: true }));
  const runtime = makeProviderRuntime({ get: () => ({ sourceControlHosts: {} } as never) });
  t.after(() => runtime.dispose());
  const adapter = await makeGitLabAdapter(runtime, { executable: bin });
  const lines: any[] = [], diagnostics: string[] = [];
  const waiters = new Map<number, (value: any) => void>();
  const server = createServer({ makeDriver: () => ({ getPullRequest: (key, signal, context) => adapter.getPullRequest(key, context.credential!, signal),
    getPullRequestDetail: (key, signal, context) => adapter.getPullRequestDetail(key, context.credential!, signal),
    getProviderStatus: async (context, signal) => [await adapter.status(context, signal)],
    resolveGitLabCliCredential: adapter.resolveGitLabCliCredential }),
    write: (line, done) => { const frame = JSON.parse(line); lines.push(frame); waiters.get(frame.id)?.(frame); done(); }, diagnostic: (line) => diagnostics.push(line), exit: () => {} });
  const send = (id: number, method: string, params: unknown) => server.handleLine(JSON.stringify({ id, method, params }));
  const wait = (id: number): Promise<any> => {
    const found = lines.find((line) => line.id === id);
    return found ? Promise.resolve(found) : new Promise((resolve) => waiters.set(id, resolve));
  };
  send(1, "initialize", { protocol: 1, driver: "real" }); await wait(1);
  const params = { cwd: repo, host: "git.example.test:8443", repository: "team/repo", number: 7,
    credential: { provider: "gitlab", origin: "https://git.example.test:8443", account: "alice", sourceFingerprint: "configured", value: "synthetic-credential-canary" } };
  for (const [id, method] of [[2, "pr.get"], [3, "pr.detail"]] as const) {
    send(id, method, params);
    assert.deepEqual((await wait(id)).error, { code: "rate_limited", message: "Forge rate limit reached" });
  }
  await writeFile(join(dir, "config.json"), JSON.stringify({ mode: "pass", limited: "all" }));
  send(4, "forge.providers", { cwd: repo, credential: params.credential });
  assert.deepEqual((await wait(4)).error, { code: "rate_limited", message: "Forge rate limit reached" });
  await writeFile(join(dir, "config.json"), JSON.stringify({ mode: "pass", limited: "all", cliToken: "synthetic-cli-token" }));
  send(5, "credential.gitlab_cli", { cwd: repo, origin: params.credential.origin, account: "alice" });
  assert.deepEqual((await wait(5)).error, { code: "rate_limited", message: "Forge rate limit reached" });
  assert.doesNotMatch(JSON.stringify([lines, diagnostics]), /synthetic-provider-canary|synthetic-credential-canary/);
  await server.close();
});

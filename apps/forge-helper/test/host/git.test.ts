import { test } from "node:test";
import assert from "node:assert/strict";
import { execFileSync } from "node:child_process";
import { mkdir, rm, writeFile, readFile } from "node:fs/promises";
import * as path from "node:path";
import * as Effect from "effect/Effect";
import { makeGit } from "../../src/host/git.ts";
import { makeProcess } from "../../src/host/process.ts";

const root = path.join(process.env.HOME!, ".cache/goat2/scratch/forge/host-git-test");
const gitCli = (...args: string[]) => {
  const env = { ...process.env }; delete env.GIT_DIR; delete env.GIT_WORK_TREE;
  return execFileSync("git", args, { stdio: "pipe", env }).toString().trim();
};
const run = Effect.runPromise;

test("Git reads, nested remotes, worktree-scoped writes, contention and switching", async () => {
  await rm(root, { recursive: true, force: true }); await mkdir(root, { recursive: true });
  const repo = path.join(root, "repo"), linked = path.join(root, "linked");
  try {
    await mkdir(repo);
    gitCli("-C", repo, "init", "-q", "-b", "main");
    await writeFile(path.join(repo, "hello"), "hello\n");
    gitCli("-C", repo, "add", "hello");
    gitCli("-C", repo, "-c", "user.name=Test", "-c", "user.email=test@example.test", "commit", "-qm", "initial");
    gitCli("-C", repo, "worktree", "add", "-qb", "linked-branch", linked);
    const base = makeProcess(); let active = 0, peak = 0;
    const instrumented = { run: (input: Parameters<typeof base.run>[0]) => {
      if (!input.args.includes("config") || !input.args.includes("testing.one") && !input.args.includes("testing.two")) return base.run(input);
      return Effect.suspend(() => { active++; peak = Math.max(peak, active); return Effect.sleep(75).pipe(Effect.andThen(base.run(input)), Effect.ensuring(Effect.sync(() => { active--; }))); });
    } };
    const git = makeGit(instrumented);
    const sha = await run(git.resolveCommit({ cwd: repo, revision: "HEAD" }));
    assert.match(sha.commitSha, /^[0-9a-f]{40,64}$/);
    assert.equal(await run(git.readConfigValue(repo, "testing.none")), null);
    await Promise.all([run(git.writeConfigValue({ cwd: repo, key: "testing.one", value: "one" })), run(git.writeConfigValue({ cwd: linked, key: "testing.two", value: "two" }))]);
    assert.equal(peak, 1); assert.equal(await run(git.readConfigValue(linked, "testing.one")), "one");
    const configLock = path.join(repo, ".git/config.lock");
    await writeFile(configLock, "");
    const pending = run(git.writeConfigValue({ cwd: linked, key: "testing.three", value: "three" }));
    await new Promise((resolve) => setTimeout(resolve, 130)); await rm(configLock);
    await pending; assert.equal(await run(git.readConfigValue(repo, "testing.three")), "three");
    const added = await run(git.ensureRemote({ cwd: repo, preferredName: "origin", url: "https://example.test/team/project.git" }));
    assert.equal(added, "origin");
    assert.equal(await run(git.ensureRemote({ cwd: linked, preferredName: "another", url: "git@example.test:team/project.git" })), "origin");
    const configBeforeReads = await readFile(path.join(repo, ".git/config"));
    const indexBeforeReads = await readFile(path.join(repo, ".git/index"));
    assert.equal(await run(git.resolvePrimaryRemoteName(repo)), "origin");
    const nested = await run(git.remotes(repo)); const remotes = await run(nested);
    assert.equal(remotes.remotes[0]?.url, "https://example.test/team/project.git");
    assert.deepEqual(await readFile(path.join(repo, ".git/config")), configBeforeReads);
    assert.deepEqual(await readFile(path.join(repo, ".git/index")), indexBeforeReads);
    await run(git.createBranch({ cwd: repo, branch: "feature", startPoint: "HEAD" }));
    assert.ok((await run(git.listLocalBranchNames(repo))).includes("feature"));
    assert.deepEqual(await run(git.switchRef({ cwd: repo, refName: "feature" })), { refName: "feature" });
    assert.equal(await run(git.ensureRemote({ cwd: repo, preferredName: "local", url: repo })), "local");
    await run(git.fetchRemoteTrackingBranch({ cwd: repo, remoteName: "local", remoteBranch: "main" }));
    await run(git.fetchRemoteBranch({ cwd: repo, remoteName: "local", remoteBranch: "main", localBranch: "fetched" }));
    await run(git.setBranchUpstream({ cwd: repo, branch: "fetched", remoteName: "local", remoteBranch: "main" }));
    assert.equal(await run(git.readConfigValue(repo, "branch.fetched.remote")), "local");
    assert.equal(await run(git.readConfigValue(repo, "branch.fetched.merge")), "refs/heads/main");
    assert.deepEqual(await run(git.switchRef({ cwd: repo, refName: "local/main" })), { refName: "fetched" });
    await run(git.createBranch({ cwd: repo, branch: "conflict", startPoint: "HEAD" }));
    gitCli("-C", repo, "update-ref", "refs/remotes/local/conflict", sha.commitSha);
    const conflict = await run(Effect.result(git.switchRef({ cwd: repo, refName: "local/conflict" })));
    assert.equal(conflict._tag, "Failure");
    assert.equal(gitCli("-C", repo, "branch", "--show-current"), "fetched");
    const failure = await run(Effect.result(git.ensureRemote({ cwd: repo, preferredName: "oops", url: "https://user:synthetic-password@example.test/path" })));
    assert.equal(failure._tag, "Failure"); assert.ok(!JSON.stringify(failure.failure).includes("synthetic-password"));
  } finally { await rm(root, { recursive: true, force: true }); }
});

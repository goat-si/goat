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

test("switchRef and setBranchUpstream tolerate CRLF git stdout/stderr (split-n-leaves-cr)", async () => {
  await rm(root, { recursive: true, force: true }); await mkdir(root, { recursive: true });
  const repo = path.join(root, "crlf-repo");
  try {
    await mkdir(path.join(repo, ".git"), { recursive: true });
    const calls: string[][] = [];
    const fakeProcess = {
      run: (input: { args: readonly string[] }) => {
        const gitArgs = input.args.slice(2);
        calls.push([...gitArgs]);
        if (gitArgs[0] === "rev-parse" && gitArgs[1] === "--git-common-dir") {
          return Effect.succeed({ exitCode: 0, stdout: ".git\r\n", stderr: "", stdoutTruncated: false, stderrTruncated: false });
        }
        if (gitArgs[0] === "show-ref" && gitArgs[3] === "refs/heads/origin/feature") {
          return Effect.succeed({ exitCode: 1, stdout: "", stderr: "", stdoutTruncated: false, stderrTruncated: false });
        }
        if (gitArgs[0] === "show-ref" && gitArgs[3] === "refs/remotes/origin/feature") {
          return Effect.succeed({ exitCode: 0, stdout: "", stderr: "", stdoutTruncated: false, stderrTruncated: false });
        }
        if (gitArgs[0] === "for-each-ref") {
          return Effect.succeed({ exitCode: 0, stdout: "my-local\trefs/remotes/origin/feature\r\n", stderr: "", stdoutTruncated: false, stderrTruncated: false });
        }
        if (gitArgs[0] === "show-ref" && gitArgs[3] === "refs/heads/origin/untracked") {
          return Effect.succeed({ exitCode: 1, stdout: "", stderr: "", stdoutTruncated: false, stderrTruncated: false });
        }
        if (gitArgs[0] === "show-ref" && gitArgs[3] === "refs/remotes/origin/untracked") {
          return Effect.succeed({ exitCode: 0, stdout: "", stderr: "", stdoutTruncated: false, stderrTruncated: false });
        }
        if (gitArgs[0] === "show-ref" && gitArgs[3] === "refs/heads/untracked") {
          return Effect.succeed({ exitCode: 1, stdout: "", stderr: "", stdoutTruncated: false, stderrTruncated: false });
        }
        if (gitArgs[0] === "remote") {
          return Effect.succeed({ exitCode: 0, stdout: "origin\r\n", stderr: "", stdoutTruncated: false, stderrTruncated: false });
        }
        if (gitArgs[0] === "rev-parse" && gitArgs[1] === "--verify") {
          return Effect.succeed({ exitCode: 0, stdout: "1111111111111111111111111111111111111111\r\n", stderr: "", stdoutTruncated: false, stderrTruncated: false });
        }
        if (gitArgs[0] === "branch" && gitArgs[1] === "--show-current") {
          return Effect.succeed({ exitCode: 0, stdout: "my-local\r\n", stderr: "", stdoutTruncated: false, stderrTruncated: false });
        }
        if (gitArgs[0] === "branch" && gitArgs[1] === "--set-upstream-to" && gitArgs[2] === "refs/remotes/origin/retry-branch") {
          const upstreamAttempt = calls.filter((c) => c[0] === "branch" && c[1] === "--set-upstream-to" && c[2] === "refs/remotes/origin/retry-branch").length;
          if (upstreamAttempt === 1) {
            return Effect.succeed({
              exitCode: 128,
              stdout: "",
              stderr: "fatal: cannot set up tracking information; starting point 'refs/remotes/origin/retry-branch' is not a branch\r\n",
              stdoutTruncated: false,
              stderrTruncated: false,
            });
          }
          return Effect.succeed({ exitCode: 0, stdout: "", stderr: "", stdoutTruncated: false, stderrTruncated: false });
        }
        return Effect.succeed({ exitCode: 0, stdout: "", stderr: "", stdoutTruncated: false, stderrTruncated: false });
      },
    };
    const git = makeGit(fakeProcess as never);

    // 1. Tracked remote ref matched across CRLF for-each-ref output
    await run(git.switchRef({ cwd: repo, refName: "origin/feature" }));
    assert.ok(
      calls.some((c) => c[0] === "checkout" && c[1] === "my-local" && c[2] === "--"),
      `expected checkout of existing tracked branch my-local, got ${JSON.stringify(calls)}`,
    );

    // 2. Untracked remote ref splits remote name across CRLF `git remote` output
    calls.length = 0;
    const untrackedGit = makeGit({
      run: (input: { args: readonly string[] }) => {
        const gitArgs = input.args.slice(2);
        if (gitArgs[0] === "for-each-ref") {
          return Effect.succeed({ exitCode: 0, stdout: "", stderr: "", stdoutTruncated: false, stderrTruncated: false });
        }
        if (gitArgs[0] === "remote") {
          return Effect.succeed({ exitCode: 0, stdout: "org/sub\r\norigin\r\n", stderr: "", stdoutTruncated: false, stderrTruncated: false });
        }
        if (gitArgs[0] === "show-ref" && gitArgs[3] === "refs/heads/org/sub/topic") {
          return Effect.succeed({ exitCode: 1, stdout: "", stderr: "", stdoutTruncated: false, stderrTruncated: false });
        }
        if (gitArgs[0] === "show-ref" && gitArgs[3] === "refs/remotes/org/sub/topic") {
          return Effect.succeed({ exitCode: 0, stdout: "", stderr: "", stdoutTruncated: false, stderrTruncated: false });
        }
        if (gitArgs[0] === "show-ref" && gitArgs[3] === "refs/heads/topic") {
          return Effect.succeed({ exitCode: 1, stdout: "", stderr: "", stdoutTruncated: false, stderrTruncated: false });
        }
        return fakeProcess.run(input);
      },
    } as never);
    await run(untrackedGit.switchRef({ cwd: repo, refName: "org/sub/topic" }));
    assert.ok(
      calls.some((c) => c[0] === "branch" && c[1] === "--no-track" && c[2] === "--" && c[3] === "topic"),
      `expected remote 'org/sub' stripped to local branch 'topic', got ${JSON.stringify(calls)}`,
    );

    // 3. setBranchUpstream retries fetch refspec config when stderr ends with CRLF
    calls.length = 0;
    await run(git.setBranchUpstream({ cwd: repo, branch: "local-b", remoteName: "origin", remoteBranch: "retry-branch" }));
    assert.ok(
      calls.some((c) => c[0] === "config" && c[1] === "--add" && c[2] === "remote.origin.fetch"),
      `expected fetch refspec config fallback on CRLF stderr, got ${JSON.stringify(calls)}`,
    );
  } finally { await rm(root, { recursive: true, force: true }); }
});

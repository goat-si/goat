// @vitest-environment node
// A handoff against real Git, with the host's staging arguments (crates/goat2-host-forge/src/forge/git_actions/stacked/commit.rs).
import { execFileSync, spawnSync } from "node:child_process";
import { chmodSync, existsSync, mkdirSync, mkdtempSync, readdirSync, rmSync, statSync, symlinkSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import path from "node:path";
import { afterEach, beforeEach, expect, it } from "vitest";
import type { GitActionResult, GitStatusResult } from "@goat2/contracts-rs";
import { handoffBlock, HandoffChangedError, HandoffStepError, pushAgain, pushHandoff, readHandoffPreview, resumeAfter, safeSelection, type HandoffPort, type HandoffPreview } from "./cloudHandoff.ts";

const BRANCH = "goat-handoff/x-1";
const NEXT = "goat-handoff/x-2";
const env = { PATH: process.env.PATH ?? "", HOME: "/nonexistent", GIT_CONFIG_NOSYSTEM: "1", GIT_CONFIG_GLOBAL: "/dev/null", GIT_AUTHOR_NAME: "t", GIT_AUTHOR_EMAIL: "t@t", GIT_COMMITTER_NAME: "t", GIT_COMMITTER_EMAIL: "t@t" };
let base = "";
let repo = "";
const git = (...args: string[]) => execFileSync("git", args, { cwd: repo, env, encoding: "utf8", stdio: "pipe" });
const count = (range: string) => Number(git("rev-list", "--count", range));
const file = (name: string, text = "x") => { mkdirSync(path.dirname(path.join(repo, name)), { recursive: true }); writeFileSync(path.join(repo, name), text); };
const hook = (name: string, ok: boolean) => { const at = path.join(repo, ".git/hooks", name); writeFileSync(at, "#!/bin/sh\nexit " + (ok ? 0 : 1) + "\n"); chmodSync(at, 0o755); };
const head = () => git("rev-parse", "HEAD").trim();
const onRemote = (branch = BRANCH) => git("ls-tree", "-r", "--name-only", "origin/" + branch).trim().split("\n");

const push = (): GitActionResult => {
  const branch = git("branch", "--show-current").trim();
  git("push", "-q", "-u", "origin", "HEAD");
  return { action: "push", branch: { status: "created" }, commit: { status: "created", commitSha: head() }, push: { status: "pushed", branch, upstreamBranch: "origin/" + branch }, pr: { status: "skipped_not_requested" } } as GitActionResult;
};
const port: HandoffPort = {
  status: async () => {
    const refName = git("branch", "--show-current").trim();
    const upstream = spawnSync("git", ["rev-parse", "--abbrev-ref", "@{u}"], { cwd: repo, env, encoding: "utf8" });
    const upstreamRef = upstream.status === 0 ? upstream.stdout.trim() : undefined;
    const files = git("status", "--porcelain=1", "-z", "--untracked-files=normal").split("\0").filter(Boolean).map((line) => ({ path: line.slice(3), insertions: 0, deletions: 0 }));
    return { refName, hasUpstream: upstreamRef !== undefined, ...(upstreamRef ? { upstreamRef } : {}), aheadCount: upstreamRef ? count(upstreamRef + "..HEAD") : 0,
      aheadOfDefaultCount: refName === "main" ? 0 : count("origin/main..HEAD"), workingTree: { files } } as unknown as GitStatusResult;
  },
  createBranch: async (branch) => { git("checkout", "-q", "-b", branch); return head(); },
  commitAndPush: async ({ branch, paths, message }) => {
    git("checkout", "-q", "-b", branch);
    git("reset", "-q", "HEAD", "--", ".");
    execFileSync("git", ["--literal-pathspecs", "add", "-A", "--pathspec-from-file=-", "--pathspec-file-nul"], { cwd: repo, env, input: paths.join("\0"), stdio: "pipe" });
    git("commit", "-q", "-m", message);
    const commit = head();
    try { return push(); } catch { throw new HandoffStepError("The push was refused.", commit); }
  },
  push: async () => push(),
  checkout: async (branch) => { git("checkout", "-q", branch); return head(); },
  list: async (folder) => readdirSync(path.join(repo, folder)).filter((name) => name !== ".git").flatMap((name) => {
    const at = path.join(folder, name);
    // The host leaves out a link whose target is outside the folder or gone.
    return existsSync(path.join(repo, at)) ? [{ path: at, kind: statSync(path.join(repo, at)).isDirectory() ? "directory" as const : "file" as const }] : [];
  }),
};
const look = async () => readHandoffPreview(await port.status(), port.list, "origin");
const send = (seen: HandoffPreview, paths = safeSelection(seen), branch = BRANCH) => pushHandoff(port, { branch, paths, message: "m", remoteName: "origin", seen });

beforeEach(() => {
  base = mkdtempSync(path.join(tmpdir(), "cloud-handoff-"));
  repo = path.join(base, "repo");
  mkdirSync(repo);
  execFileSync("git", ["init", "-q", "--bare", path.join(base, "remote.git")], { env });
  git("init", "-q", "-b", "main");
  git("remote", "add", "origin", path.join(base, "remote.git"));
  for (const name of ["a.ts", "utils/a.ts", "config"]) file(name);
  git("add", "-A");
  git("commit", "-q", "-m", "first");
  git("push", "-q", "-u", "origin", "main");
});
afterEach(() => { rmSync(base, { recursive: true, force: true }); });

/** What the dialog does on Try again: push the known commit, or look at the folder and send what is confirmed there, on a new branch. */
async function refusedOnce(name: string) {
  file("a.ts", "new");
  file(".env", "SECRET=1");
  hook(name, false);
  const error = await send(await look()).catch((failure: unknown) => failure);
  expect(error).toBeInstanceOf(Error);
  hook(name, true);
  return resumeAfter(error, BRANCH);
}

it("goes on after the pre-push hook refused, with the commit it made", async () => {
  const resume = await refusedOnce("pre-push");
  if (!resume) throw new Error("the commit is not known");
  await pushAgain(port, resume, "origin");
  expect(onRemote()).toEqual(["a.ts", "config", "utils/a.ts"]);
  expect(git("show", "origin/" + BRANCH + ":a.ts")).toBe("new");
});

it("looks again after the pre-commit hook refused, and sends what is chosen then", async () => {
  expect(await refusedOnce("pre-commit")).toBeNull();
  const seen = await look();
  expect(seen.from).toBe(BRANCH);
  // The branch follows none on the remote, so its commits need a confirmation.
  expect(handoffBlock(seen, safeSelection(seen), { secrets: false, commits: false })).toBe("commits");
  await send(seen, safeSelection(seen), NEXT);
  expect(onRemote(NEXT)).toEqual(["a.ts", "config", "utils/a.ts"]);
});

it.each([
  ["a commit with a file nobody saw", () => { file("deploy/.env", "SECRET=1"); git("add", "deploy/.env"); git("commit", "-q", "-m", "deploy settings"); }],
  ["an amended commit", () => { file("deploy/.env", "SECRET=1"); git("add", "deploy/.env"); git("commit", "-q", "--amend", "--no-edit"); }],
  ["everything committed by hand", () => { git("add", "-A"); git("commit", "-q", "-m", "by hand"); }],
])("does not push %s after a refused push", async (_name, meanwhile) => {
  const resume = await refusedOnce("pre-push");
  if (!resume) throw new Error("the commit is not known");
  meanwhile();
  await expect(pushAgain(port, resume, "origin")).rejects.toBeInstanceOf(HandoffChangedError);
  expect(git("ls-remote", "origin", "goat-handoff/*")).toBe("");
  // Looking again shows that there are commits, and they need a confirmation of their own.
  expect((await look()).unpushed).toBeGreaterThan(0);
});

it("asks about a commit that was made right after a refused commit", async () => {
  expect(await refusedOnce("pre-commit")).toBeNull();
  file("deploy/.env", "SECRET=1");
  git("add", "deploy/.env");
  git("commit", "-q", "-m", "deploy settings");
  const seen = await look();
  expect(seen.unpushed).toBe(1);
  expect(handoffBlock(seen, safeSelection(seen), { secrets: false, commits: false })).toBe("commits");
});

it.each(["pre-commit", "pre-push"])("never writes to main, also when the folder is switched back after the %s hook refused and before the next step runs", async (name) => {
  const resume = await refusedOnce(name);
  const main = git("rev-parse", "main");
  const back = () => { git("checkout", "-q", "main"); };
  const late: HandoffPort = { ...port, commitAndPush: async (input) => { back(); return port.commitAndPush(input); }, status: async () => { if (resume) back(); return port.status(); } };
  if (resume) await expect(pushAgain(late, resume, "origin")).rejects.toBeInstanceOf(HandoffChangedError);
  else {
    const seen = await look();
    await pushHandoff(late, { branch: NEXT, paths: safeSelection(seen), message: "m", remoteName: "origin", seen });
    expect(onRemote(NEXT)).toEqual(["a.ts", "config", "utils/a.ts"]);
  }
  expect(git("rev-parse", "main")).toBe(main);
  expect(git("ls-remote", "origin", "refs/heads/main")).toContain(main.trim());
});

it("notices a file that was left out and went into the last commit, although the number of commits stayed", async () => {
  file("b.ts");
  git("add", "b.ts");
  git("commit", "-q", "-m", "second");
  file(".env", "SECRET=1");
  file("a.ts", "new");
  const seen = await look();
  git("add", ".env");
  git("commit", "-q", "--amend", "--no-edit");
  await expect(send(seen)).rejects.toBeInstanceOf(HandoffChangedError);
});

it.each(["file", "link"])("hands over a folder that became a %s, as the dialog proposes it", async (kind) => {
  rmSync(path.join(repo, "utils"), { recursive: true });
  if (kind === "file") file("utils", "one file now");
  else symlinkSync("/nonexistent/elsewhere", path.join(repo, "utils"));
  const seen = await look();
  expect([...safeSelection(seen)].sort()).toEqual(["utils", "utils/a.ts"]);
  await send(seen);
  expect(onRemote()).toEqual(["a.ts", "config", "utils"]);
});

it("never sends a tracked file that became a folder", async () => {
  rmSync(path.join(repo, "config"));
  file("config/.env", "SECRET=1");
  file("a.ts", "new");
  await send(await look());
  expect(onRemote()).toEqual(["a.ts", "config", "utils/a.ts"]);
  expect(git("show", "origin/" + BRANCH + ":config")).toBe("x");
});

it("shows and sends a change across several hundred folders", async () => {
  for (let index = 0; index < 250; index += 1) file("p" + index + "/src/a.ts");
  git("add", "-A");
  git("commit", "-q", "-m", "many");
  git("push", "-q");
  for (let index = 0; index < 250; index += 1) file("p" + index + "/src/a.ts", "new");
  const seen = await look();
  expect(seen.files.filter((entry) => entry.unlisted)).toEqual([]);
  await send(seen);
  expect(git("diff", "--name-only", "origin/main", "origin/" + BRANCH).trim().split("\n")).toHaveLength(250);
});

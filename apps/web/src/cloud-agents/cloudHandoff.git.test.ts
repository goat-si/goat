// @vitest-environment node
// A handoff against real Git, with the host's staging arguments (crates/goat2-host-forge/src/forge/git_actions/stacked/commit.rs).
import { execFileSync, spawnSync } from "node:child_process";
import { chmodSync, existsSync, mkdirSync, mkdtempSync, readdirSync, rmSync, statSync, symlinkSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import path from "node:path";
import { afterEach, beforeEach, expect, it } from "vitest";
import type { GitActionResult, GitStatusResult } from "@goat2/contracts-rs";
import { HandoffChangedError, pushHandoff, readHandoffPreview, resumeHandoff, safeSelection, type HandoffPort, type HandoffPreview } from "./cloudHandoff.ts";

const BRANCH = "goat-handoff/x-1";
const env = { PATH: process.env.PATH ?? "", HOME: "/nonexistent", GIT_CONFIG_NOSYSTEM: "1", GIT_CONFIG_GLOBAL: "/dev/null", GIT_AUTHOR_NAME: "t", GIT_AUTHOR_EMAIL: "t@t", GIT_COMMITTER_NAME: "t", GIT_COMMITTER_EMAIL: "t@t" };
let base = "";
let repo = "";
const git = (...args: string[]) => execFileSync("git", args, { cwd: repo, env, encoding: "utf8", stdio: "pipe" });
const count = (range: string) => Number(git("rev-list", "--count", range));
const file = (name: string, text = "x") => { mkdirSync(path.dirname(path.join(repo, name)), { recursive: true }); writeFileSync(path.join(repo, name), text); };
const hook = (name: string, ok: boolean) => { const at = path.join(repo, ".git/hooks", name); writeFileSync(at, "#!/bin/sh\nexit " + (ok ? 0 : 1) + "\n"); chmodSync(at, 0o755); };
const onRemote = () => git("ls-tree", "-r", "--name-only", "origin/" + BRANCH).trim().split("\n");

const push = (): GitActionResult => {
  git("push", "-q", "-u", "origin", "HEAD");
  return { action: "push", branch: { status: "created" }, commit: { status: "created" }, push: { status: "pushed", branch: BRANCH, upstreamBranch: "origin/" + BRANCH }, pr: { status: "skipped_not_requested" } } as GitActionResult;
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
  createBranch: async (branch) => { git("checkout", "-q", "-b", branch); },
  commitAndPush: async ({ branch, newBranch, paths, message }) => {
    if (newBranch) git("checkout", "-q", "-b", branch);
    git("reset", "-q", "HEAD", "--", ".");
    execFileSync("git", ["--literal-pathspecs", "add", "-A", "--pathspec-from-file=-", "--pathspec-file-nul"], { cwd: repo, env, input: paths.join("\0"), stdio: "pipe" });
    git("commit", "-q", "-m", message);
    return push();
  },
  push: async () => push(),
  checkout: async (branch) => { git("checkout", "-q", branch); },
  list: async (folder) => readdirSync(path.join(repo, folder)).filter((name) => name !== ".git").flatMap((name) => {
    const at = path.join(folder, name);
    // The host leaves out a link whose target is outside the folder or gone.
    return existsSync(path.join(repo, at)) ? [{ path: at, kind: statSync(path.join(repo, at)).isDirectory() ? "directory" as const : "file" as const }] : [];
  }),
};
const look = async () => readHandoffPreview(await port.status(), port.list, "origin");
const send = (seen: HandoffPreview, paths = safeSelection(seen)) => pushHandoff(port, { branch: BRANCH, paths, message: "m", remoteName: "origin", seen });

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

it.each(["pre-commit", "pre-push"])("goes on after the %s hook refused, and sends only what was chosen", async (name) => {
  file("a.ts", "new");
  file(".env", "SECRET=1");
  hook(name, false);
  const seen = await look();
  const paths = safeSelection(seen);
  await expect(send(seen, paths)).rejects.toThrow();
  hook(name, true);
  const next = resumeHandoff({ seen, paths }, await look(), BRANCH);
  if (!next) throw new Error("nothing to go on from");
  await send(next.seen, next.paths);
  expect(onRemote()).toEqual(["a.ts", "config", "utils/a.ts"]);
  expect(git("show", "origin/" + BRANCH + ":a.ts")).toBe("new");
});

it.each(["pre-commit", "pre-push"])("does not push what a person committed by hand after the %s hook refused", async (name) => {
  file("a.ts", "new");
  file(".env", "SECRET=1");
  hook(name, false);
  const seen = await look();
  const paths = safeSelection(seen);
  await expect(send(seen, paths)).rejects.toThrow();
  hook(name, true);
  const next = resumeHandoff({ seen, paths }, await look(), BRANCH);
  git("add", "-A");
  git("commit", "-q", "-m", "by hand");
  if (!next) throw new Error("nothing to go on from");
  await expect(send(next.seen, next.paths)).rejects.toBeInstanceOf(HandoffChangedError);
  expect(git("ls-remote", "origin", BRANCH)).toBe("");
  // Looking again shows the commits, and they need a confirmation of their own.
  expect((await look()).unpushed).toBeGreaterThan(0);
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

import * as path from "node:path";
import { realpath } from "node:fs/promises";
import * as DateTime from "effect/DateTime";
import * as Effect from "effect/Effect";
import * as Option from "effect/Option";
import * as Semaphore from "effect/Semaphore";
import { GitCommandError, type GitCommandFailureReason } from "../../../../packages/v1/contracts/src/git.ts";
import { VcsProcessExitError } from "../../../../packages/v1/contracts/src/vcs.ts";
import type { SourceControlHost } from "../../../../packages/v1/source-control-core/src/server/SourceControlHost.ts";
import type { makeProcess } from "./process.ts";

// Adapted from v1 GitVcsDriver.ts:727-768, GitVcsDriverCore.ts:405-480,
// 1056-1165, 3243-3249, 4372-4385, 4727-4847, 4996-5100, 5121-5140
// and gitRemoteParsing.ts at 25cd07b7ba54d311791dc9ecbb012c6f181357a0.
type Git = SourceControlHost["Service"]["git"];
type Remote = { url?: string; pushUrl?: string };
function parseRemotes(text: string) {
  const result = new Map<string, Remote>();
  for (const line of text.split(/\r?\n/)) {
    const match = /^(\S+)\t(.+) \((fetch|push)\)(?:\s+\[[^\]]+\])?$/.exec(line);
    if (!match) continue;
    const name = match[1];
    const url = match[2];
    const direction = match[3];
    if (name === undefined || url === undefined || (direction !== "fetch" && direction !== "push")) continue;
    const entry = result.get(name) ?? {};
    if (direction === "fetch") entry.url = url; else entry.pushUrl = url;
    result.set(name, entry);
  }
  return result;
}
function remoteKey(value: string) {
  let key = value.trim();
  const scp = /^(?:[^@/]+@)?([^:/]+):(.+)$/.exec(key);
  if (scp && !key.includes("://")) key = `${scp[1]}/${scp[2]}`;
  else { try { const url = new URL(key); key = `${url.host}${url.pathname}`; } catch { /* local path */ } }
  key = key.replace(/\/$/, "").toLowerCase();
  // v1 source-control-azure-devops/shared/definition.ts:35-45 keeps .git in Azure names.
  const azure = /^(ssh\.dev\.azure\.com|vs-ssh\.visualstudio\.com)\/v3\/([^/]+)\/([^/]+)\/([^/]+)$/.exec(key);
  if (azure) return azure[1] === "ssh.dev.azure.com" ? `dev.azure.com/${azure[2]}/${azure[3]}/_git/${azure[4]}` : `${azure[2]}.visualstudio.com/${azure[3]}/_git/${azure[4]}`;
  if (/^(?:dev\.azure\.com|[^/]+\.visualstudio\.com)\//.test(key)) return key;
  return key.replace(/\.git$/, "");
}
function credentialUrl(url: string) {
  try { const parsed = new URL(url); return !!parsed.password || ((parsed.protocol === "http:" || parsed.protocol === "https:") && (!!parsed.username || !!parsed.search || !!parsed.hash)); } catch { return false; }
}
const gitFailure = (detail = "Git command failed.", exitCode?: number) => new GitCommandError({ operation: "source-control", command: "git", cwd: "", detail, ...(exitCode === undefined ? {} : { exitCode }) });
// v1 gitFailureClassification.ts:1-82. Match diagnostics only; never expose stderr.
function classifiedFailure(stderr: string, exitCode: number) {
  const diagnostics = stderr.split(/\r?\n/).filter((line) => /^(?:fatal|error):|^\s*!\s/.test(line) || (!line.startsWith("remote:") && /Permission denied \((?:publickey|password|keyboard-interactive)|Permission denied, please try again|Host key verification failed/i.test(line))).join("\n");
  const patterns: readonly (readonly [RegExp, GitCommandFailureReason])[] = [
    [/not a git repository/i, "not_a_repository"], [/would clobber existing tag/i, "tag_would_be_clobbered"],
    [/is already (?:used by worktree at|checked out at)/i, "branch_checked_out_in_worktree"],
    [/a branch named .+ already exists/i, "branch_already_exists"],
    [/'refs\/[^'\n]+' exists; cannot create 'refs\//i, "ref_name_conflict"],
    [/(?:authentication failed|could not read Username|could not read Password|permission denied \([a-z-]+(?:,[a-z-]+)*\)|permission denied, please try again)/i, "authentication_failed"],
    [/host key verification failed/i, "host_key_unverified"],
    [/(?:could not read from remote repository|does not appear to be a git repository|repository .+ not found)/i, "remote_unreachable"],
    [/fatal: '[^']+' already exists|destination path .+ already exists/i, "path_already_exists"],
    [/^fatal: (?:invalid reference: |not a valid object name|needed a single revision|bad revision |'.+' is not a commit and a branch '.+' cannot be created from it)/im, "ref_not_found"],
    [/^[ \t]*![ \t]+\[remote rejected\]/im, "push_rejected_by_remote"],
    [/^[ \t]*![ \t]+\[rejected\][^\n]*\((?:non-fast-forward|fetch first)\)[\s\S]*^error: failed to push some refs/im, "push_rejected_non_fast_forward"],
  ];
  const reason = patterns.find(([pattern, name]) => pattern.test(diagnostics) && !(name === "ref_not_found" && /^error: .+(?:, not a commit|expected commit type)/im.test(diagnostics)))?.[1];
  return new GitCommandError({ operation: "source-control", command: "git", cwd: "", detail: "Git command exited with a non-zero status.", exitCode, ...(reason ? { reason } : {}) });
}
const optionLike = (ref: string) => ref.startsWith("-") && ref !== "-";

export function makeGit(processPort: ReturnType<typeof makeProcess>): Git {
  const locks = new Map<string, ReturnType<typeof Semaphore.makeUnsafe>>();
  const raw = (cwd: string, args: readonly string[], options: { allowNonZeroExit?: boolean; timeoutMs?: number; maxOutputBytes?: number; appendTruncationMarker?: boolean } = {}) =>
    processPort.run({ operation: "git", command: "git", cwd, spawnCwd: process.cwd(), args: ["-C", cwd, ...args], allowNonZeroExit: true, ...options }).pipe(
      Effect.mapError((error) => error._tag === "VcsProcessTimeoutError" ? new GitCommandError({ operation: "source-control", command: "git", cwd: "", detail: "Git command timed out.", reason: "timed_out" }) : gitFailure()),
    );
  const checked = (cwd: string, args: readonly string[], options: { allowNonZeroExit?: boolean; timeoutMs?: number; maxOutputBytes?: number; appendTruncationMarker?: boolean } = {}) =>
    raw(cwd, args, { ...options, allowNonZeroExit: true }).pipe(Effect.flatMap((result) =>
      options.allowNonZeroExit || result.exitCode === 0 ? Effect.succeed(result) : Effect.fail(classifiedFailure(result.stderr, result.exitCode))));
  const common = (cwd: string) => Effect.gen(function* () {
    const result = yield* checked(cwd, ["rev-parse", "--git-common-dir"]);
    const resolved = path.resolve(cwd, result.stdout.replace(/\r?\n$/, ""));
    const physical = yield* Effect.tryPromise({ try: () => realpath(resolved), catch: () => gitFailure("Could not resolve the shared Git directory.") });
    return process.platform === "win32" ? physical.toLowerCase() : physical;
  });
  const serialize = <A, E>(cwd: string, task: Effect.Effect<A, E>) => common(cwd).pipe(Effect.flatMap((key) => {
    let gate = locks.get(key);
    if (!gate) { gate = Semaphore.makeUnsafe(1); locks.set(key, gate); }
    return gate.withPermits(1)(task);
  }));
  const write = (cwd: string, args: readonly string[]) => Effect.gen(function* () {
    for (let attempt = 0; ; attempt++) {
      const result = yield* raw(cwd, args);
      if (result.exitCode === 0) return;
      if (attempt >= 4 || !/unable to create [^\n]*config\.lock['"]?: file exists|could not lock config file/i.test(result.stderr)) return yield* Effect.fail(gitFailure("Git configuration write failed.", result.exitCode));
      yield* Effect.sleep(75 * (attempt + 1));
    }
  });
  const writeLocked = (cwd: string, args: readonly string[]) => serialize(cwd, write(cwd, args));
  const execute: Git["execute"] = (input) => checked(input.cwd, input.args, input);
  const remotes: Git["remotes"] = (cwd) => Effect.gen(function* () {
    yield* checked(cwd, ["rev-parse", "--git-common-dir"]).pipe(Effect.mapError(() => new VcsProcessExitError({ operation: "source-control", command: "git", cwd: "", exitCode: 1, detail: "Could not resolve repository." })));
    return processPort.run({ operation: "git", command: "git", cwd, spawnCwd: process.cwd(), args: ["-C", cwd, "remote", "-v"], timeoutMs: 5_000, maxOutputBytes: 64 * 1024 }).pipe(Effect.map((result) => ({
      remotes: Array.from(parseRemotes(result.stdout), ([name, remote]) => remote.url ? { name, url: remote.url, pushUrl: remote.pushUrl ? Option.some(remote.pushUrl) : Option.none(), isPrimary: name === "origin" } : null).filter((remote) => remote !== null),
      freshness: { source: "live-local" as const, observedAt: DateTime.nowUnsafe(), expiresAt: Option.none() },
    })));
  });
  const createBranch: Git["createBranch"] = (input) => serialize(input.cwd, Effect.gen(function* () {
    if (optionLike(input.startPoint)) return yield* Effect.fail(gitFailure("Invalid Git revision."));
    const start = input.startPoint === "-" ? "@{-1}" : input.startPoint;
    yield* checked(input.cwd, ["branch", "--no-track", "--", input.branch, start]);
    const ref = yield* checked(input.cwd, ["rev-parse", "--symbolic-full-name", start], { allowNonZeroExit: true });
    const symbolic = ref.exitCode === 0 ? ref.stdout.trim() : "";
    if (symbolic.startsWith("refs/remotes/")) yield* write(input.cwd, ["branch", `--set-upstream-to=${symbolic}`, "--", input.branch]);
  }));
  return {
    execute,
    remotes,
    resolveCommit: (input) => optionLike(input.revision) ? Effect.fail(gitFailure("Invalid Git revision.")) : checked(input.cwd, ["rev-parse", "--verify", input.revision.startsWith(":/") ? input.revision : `${input.revision === "-" ? "@{-1}" : input.revision}^{commit}`]).pipe(Effect.map((result) => ({ commitSha: result.stdout.trim() }))),
    readConfigValue: (cwd, key) => checked(cwd, ["config", "--get", "--", key], { allowNonZeroExit: true }).pipe(Effect.flatMap((result) => result.exitCode === 0 ? Effect.succeed(result.stdout.trim() || null) : result.exitCode === 1 ? Effect.succeed(null) : Effect.fail(gitFailure("Git configuration read failed.", result.exitCode)))),
    resolvePrimaryRemoteName: (cwd) => checked(cwd, ["remote"]).pipe(Effect.flatMap((result) => {
      const names = result.stdout.split(/\r?\n/).filter(Boolean); const name = names.includes("origin") ? "origin" : names[0];
      return name ? Effect.succeed(name) : Effect.fail(gitFailure("No git remote is configured for this repository."));
    })),
    ensureRemote: (input) => serialize(input.cwd, Effect.gen(function* () {
      if (credentialUrl(input.url)) return yield* Effect.fail(gitFailure("Credential-bearing remote URL refused."));
      const existing = parseRemotes((yield* checked(input.cwd, ["remote", "-v"])).stdout);
      const key = remoteKey(input.url);
      for (const [name, remote] of existing) if (remote.url && remoteKey(remote.url) === key) return name;
      const preferred = input.preferredName.trim().replace(/[^A-Za-z0-9._-]+/g, "-").replace(/^-+|-+$/g, "") || "fork";
      let name = preferred, suffix = 1;
      while (existing.has(name)) name = `${preferred}-${suffix++}`;
      const added = yield* write(input.cwd, ["remote", "add", "--", name, input.url]).pipe(Effect.result);
      if (added._tag === "Success") return name;
      // An external Git process can add the same remote after our first read.
      const current = parseRemotes((yield* checked(input.cwd, ["remote", "-v"])).stdout);
      for (const [otherName, remote] of current) if (remote.url && remoteKey(remote.url) === key) return otherName;
      return yield* Effect.fail(added.failure);
    })),
    listLocalBranchNames: (cwd) => checked(cwd, ["branch", "--list", "--no-column", "--format=%(refname:lstrip=2)"]).pipe(Effect.map((r) => r.stdout.split(/\r?\n/).map((s) => s.trim()).filter(Boolean))),
    fetchRemoteTrackingBranch: (input) => checked(input.cwd, ["fetch", "--quiet", "--no-tags", "--no-auto-gc", "--", input.remoteName, `+refs/heads/${input.remoteBranch}:refs/remotes/${input.remoteName}/${input.remoteBranch}`], { timeoutMs: 300_000 }).pipe(Effect.asVoid),
    fetchRemoteBranch: (input) => Effect.gen(function* () {
      yield* checked(input.cwd, ["fetch", "--quiet", "--no-tags", "--", input.remoteName, `+refs/heads/${input.remoteBranch}:refs/remotes/${input.remoteName}/${input.remoteBranch}`], { timeoutMs: 300_000 });
      const exists = yield* checked(input.cwd, ["show-ref", "--verify", "--quiet", `refs/heads/${input.localBranch}`], { allowNonZeroExit: true });
      const startPoint = `${input.remoteName}/${input.remoteBranch}`;
      if (exists.exitCode !== 0) yield* createBranch({ cwd: input.cwd, branch: input.localBranch, startPoint });
      else yield* writeLocked(input.cwd, ["branch", "--force", "--", input.localBranch, startPoint]);
    }),
    setBranchUpstream: (input) => serialize(input.cwd, Effect.gen(function* () {
      const args = ["branch", "--set-upstream-to", `refs/remotes/${input.remoteName}/${input.remoteBranch}`, "--", input.branch];
      const result = yield* raw(input.cwd, args);
      if (result.exitCode === 0) return;
      if (/^fatal: cannot set up tracking information; starting point '.+' is not a branch\r?$/m.test(result.stderr)) yield* write(input.cwd, ["config", "--add", `remote.${input.remoteName}.fetch`, `+refs/heads/${input.remoteBranch}*:refs/remotes/${input.remoteName}/${input.remoteBranch}*`]);
      yield* write(input.cwd, args);
    })),
    createBranch,
    writeConfigValue: (input) => /(?:^|\.)(?:credential|password|token|extraheader|authorization)(?:\.|$)|^remote\..*\.(?:url|pushurl)$/i.test(input.key) || credentialUrl(input.value)
      ? Effect.fail(gitFailure("Credential configuration refused."))
      : writeLocked(input.cwd, ["config", "--", input.key, input.value]),
    switchRef: (input) => serialize(input.cwd, Effect.gen(function* () {
      if (optionLike(input.refName)) return yield* Effect.fail(gitFailure("Invalid Git revision."));
      const local = yield* checked(input.cwd, ["show-ref", "--verify", "--quiet", `refs/heads/${input.refName}`], { allowNonZeroExit: true });
      const remote = yield* checked(input.cwd, ["show-ref", "--verify", "--quiet", `refs/remotes/${input.refName}`], { allowNonZeroExit: true });
      let target = input.refName === "-" ? "@{-1}" : input.refName;
      let checkoutArgs: string[] | undefined;
      if (local.exitCode !== 0 && remote.exitCode === 0) {
        const branches = yield* checked(input.cwd, ["for-each-ref", "--format=%(refname:lstrip=2)\t%(upstream)", "refs/heads"]);
        const tracked = branches.stdout.split(/\r?\n/).map((line) => line.split("\t")).find((parts) => parts[1] === `refs/remotes/${input.refName}`)?.[0];
        if (tracked) target = tracked;
        else {
          const names = (yield* checked(input.cwd, ["remote"])).stdout.split(/\r?\n/).filter(Boolean).sort((a, b) => b.length - a.length);
          const remoteName = names.find((name) => input.refName.startsWith(`${name}/`));
          const branch = remoteName ? input.refName.slice(remoteName.length + 1) : input.refName.slice(input.refName.indexOf("/") + 1);
          const exists = yield* checked(input.cwd, ["show-ref", "--verify", "--quiet", `refs/heads/${branch}`], { allowNonZeroExit: true });
          if (branch && exists.exitCode !== 0) {
            const fullRef = `refs/remotes/${input.refName}`;
            const commit = (yield* checked(input.cwd, ["rev-parse", "--verify", `${fullRef}^{commit}`])).stdout.trim();
            yield* checked(input.cwd, ["branch", "--no-track", "--", branch, commit]);
            yield* write(input.cwd, ["branch", `--set-upstream-to=${fullRef}`, "--", branch]).pipe(
              Effect.tapError(() => checked(input.cwd, ["update-ref", "-d", `refs/heads/${branch}`, commit], { allowNonZeroExit: true }).pipe(Effect.ignore)),
            );
            target = branch;
          } else if (branch) checkoutArgs = ["checkout", "--track", "-b", branch, `refs/remotes/${input.refName}`];
          else checkoutArgs = ["checkout", "--track", input.refName];
        }
      }
      yield* checked(input.cwd, [...(checkoutArgs ?? ["checkout", target]), "--"]);
      const result = yield* checked(input.cwd, ["branch", "--show-current"]);
      return { refName: result.stdout.trim() || null };
    })),
  };
}

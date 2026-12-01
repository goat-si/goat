import { makeIsolatedStatusFetch } from "./gitIsolatedStatusFetch.ts";
import { readStatusPaths } from "./gitStatusPaths.ts";
import { awaitStatusFetch } from "./awaitStatusFetch.ts";
import { makeRefEpochs, makeRefGenerations } from "./gitRefEpochs.ts";
import { trackingFetchArgs, trackingFetchError } from "./gitTrackingFetch.ts";
import { checkCheckoutResult } from "./checkoutFailureDetail.ts";
import type { ExecuteGitOptions } from "./executeGitOptions.ts";
import { refuseOptionLikeRefName } from "./refuseOptionLikeRefName.ts";
import { fallbackDefaultRemote, parseUpstreamRefWithRemoteNames } from "./parseUpstreamRemote.ts";
import { parseGitCheckoutProgressLine } from "./gitCheckoutProgress.ts";
export { parseGitCheckoutProgressLine } from "./gitCheckoutProgress.ts";
import type { GitRepositoryPaths, GitRefsSnapshot } from "./gitRepositoryTypes.ts";
import { recoverBranchRename } from "./renameBranchRecovery.ts";
import { branchBaseConfigKey, legacyBranchBaseConfigKey } from "./gitBranchBaseKeys.ts";
import {
  PREPARED_COMMIT_PATCH_MAX_OUTPUT_BYTES,
  RANGE_COMMIT_SUMMARY_MAX_OUTPUT_BYTES,
  RANGE_DIFF_SUMMARY_MAX_OUTPUT_BYTES,
  RANGE_DIFF_PATCH_MAX_OUTPUT_BYTES,
} from "./gitContextLimits.ts";
import {
  WORKTREE_ADD_STALL_TIMEOUT_MS,
  WORKTREE_BASE_FETCH_STALL_TIMEOUT_MS,
  FETCH_REMOTE_TIMEOUT_MS,
  WORKTREE_REMOVE_TIMEOUT_MS,
} from "./gitOperationTimeouts.ts";
import { STATUS_UPSTREAM_REFRESH_ENV } from "./statusRefreshEnvironment.ts";
import {
  NON_REPOSITORY_STATUS_DETAILS,
  NON_REPOSITORY_REMOTE_STATUS_DETAILS,
} from "./nonRepositoryStatus.ts";
import {
  branchNameFromHeadRef,
  isUnbornHeadStderr,
  isMissingWorktreeStderr,
} from "./gitStatusParsing.ts";
import { makeBranchTotalsDiffBackoff } from "./branchTotalsDiffBackoff.ts";
import { resolvePublishBranchName } from "./gitPublishBranchName.ts";
import {
  makeRemoteRefContainsHead,
  pushesOnlyToFetchUrl,
  liveUpstreamRef,
  isAliasOfUpstreamHead,
  resolveGonePushDestination,
} from "./gitPushDestinationChecks.ts";
import { parsePorcelainPath } from "./gitPorcelainPath.ts";
import { uniqueCommitsProblem, existingBranchConflictDetail } from "./existingBranchConflict.ts";
export { uniqueCommitsProblem, existingBranchConflictDetail } from "./existingBranchConflict.ts";
import { worktreeCreationHolder, worktreeCreationReason } from "./worktreeCreationLock.ts";
import { isSameWorktreePath } from "./worktreePath.ts";
export { isSameWorktreePath } from "./worktreePath.ts";
import { captureEmptySubmodules } from "./worktreeSubmoduleRecovery.ts";
import { createTrace2Monitor } from "./gitTrace2Monitor.ts";
export { splitNullSeparatedGitStdoutPaths } from "./gitStdoutPaths.ts";
import {
  parseDefaultBranchFromRemoteHeadRef,
  remoteHeadRefArgs,
  resolvePrimaryDefaultBranch,
  servedRemoteBranch,
} from "./primaryDefaultBranch.ts";
import { checkConflictMarkers } from "./commitConflictMarkers.ts";
import { gitCommandContext } from "./gitCommandContext.ts";
import { collectOutput, decodeGitText } from "./gitOutputCollector.ts";
import { inProgressHeads } from "./commitOperationHeads.ts";
import { makeReviewDiffHash } from "./reviewDiffHash.ts";
import { statusUpstreamRefreshFailureCooldown } from "./statusRefreshCooldown.ts";
import { availableWorktreePath } from "./availableWorktreePath.ts";
import { selectUntrackedWithinLimit } from "./untrackedSize.ts";
import { gitSupportsPathspecFromFile } from "./gitVersion.ts";
import { VcsAutomaticFetchInterval } from "./vcsBackgroundPolicy.ts";
import {
  parseReviewNumstat,
  REVIEW_DIFF_ARGS,
  REVIEW_DIFF_PATCH_MAX_OUTPUT_BYTES,
  REVIEW_METADATA_MAX_OUTPUT_BYTES,
  REVIEW_UNTRACKED_MAX_FILES,
  REVIEW_DIFF_FILE_MAX_OUTPUT_BYTES,
} from "./reviewDiffArgs.ts";
export { PATCH_RENDER_PREFIX_ARGS } from "./reviewDiffArgs.ts";
import {
  stagedSummaryArgs,
  stagedPatchArgs,
  rangeLogArgs,
  rangeStatArgs,
  rangePatchArgs,
} from "./gitGeneratedContextArgs.ts";
import * as Cache from "effect/Cache";
import * as Cause from "effect/Cause";
import * as Clock from "effect/Clock";
import {
  StatusRemoteRefreshCacheKey,
  GitRefsSnapshotCacheKey,
  GitRefsRefreshCacheKey,
} from "./gitCacheKeys.ts";
import * as Deferred from "effect/Deferred";
import * as DateTime from "effect/DateTime";
import * as Duration from "effect/Duration";
import * as Effect from "effect/Effect";
import * as SecureRandom from "effect/crypto/SecureRandom";
import * as Digest from "effect/crypto/Digest";
import * as Exit from "effect/Exit";
import * as Fiber from "effect/Fiber";
import * as FileSystem from "effect/FileSystem";
import * as Option from "effect/Option";
import * as Path from "effect/Path";
import * as PlatformError from "effect/PlatformError";
import { ChildProcess, ChildProcessSpawner } from "effect/process";
import * as Semaphore from "effect/Semaphore";
import * as Stream from "effect/Stream";
import {
  describeWorktreesDirectoryUnavailable,
  GitCommandError,
  GOAT_PROJECT_FILE_NAME,
  type ReviewDiffFileContentsInput,
  type ReviewDiffPreviewInput,
  type ReviewDiffPreviewSource,
  trimAsciiWhitespace,
  type VcsRef,
} from "@goat/contracts";
import { LEGACY_PROJECT_FILE_NAME } from "@goat/contracts/legacyT3Names";
import { dedupeRemoteBranchesWithLocalMatches } from "@goat/shared/git";
import { parseGoatProjectFile } from "@goat/shared/goatProjectFile";
import * as HostProcess from "@goat/shared/HostProcess";
import { normalizeProjectPathForComparison } from "@goat/shared/path";
import { resolveProjectFileBackedSetting } from "@goat/shared/projectSettings";
import { resolveSpawnCommand, runsGitWithoutConsole } from "@goat/shared/shell";
import * as ServerConfig from "../config.ts";
import { sourceControlDefinitions } from "../sourceControl/sourceControlDefinitions.ts";
import { removeLinkedWorktree } from "./worktreeRemoval.ts";
import {
  parseRemoteNames,
  parseRemoteNamesInGitOrder,
  parseRemoteRefWithRemoteNames,
} from "../git/remoteRefs.ts";
import { gitCommandDuration, gitCommandsTotal, withMetrics } from "../observability/Metrics.ts";
import { resolveAvailableWorktreesDirectory } from "../worktreesDirectory.ts";
import * as GitVcsDriver from "./GitVcsDriver.ts";
import { describeGitStall, type GitStallWatch, withGitStallTimeout } from "./gitStallTimeout.ts";
import { removeEmptyDirectory } from "./removeEmptyDirectory.ts";
import { worktreeListLinesToFields, parseWorktreeBranchPaths } from "./worktreeListParsing.ts";
export { worktreeListLinesToFields } from "./worktreeListParsing.ts";
import { tryWithWorkspaceLease, tryWithWorkspaceSubtree } from "../workspace/workspaceLease.ts";
import {
  defaultCheckoutWorkers,
  makeHookRunProbe,
  missingWindowsCheckoutSettings,
  pinWorktreeRoot,
  readWorktreeRoot,
  replayPostCheckout,
  WINDOWS_CHECKOUT_SETTINGS,
  generatedWorktreeNames,
  matchesLegacyWorktree,
  worktreeSparseCheckoutPatterns,
} from "./worktreeCheckout.ts";
import { serverGitConfigEnv, gitConfigEnv } from "./VcsProcess.ts";
import { unsetInheritedRepositoryEnv } from "./VcsProcess.ts";
import { makeCachedGitConfigReader } from "./gitConfigReadCache.ts";
import {
  recordPushedUpstream,
  runSharedConfigCommand,
  withSharedConfigWrite,
} from "./GitSharedConfig.ts";
import {
  deriveLocalBranchNameFromRemoteRef,
  fetchFailureDetail,
  isRefLockFailure,
  parseBranchAb,
  parseRemoteFetchUrls,
  parseTrackingBranchByUpstreamRef,
  parseUpstreamRefByFirstSeparator,
  sanitizeRemoteName,
} from "./gitRemoteParsing.ts";
import { filterBranchesForListQuery, paginateBranches } from "./gitBranchListQuery.ts";
import { makeIsServerInternalPath } from "../auth/serverInternalPaths.ts";
import { refreshNewWorktreeIndex } from "./worktreeIndexRefresh.ts";
import { createTrackingBranch, trackingCheckoutTarget } from "./createTrackingBranch.ts";
import { splitNullSeparatedGitStdoutPaths } from "./gitStdoutPaths.ts";
import { failedUntrackedListing, makeUntrackedTotalsBackoff } from "./untrackedTotalsBackoff.ts";
import { commitContextObjects, mergeHeadExists } from "./commitContextObjects.ts";
import {
  isMissingGitCwdError,
  isNonRepositoryGitStderr,
  isUnresolvableBranchBaseRef,
} from "./gitNonRepository.ts";
import { classifyGitFailure, gitFailureDetail } from "./gitFailureClassification.ts";
import { localTrackingDestination } from "./localTrackingDestination.ts";

const DEFAULT_TIMEOUT_MS = 30_000;
const gitProcesses = Semaphore.makeUnsafe(8);
const DEFAULT_MAX_OUTPUT_BYTES = 1_000_000;
const OUTPUT_TRUNCATED_MARKER = "\n\n[truncated]";
const STATUS_UPSTREAM_REFRESH_INTERVAL = Duration.seconds(15);
const STATUS_UPSTREAM_REFRESH_TIMEOUT = Duration.seconds(5);
const STATUS_UPSTREAM_FETCH_TIMEOUT = Duration.minutes(5);

const STATUS_UPSTREAM_REFRESH_CACHE_CAPACITY = 2_048;
const STATUS_FETCH_MAX_PENDING = 256;
const REPOSITORY_PATHS_CACHE_CAPACITY = 2_048;
const REPOSITORY_PATHS_CACHE_TTL = Duration.minutes(10);
const REPOSITORY_PATHS_REFRESH_COALESCE_TTL = Duration.seconds(5);
const NON_REPOSITORY_PATHS_CACHE_TTL = Duration.seconds(1);
const LIST_REFS_SNAPSHOT_CACHE_CAPACITY = 64;
const LIST_REFS_SNAPSHOT_CACHE_TTL = Duration.minutes(2);
const LIST_REFS_REFRESH_COALESCE_TTL = Duration.seconds(5);
const LIST_REFS_REFRESH_FAILURE_COOLDOWN = Duration.seconds(30);
const STATUS_DEFAULT_BRANCH_CACHE_TTL = Duration.minutes(5);
const STATUS_ORIGIN_EXISTS_CACHE_TTL = Duration.minutes(5);

const DEFAULT_BASE_BRANCH_CANDIDATES = ["main", "master"] as const;

/** Windows Git needs core.longpaths beyond MAX_PATH (260); OS LongPathsEnabled alone is insufficient. */
export const windowsLongPathConfigEnv = (
  platform: NodeJS.Platform,
  env: NodeJS.ProcessEnv,
): NodeJS.ProcessEnv =>
  platform === "win32" ? gitConfigEnv(env, "core.longpaths", "true", platform) : {};

export const makeGitVcsDriverCore = Effect.fn("makeGitVcsDriverCore")(function* () {
  const fileSystem = yield* FileSystem.FileSystem;
  const path = yield* Path.Path;
  const commandSpawner = yield* ChildProcessSpawner.ChildProcessSpawner;
  const { worktreesDir } = yield* ServerConfig.ServerConfig;
  const isServerInternalPath = yield* makeIsServerInternalPath;
  const random = yield* SecureRandom.SecureRandom;
  const digest = yield* Digest.Digest;
  const hostPlatform = yield* HostProcess.Platform;
  const serviceScope = yield* Effect.scope;
  const automaticFetchInterval = yield* VcsAutomaticFetchInterval;
  type StatusFetchState = {
    phase: "queued" | "running" | "claimed";
    claimed: Deferred.Deferred<void>;
    finished: Deferred.Deferred<boolean>;
  };
  const statusFetches = new Map<
    string,
    { state: StatusFetchState; fiber: Fiber.Fiber<void, GitCommandError> }
  >();
  const statusFetchProcesses = yield* Semaphore.make(4);
  const executeRaw: GitVcsDriver.GitVcsDriver["Service"]["execute"] = Effect.fnUntraced(
    function* (input) {
      const commandInput = {
        ...input,
        args: [...input.args],
      } as const;
      const timeoutMs = input.timeoutMs === undefined ? DEFAULT_TIMEOUT_MS : input.timeoutMs;
      const maxOutputBytes = input.maxOutputBytes ?? DEFAULT_MAX_OUTPUT_BYTES;
      const appendTruncationMarker = input.appendTruncationMarker ?? false;
      const runGitCommand = Effect.fn("runGitCommand")(function* (watch: GitStallWatch | null) {
        const watchLine = (
          onLine: ((line: string) => Effect.Effect<void, never>) | undefined,
        ): ((line: string) => Effect.Effect<void, never>) | undefined =>
          watch === null
            ? onLine
            : (line) =>
                onLine ? Effect.andThen(watch.touch(line), onLine(line)) : watch.touch(line);
        const trace2Monitor = yield* createTrace2Monitor(commandInput, input.progress).pipe(
          Effect.provideService(Path.Path, path),
          Effect.provideService(FileSystem.FileSystem, fileSystem),
          Effect.mapError(
            (cause) =>
              new GitCommandError({
                ...gitCommandContext(commandInput),
                detail: "Failed to create Git trace monitor.",
                cause,
              }),
          ),
        );
        const baseEnv = {
          ...process.env,
          ...unsetInheritedRepositoryEnv(process.env, hostPlatform),
          // Concurrent status polls must not take index.lock to save refreshed indexes.
          GIT_OPTIONAL_LOCKS: "0",
          ...input.env,
          ...trace2Monitor.env,
        };
        const env = { ...baseEnv, ...serverGitConfigEnv(baseEnv, hostPlatform) };
        const spawnEnv = { ...env, ...windowsLongPathConfigEnv(hostPlatform, env) };
        const resolved = yield* resolveSpawnCommand("git", [], { env: spawnEnv });
        const spawnError = (cause: unknown) =>
          new GitCommandError({
            ...gitCommandContext(commandInput),
            detail: "Failed to spawn Git process.",
            cause,
          });
        // cmd wrappers truncate multiline commits; leave git.cmd handling to Node lookup.
        const executable = resolved.shell ? "git" : resolved.command;
        const child = yield* commandSpawner
          .spawn(
            ChildProcess.make(executable, commandInput.args, {
              cwd: commandInput.cwd,
              env: spawnEnv,
              forceKillAfter: input.forceKillAfterMs ?? 1_000,
              ...(runsGitWithoutConsole(hostPlatform, executable, commandInput.args)
                ? { detached: true, windowsHide: true }
                : {}),
            }),
          )
          .pipe(
            Effect.mapError(spawnError),
            // Synchronous spawn throws (such as E2BIG) arrive as defects.
            Effect.catchDefect((cause) => Effect.fail(spawnError(cause))),
          );
        const [stdout, stderr, exitCode] = yield* Effect.all(
          [
            collectOutput(
              commandInput,
              child.stdout,
              maxOutputBytes,
              appendTruncationMarker,
              watchLine(input.progress?.onStdoutLine),
              input.keepLineCallbacksAfterTruncation,
            ),
            collectOutput(
              commandInput,
              child.stderr,
              maxOutputBytes,
              appendTruncationMarker,
              watchLine(input.progress?.onStderrLine),
              input.keepLineCallbacksAfterTruncation,
            ),
            child.exitCode.pipe(
              Effect.mapError(
                (cause) =>
                  new GitCommandError({
                    ...gitCommandContext(commandInput),
                    detail: "Failed to read Git process exit code.",
                    cause,
                  }),
              ),
            ),
            input.stdin === undefined
              ? Effect.void
              : Stream.run(Stream.encodeText(Stream.make(input.stdin)), child.stdin).pipe(
                  Effect.mapError(
                    (cause) =>
                      new GitCommandError({
                        ...gitCommandContext(commandInput),
                        detail: "Failed to write Git process input.",
                        cause,
                      }),
                  ),
                ),
          ],
          { concurrency: "unbounded" },
        ).pipe(Effect.map(([stdout, stderr, exitCode]) => [stdout, stderr, exitCode] as const));
        yield* trace2Monitor.flush;
        if (!input.allowNonZeroExit && exitCode !== 0) {
          const reason = classifyGitFailure(stderr.text);
          return yield* new GitCommandError({
            ...gitCommandContext(commandInput),
            ...(reason === null ? {} : { reason }),
            detail: gitFailureDetail(reason),
            exitCode,
            stdoutLength: stdout.text.length,
            stderrLength: stderr.text.length,
          });
        }
        return {
          exitCode,
          stdout: stdout.text,
          stderr: stderr.text,
          stdoutTruncated: stdout.truncated,
          stderrTruncated: stderr.truncated,
        } satisfies GitVcsDriver.ExecuteGitResult;
      });
      if (input.stallTimeoutMs !== undefined) {
        return yield* withGitStallTimeout(
          input.stallTimeoutMs,
          (stall) =>
            new GitCommandError({
              ...gitCommandContext(commandInput),
              reason: "stalled",
              detail: describeGitStall(stall),
            }),
          (watch) => runGitCommand(watch).pipe(Effect.scoped),
        );
      }
      const execution = runGitCommand(null).pipe(Effect.scoped);
      if (timeoutMs === null) {
        return yield* execution;
      }
      return yield* execution.pipe(
        Effect.timeoutOption(timeoutMs),
        Effect.flatMap((result) =>
          Effect.fromOption(
            result,
            () =>
              new GitCommandError({
                ...gitCommandContext(commandInput),
                reason: "timed_out",
                detail: "Git command timed out.",
              }),
          ),
        ),
      );
    },
  );
  const execute: GitVcsDriver.GitVcsDriver["Service"]["execute"] = (input) =>
    executeRaw(input).pipe(
      withMetrics({
        counter: gitCommandsTotal,
        timer: gitCommandDuration,
        attributes: {
          operation: input.operation,
        },
      }),
      (execution) =>
        input.stallTimeoutMs !== undefined ||
        input.timeoutMs === null ||
        (input.timeoutMs ?? DEFAULT_TIMEOUT_MS) > DEFAULT_TIMEOUT_MS
          ? execution
          : gitProcesses.withPermits(1)(execution),
      Effect.withSpan(input.operation, {
        kind: "client",
        attributes: {
          "git.operation": input.operation,
          "git.cwd": input.cwd,
          "git.args_count": input.args.length,
        },
      }),
    );
  const sharedConfigRepository = (cwd: string) =>
    Effect.suspend(() => resolveRepositoryPaths(cwd)).pipe(
      Effect.map((repository) =>
        repository === null
          ? null
          : hostPlatform === "win32"
            ? repository.gitCommonDir.toLowerCase()
            : repository.gitCommonDir,
      ),
    );
  const executeGit = (
    operation: string,
    cwd: string,
    args: readonly string[],
    options: ExecuteGitOptions = {},
  ): Effect.Effect<GitVcsDriver.ExecuteGitResult, GitCommandError> =>
    runSharedConfigCommand({
      command: execute({
        operation,
        cwd,
        args,
        ...(options.stdin !== undefined ? { stdin: options.stdin } : {}),
        ...(options.env !== undefined ? { env: options.env } : {}),
        allowNonZeroExit: true,
        ...(options.timeoutMs !== undefined ? { timeoutMs: options.timeoutMs } : {}),
        ...(options.stallTimeoutMs !== undefined ? { stallTimeoutMs: options.stallTimeoutMs } : {}),
        ...(options.forceKillAfterMs !== undefined
          ? { forceKillAfterMs: options.forceKillAfterMs }
          : {}),
        ...(options.maxOutputBytes !== undefined ? { maxOutputBytes: options.maxOutputBytes } : {}),
        ...(options.appendTruncationMarker !== undefined
          ? { appendTruncationMarker: options.appendTruncationMarker }
          : {}),
        ...(options.keepLineCallbacksAfterTruncation !== undefined
          ? { keepLineCallbacksAfterTruncation: options.keepLineCallbacksAfterTruncation }
          : {}),
        ...(options.progress ? { progress: options.progress } : {}),
      }),
      repository: sharedConfigRepository(cwd),
      write: options.writesSharedConfig === true,
      retry: options.retryConfigLock === true,
    }).pipe(
      Effect.flatMap((result) => {
        if (options.allowNonZeroExit || result.exitCode === 0) {
          return Effect.succeed(result);
        }
        const reason = classifyGitFailure(result.stderr);
        return Effect.fail(
          new GitCommandError({
            ...gitCommandContext({ operation, cwd, args }),
            ...(reason === null ? {} : { reason }),
            detail: options.fallbackErrorDetail ?? gitFailureDetail(reason),
            ...(result.exitCode === null ? {} : { exitCode: result.exitCode }),
            stdoutLength: result.stdout.length,
            stderrLength: result.stderr.length,
          }),
        );
      }),
    );
  const executeGitWithStableDiagnostics = (
    operation: string,
    cwd: string,
    args: readonly string[],
    options: ExecuteGitOptions = {},
  ): Effect.Effect<GitVcsDriver.ExecuteGitResult, GitCommandError> =>
    executeGit(operation, cwd, args, {
      ...options,
      env: {
        ...options.env,
        // English diagnostics without overriding LC_CTYPE, which hooks inherit.
        LANGUAGE: "C",
      },
    });

  const runGit = (
    operation: string,
    cwd: string,
    args: readonly string[],
    options: ExecuteGitOptions = {},
  ): Effect.Effect<void, GitCommandError> =>
    executeGit(operation, cwd, args, options).pipe(Effect.asVoid);

  const runGitStdout = (
    operation: string,
    cwd: string,
    args: readonly string[],
    allowNonZeroExit = false,
  ): Effect.Effect<string, GitCommandError> =>
    executeGit(operation, cwd, args, { allowNonZeroExit }).pipe(
      Effect.map((result) => result.stdout),
    );

  // Pre-2.36 Git rejects worktree list -z; normalize its line fallback to NUL records.
  const executeWorktreeList = Effect.fn("executeWorktreeList")(function* (
    operation: string,
    cwd: string,
    gitArgs: readonly string[],
    options: ExecuteGitOptions = {},
  ) {
    const args = [...gitArgs, "worktree", "list", "--porcelain"];
    const result = yield* executeGit(operation, cwd, [...args, "-z"], {
      ...options,
      allowNonZeroExit: true,
    });
    if (result.exitCode === 0) return result;
    const lineResult = yield* executeGit(operation, cwd, args, options);
    return { ...lineResult, stdout: worktreeListLinesToFields(lineResult.stdout) };
  });

  const runGitStdoutWithOptions = (
    operation: string,
    cwd: string,
    args: readonly string[],
    options: ExecuteGitOptions = {},
  ): Effect.Effect<string, GitCommandError> =>
    executeGit(operation, cwd, args, options).pipe(
      Effect.map((result) =>
        result.stdoutTruncated ? `${result.stdout}${OUTPUT_TRUNCATED_MARKER}` : result.stdout,
      ),
    );

  const branchExists = (cwd: string, refName: string): Effect.Effect<boolean, GitCommandError> =>
    executeGit(
      "GitVcsDriver.branchExists",
      cwd,
      ["show-ref", "--verify", "--quiet", `refs/heads/${refName}`],
      {
        allowNonZeroExit: true,
        timeoutMs: 5_000,
      },
    ).pipe(Effect.map((result) => result.exitCode === 0));

  const resolveAvailableBranchName = Effect.fn("resolveAvailableBranchName")(function* (
    cwd: string,
    requestedBranch: string,
  ) {
    const { stdout } = yield* executeGit(
      "GitVcsDriver.resolveAvailableBranchName",
      cwd,
      ["for-each-ref", "--format=%(refname:strip=2)", "refs/heads/"],
      { maxOutputBytes: 16 * 1024 * 1024 },
    );
    const branches = new Set(
      stdout
        .split("\n")
        .filter(Boolean)
        .map((name) => name.toLowerCase()),
    );
    const blockedNames = new Set(branches);
    for (const branch of branches) {
      const parts = branch.split("/");
      for (let i = 1; i < parts.length; i++) blockedNames.add(parts.slice(0, i).join("/"));
    }
    const segments = requestedBranch.split("/");
    const blockedByParent = segments.some(
      (_, i) => i > 0 && branches.has(segments.slice(0, i).join("/").toLowerCase()),
    );
    const desiredBranch = blockedByParent ? segments.join("-") : requestedBranch;
    if (!blockedNames.has(desiredBranch.toLowerCase())) {
      return desiredBranch;
    }

    for (let suffix = 1; suffix <= 100; suffix += 1) {
      const candidate = `${desiredBranch}-${suffix}`;
      if (!blockedNames.has(candidate.toLowerCase())) {
        return candidate;
      }
    }

    return yield* new GitCommandError({
      ...gitCommandContext({
        operation: "GitVcsDriver.renameBranch",
        cwd,
        args: ["branch", "-m", "--", desiredBranch],
      }),
      detail: `Could not find an available branch name for '${desiredBranch}'.`,
    });
  });

  // `--abbrev-ref` prints `remotes/origin/<name>` when a local `origin/<name>` branch exists.
  const readCurrentUpstreamRef = Effect.fn("readCurrentUpstreamRef")(function* (cwd: string) {
    const upstreamRef = yield* runGitStdout(
      "GitVcsDriver.resolveCurrentUpstream",
      cwd,
      ["rev-parse", "--symbolic-full-name", "@{upstream}"],
      true,
    ).pipe(
      Effect.map((stdout) => trimAsciiWhitespace(stdout).replace(/^refs\/(?:remotes|heads)\//, "")),
    );

    if (upstreamRef.length === 0 || upstreamRef === "@{upstream}") {
      return null;
    }
    return upstreamRef;
  });

  const resolveCurrentUpstream = Effect.fn("resolveCurrentUpstream")(function* (
    cwd: string,
    knownUpstreamRef?: string,
  ) {
    const upstreamRef = knownUpstreamRef ?? (yield* readCurrentUpstreamRef(cwd));
    if (upstreamRef === null) {
      return null;
    }

    const remoteNames = yield* runGitStdout("GitVcsDriver.listRemoteNames", cwd, ["remote"]).pipe(
      Effect.map(parseRemoteNames),
      Effect.orElseSucceed((): ReadonlyArray<string> => []),
    );
    return (
      parseUpstreamRefWithRemoteNames(upstreamRef, remoteNames) ??
      parseUpstreamRefByFirstSeparator(upstreamRef)
    );
  });

  const fetchRemoteForStatus = Effect.fn("GitVcsDriver.fetchRemoteForStatus.wait")(function* (
    gitCommonDir: string,
    remoteName: string,
  ) {
    const fetchCwd =
      path.basename(gitCommonDir) === ".git" ? path.dirname(gitCommonDir) : gitCommonDir;
    const isolatedFetch = makeIsolatedStatusFetch({
      gitCommonDir,
      remoteName,
      fetchCwd,
      path,
      fileSystem,
      hostPlatform,
      executeGit,
      runGitStdout,
      timeout: STATUS_UPSTREAM_FETCH_TIMEOUT,
      refreshEnv: STATUS_UPSTREAM_REFRESH_ENV,
    });
    const key = `${gitCommonDir}\0${remoteName}`;
    const failure = statusRemoteRefreshFailures.get(key);
    if (failure && (yield* Clock.currentTimeMillis) < failure.retryAt) return;
    const fiber = yield* Effect.uninterruptible(
      Effect.gen(function* () {
        const pending = statusFetches.get(key);
        if (pending) return pending.fiber;
        if (statusFetches.size >= STATUS_FETCH_MAX_PENDING) {
          yield* Effect.logWarning("Background Git fetch admission limit reached");
          return yield* new GitCommandError({
            operation: "GitVcsDriver.fetchRemoteForStatus",
            command: "git fetch",
            cwd: fetchCwd,
            detail: "Too many background Git fetches are pending.",
          });
        }
        const state: StatusFetchState = {
          phase: "queued",
          claimed: yield* Deferred.make<void>(),
          finished: yield* Deferred.make<boolean>(),
        };
        // Frequent poll deadlines and disconnected clients must not interrupt a
        // healthy writer. A separate safety limit prevents a hung transport from
        // occupying its worker slot indefinitely.
        const fetch = isolatedFetch.pipe(
          Effect.tap(() =>
            Effect.sync(() => {
              statusRemoteRefreshFailures.delete(key);
            }),
          ),
          Effect.tapError(() => recordStatusRemoteRefreshFailure(key)),
          Effect.tapCause((cause) => Effect.logWarning("Background Git fetch failed", cause)),
        );
        const started = yield* Effect.raceFirst(
          Effect.uninterruptibleMask((restore) =>
            Effect.gen(function* () {
              if (state.phase !== "queued") return false;
              state.phase = "running";
              yield* restore(fetch);
              return true;
            }),
          ).pipe(statusFetchProcesses.withPermits(1)),
          Deferred.await(state.claimed).pipe(Effect.as(false)),
        ).pipe(
          Effect.flatMap((completed) =>
            completed
              ? Effect.void
              : Deferred.await(state.finished).pipe(
                  Effect.flatMap((succeeded) =>
                    succeeded ? Effect.void : fetch.pipe(statusFetchProcesses.withPermits(1)),
                  ),
                ),
          ),
          Effect.onExit(() =>
            Effect.sync(() => {
              if (statusFetches.get(key)?.state === state) statusFetches.delete(key);
            }),
          ),
          Effect.forkIn(serviceScope, { startImmediately: false, uninterruptible: false }),
        );
        statusFetches.set(key, { state, fiber: started });
        return started;
      }),
    );
    yield* Effect.annotateCurrentSpan("statusFetch.joining", true);
    const result = yield* Fiber.join(fiber).pipe(
      Effect.timeoutOption(STATUS_UPSTREAM_REFRESH_TIMEOUT),
    );
    if (Option.isNone(result)) {
      yield* Effect.logDebug(
        "Background Git fetch is still running; using the last fetched references.",
      );
    }
  });

  const readCurrentBranch = (operation: string, cwd: string) =>
    executeGit(operation, cwd, ["symbolic-ref", "--quiet", "HEAD"], {
      timeoutMs: 5_000,
      allowNonZeroExit: true,
    }).pipe(
      Effect.map((result) => (result.exitCode === 0 ? branchNameFromHeadRef(result.stdout) : null)),
    );

  const resolveRepositoryPathsUncached = Effect.fn("resolveRepositoryPathsUncached")(function* (
    cwd: string,
  ) {
    // Git reports relative paths from the physical cwd, which can differ from a symlink.
    const commonDirResult = yield* executeGitWithStableDiagnostics(
      "GitVcsDriver.resolveRepositoryPaths.commonDir",
      cwd,
      ["rev-parse", "--git-common-dir"],
      {
        timeoutMs: 5_000,
        allowNonZeroExit: true,
      },
    );
    if (commonDirResult.exitCode !== 0) {
      const stderr = commonDirResult.stderr.trim();
      if (isNonRepositoryGitStderr(stderr)) {
        return null;
      }
      return yield* new GitCommandError({
        ...gitCommandContext({
          operation: "GitVcsDriver.resolveRepositoryPaths.commonDir",
          cwd,
          args: ["rev-parse", "--git-common-dir"],
        }),
        detail: "Failed to resolve the Git common directory.",
        exitCode: commonDirResult.exitCode,
        stdoutLength: commonDirResult.stdout.length,
        stderrLength: commonDirResult.stderr.length,
      });
    }

    const commonDirOutput = commonDirResult.stdout.replace(/\n$/, "");
    const physicalCwd = yield* fileSystem.realPath(cwd).pipe(Effect.orElseSucceed(() => cwd));
    const resolvedGitCommonDir = path.isAbsolute(commonDirOutput)
      ? path.normalize(commonDirOutput)
      : path.resolve(physicalCwd, commonDirOutput);
    const gitCommonDir = yield* fileSystem
      .realPath(resolvedGitCommonDir)
      .pipe(Effect.orElseSucceed(() => resolvedGitCommonDir));
    const [worktreeRootResult, currentBranchResult] = yield* Effect.all(
      [
        executeGit(
          "GitVcsDriver.resolveRepositoryPaths.worktreeRoot",
          cwd,
          ["rev-parse", "--show-toplevel"],
          {
            timeoutMs: 5_000,
            allowNonZeroExit: true,
          },
        ),
        executeGit(
          "GitVcsDriver.resolveRepositoryPaths.currentBranch",
          cwd,
          ["symbolic-ref", "--quiet", "HEAD"],
          {
            timeoutMs: 5_000,
            allowNonZeroExit: true,
          },
        ),
      ],
      { concurrency: 2 },
    );
    // Git terminates --show-toplevel with exactly one "\n" on every platform (stdout is
    // binary mode on Windows). Whitespace before it belongs to the path and must survive,
    // because this root becomes the editor target for every repository-relative status path.
    const worktreeRootOutput = worktreeRootResult.stdout.endsWith("\n")
      ? worktreeRootResult.stdout.slice(0, -1)
      : worktreeRootResult.stdout;
    const worktreeRoot =
      worktreeRootResult.exitCode === 0 && worktreeRootOutput.length > 0
        ? path.normalize(
            path.isAbsolute(worktreeRootOutput)
              ? worktreeRootOutput
              : path.resolve(cwd, worktreeRootOutput),
          )
        : null;
    // Git reports physical roots, so resolve project aliases before comparing.
    const isAtRepositoryRoot =
      worktreeRoot === null
        ? undefined
        : yield* fileSystem.realPath(cwd).pipe(
            Effect.map((physicalCwd) => path.relative(worktreeRoot, physicalCwd) === ""),
            Effect.orElseSucceed(() => undefined),
          );

    const currentBranch =
      currentBranchResult.exitCode === 0 ? branchNameFromHeadRef(currentBranchResult.stdout) : null;
    return {
      gitCommonDir,
      worktreeRoot,
      isAtRepositoryRoot,
      currentBranch,
    } satisfies GitRepositoryPaths;
  });

  const repositoryPathsCache = yield* Cache.makeWith(
    (cwd: string) => resolveRepositoryPathsUncached(cwd),
    {
      capacity: REPOSITORY_PATHS_CACHE_CAPACITY,
      timeToLive: Exit.match({
        onSuccess: (repositoryPaths) =>
          repositoryPaths === null ? NON_REPOSITORY_PATHS_CACHE_TTL : REPOSITORY_PATHS_CACHE_TTL,
        onFailure: () => Duration.zero,
      }),
    },
  );
  const repositoryPathsRefreshCache = yield* Cache.makeWith(
    (cwd: string) =>
      Cache.invalidate(repositoryPathsCache, cwd).pipe(
        Effect.andThen(Cache.get(repositoryPathsCache, cwd)),
      ),
    {
      capacity: REPOSITORY_PATHS_CACHE_CAPACITY,
      timeToLive: Exit.match({
        onSuccess: (repositoryPaths) =>
          repositoryPaths === null
            ? NON_REPOSITORY_PATHS_CACHE_TTL
            : REPOSITORY_PATHS_REFRESH_COALESCE_TTL,
        onFailure: () => Duration.zero,
      }),
    },
  );
  const normalizeRepositoryPathsCacheKey = (cwd: string) => path.normalize(path.resolve(cwd));
  const resolveRepositoryPaths = (cwd: string, refresh = false) => {
    const cacheKey = normalizeRepositoryPathsCacheKey(cwd);
    return Cache.get(refresh ? repositoryPathsRefreshCache : repositoryPathsCache, cacheKey);
  };

  const defaultBranchCache = yield* Cache.makeWith(
    (gitCommonDir: string) =>
      Effect.gen(function* () {
        const path = yield* Path.Path;
        const fetchCwd =
          path.basename(gitCommonDir) === ".git" ? path.dirname(gitCommonDir) : gitCommonDir;
        return yield* resolvePrimaryDefaultBranch(
          fetchCwd,
          ["--git-dir", gitCommonDir],
          executeGit,
        );
      }),
    {
      capacity: 2_048,
      timeToLive: Exit.match({
        onSuccess: () => STATUS_DEFAULT_BRANCH_CACHE_TTL,
        onFailure: () => Duration.zero,
      }),
    },
  );
  const primaryRemoteExistsCache = yield* Cache.makeWith(
    (gitCommonDir: string) =>
      Effect.gen(function* () {
        const path = yield* Path.Path;
        const fetchCwd =
          path.basename(gitCommonDir) === ".git" ? path.dirname(gitCommonDir) : gitCommonDir;
        return yield* executeGit(
          "GitVcsDriver.statusDetails.primaryRemoteExists",
          fetchCwd,
          ["--git-dir", gitCommonDir, "remote"],
          { allowNonZeroExit: true },
        ).pipe(Effect.map((result) => result.exitCode === 0 && result.stdout.trim().length > 0));
      }),
    {
      capacity: 2_048,
      timeToLive: Exit.match({
        onSuccess: (exists) => (exists ? STATUS_ORIGIN_EXISTS_CACHE_TTL : Duration.zero),
        onFailure: () => Duration.zero,
      }),
    },
  );
  const invalidateStatusStaticCaches = Effect.fn("GitVcsDriverCore.invalidateStatusStaticCaches")(
    function* (cwd: string) {
      const repositoryPaths = yield* resolveRepositoryPathsUncached(cwd).pipe(
        Effect.catchTags({ GitCommandError: () => Effect.succeed(null) }),
      );
      const cacheKey = repositoryPaths?.gitCommonDir ?? normalizeRepositoryPathsCacheKey(cwd);
      yield* Cache.invalidate(defaultBranchCache, cacheKey);
      yield* Cache.invalidate(primaryRemoteExistsCache, cacheKey);
    },
  );

  const resolveGitCommonDir = Effect.fn("resolveGitCommonDir")(function* (cwd: string) {
    const repositoryPaths = yield* resolveRepositoryPaths(cwd);
    if (repositoryPaths !== null) {
      return repositoryPaths.gitCommonDir;
    }
    return yield* new GitCommandError({
      ...gitCommandContext({
        operation: "GitVcsDriver.resolveGitCommonDir",
        cwd,
        args: ["rev-parse", "--git-common-dir"],
      }),
      detail: "Cannot resolve a Git common directory outside a repository.",
    });
  });

  const statusRemoteRefreshFailures = new Map<string, { count: number; retryAt: number }>();
  const statusRemoteRefreshFailureKey = (cacheKey: StatusRemoteRefreshCacheKey) =>
    `${cacheKey.gitCommonDir}\0${cacheKey.remoteName}`;
  const recordStatusRemoteRefreshFailure = Effect.fn(
    "GitVcsDriver.recordStatusRemoteRefreshFailure",
  )(function* (key: string) {
    const nextCount = (statusRemoteRefreshFailures.get(key)?.count ?? 0) + 1;
    const now = yield* Clock.currentTimeMillis;
    statusRemoteRefreshFailures.delete(key);
    statusRemoteRefreshFailures.set(key, {
      count: nextCount,
      retryAt: now + Duration.toMillis(statusUpstreamRefreshFailureCooldown(nextCount)),
    });
    if (statusRemoteRefreshFailures.size > STATUS_UPSTREAM_REFRESH_CACHE_CAPACITY) {
      const oldestKey = statusRemoteRefreshFailures.keys().next().value;
      if (oldestKey !== undefined) {
        statusRemoteRefreshFailures.delete(oldestKey);
      }
    }
  });
  const refreshStatusRemoteCacheEntry = Effect.fn("refreshStatusRemoteCacheEntry")(function* (
    cacheKey: StatusRemoteRefreshCacheKey,
  ) {
    return yield* fetchRemoteForStatus(cacheKey.gitCommonDir, cacheKey.remoteName).pipe(
      Effect.as(true as const),
    );
  });

  const statusRemoteRefreshCache = yield* Cache.makeWith(refreshStatusRemoteCacheEntry, {
    capacity: STATUS_UPSTREAM_REFRESH_CACHE_CAPACITY,
    // Cache/back off failed fetches while status uses old refs; repeated mounts must not cause subprocess storms.
    timeToLive: (exit, cacheKey) =>
      Exit.isSuccess(exit)
        ? STATUS_UPSTREAM_REFRESH_INTERVAL
        : statusUpstreamRefreshFailureCooldown(
            statusRemoteRefreshFailures.get(statusRemoteRefreshFailureKey(cacheKey))?.count ?? 1,
          ),
  });

  const refreshStatusUpstreamIfStale = Effect.fn("refreshStatusUpstreamIfStale")(function* (
    cwd: string,
    knownHeadRef?: string,
  ) {
    if (Duration.isZero(yield* automaticFetchInterval)) return undefined;
    const headRef =
      knownHeadRef ??
      (yield* runGitStdout(
        "GitVcsDriver.refreshStatusUpstreamIfStale.headRef",
        cwd,
        ["symbolic-ref", "--quiet", "HEAD"],
        true,
      ).pipe(Effect.map(trimAsciiWhitespace)));
    if (headRef.length === 0) return undefined;
    const upstreamRemote = yield* executeGit(
      "GitVcsDriver.refreshStatusUpstreamIfStale.upstreamRemote",
      cwd,
      ["for-each-ref", "--format=%(upstream:remotename)", headRef],
      { allowNonZeroExit: true },
    );
    if (upstreamRemote.exitCode !== 0) return undefined;
    const remoteName = trimAsciiWhitespace(upstreamRemote.stdout);
    // Empty means no upstream; `.` means the upstream is a local branch.
    if (remoteName.length === 0 || remoteName === ".") return remoteName;
    const gitCommonDir = yield* resolveGitCommonDir(cwd);
    yield* Cache.get(
      statusRemoteRefreshCache,
      new StatusRemoteRefreshCacheKey({ gitCommonDir, remoteName }),
    ).pipe(Effect.ignore);
    yield* awaitStatusFetch(statusFetches.get(`${gitCommonDir}\0${remoteName}`)?.fiber);
    return remoteName;
  });

  const resolveDefaultBranchName = (
    cwd: string,
    remoteName: string,
    gitDirArgs: readonly string[] = [],
  ): Effect.Effect<string | null, GitCommandError> =>
    executeGit(
      "GitVcsDriver.resolveDefaultBranchName",
      cwd,
      [...gitDirArgs, ...remoteHeadRefArgs(remoteName)],
      { allowNonZeroExit: true },
    ).pipe(
      Effect.map((result) =>
        result.exitCode === 0
          ? parseDefaultBranchFromRemoteHeadRef(result.stdout, remoteName)
          : null,
      ),
    );

  const remoteBranchExists: GitVcsDriver.GitVcsDriver["Service"]["remoteBranchExists"] = (input) =>
    executeGit(
      "GitVcsDriver.remoteBranchExists",
      input.cwd,
      ["show-ref", "--verify", "--quiet", `refs/remotes/${input.remoteName}/${input.refName}`],
      {
        allowNonZeroExit: true,
      },
    ).pipe(Effect.map((result) => result.exitCode === 0));

  const remoteExists: GitVcsDriver.GitVcsDriver["Service"]["remoteExists"] = (input) =>
    executeGit(
      "GitVcsDriver.remoteExists",
      input.cwd,
      ["remote", "get-url", "--", input.remoteName],
      {
        allowNonZeroExit: true,
      },
    ).pipe(Effect.map((result) => result.exitCode === 0));

  const originRemoteExists = (cwd: string): Effect.Effect<boolean, GitCommandError> =>
    remoteExists({ cwd, remoteName: "origin" });

  const listRemoteNames = (cwd: string): Effect.Effect<ReadonlyArray<string>, GitCommandError> =>
    runGitStdout("GitVcsDriver.listRemoteNames", cwd, ["remote"]).pipe(
      Effect.map(parseRemoteNamesInGitOrder),
    );

  const hasAnyRemote = (cwd: string) =>
    resolveRepositoryPaths(cwd).pipe(
      Effect.orElseSucceed(() => null),
      Effect.flatMap((paths) =>
        paths === null
          ? listRemoteNames(cwd).pipe(Effect.map((names) => names.length > 0))
          : Cache.get(primaryRemoteExistsCache, paths.gitCommonDir),
      ),
    );
  const findPrimaryRemoteName = Effect.fn("resolvePrimaryRemoteName")(function* (cwd: string) {
    if (!(yield* hasAnyRemote(cwd))) return null;
    if (yield* originRemoteExists(cwd)) {
      return "origin";
    }
    const [firstRemote] = yield* listRemoteNames(cwd);
    return firstRemote ?? null;
  });

  const resolvePrimaryRemoteName = (cwd: string) =>
    findPrimaryRemoteName(cwd).pipe(
      Effect.filterOrFail(
        (remoteName): remoteName is string => remoteName !== null,
        () =>
          new GitCommandError({
            ...gitCommandContext({
              operation: "GitVcsDriver.resolvePrimaryRemoteName",
              cwd,
              args: ["remote"],
            }),
            detail: "No git remote is configured for this repository.",
          }),
      ),
    );

  const resolveConfiguredPushRemoteName = Effect.fn("resolveConfiguredPushRemoteName")(function* (
    cwd: string,
    refName: string,
  ) {
    const branchPushRemote = yield* runGitStdout(
      "GitVcsDriver.resolvePushRemoteName.branchPushRemote",
      cwd,
      ["config", "--get", `branch.${refName}.pushRemote`],
      true,
    ).pipe(Effect.map(trimAsciiWhitespace));
    if (branchPushRemote.length > 0) {
      return branchPushRemote;
    }

    const pushDefaultRemote = yield* runGitStdout(
      "GitVcsDriver.resolvePushRemoteName.remotePushDefault",
      cwd,
      ["config", "--get", "remote.pushDefault"],
      true,
    ).pipe(Effect.map(trimAsciiWhitespace));
    return pushDefaultRemote.length > 0 ? pushDefaultRemote : null;
  });

  const resolvePushRemoteName = Effect.fn("resolvePushRemoteName")(function* (
    cwd: string,
    refName: string,
    fallbackRemoteName: string | null = null,
  ) {
    const configuredRemote = yield* resolveConfiguredPushRemoteName(cwd, refName);
    if (configuredRemote) {
      return configuredRemote;
    }

    return (
      fallbackRemoteName ??
      (yield* resolvePrimaryRemoteName(cwd).pipe(Effect.orElseSucceed(() => null)))
    );
  });

  const remoteRefContainsHead = makeRemoteRefContainsHead(executeGit);

  const ensureRemote: GitVcsDriver.GitVcsDriver["Service"]["ensureRemote"] = Effect.fn(
    "ensureRemote",
  )(function* (input) {
    const preferredName = sanitizeRemoteName(input.preferredName);
    const normalizedTargetUrl = sourceControlDefinitions.repositoryKeyFromRemote(input.url);
    const listRemoteFetchUrls = runGitStdout(
      "GitVcsDriver.ensureRemote.listRemoteUrls",
      input.cwd,
      ["remote", "-v"],
    ).pipe(Effect.map((stdout) => parseRemoteFetchUrls(stdout)));
    const remoteFetchUrls = yield* listRemoteFetchUrls;

    for (const [remoteName, remoteUrl] of remoteFetchUrls.entries()) {
      if (sourceControlDefinitions.repositoryKeyFromRemote(remoteUrl) === normalizedTargetUrl) {
        return remoteName;
      }
    }

    let remoteName = preferredName;
    let suffix = 1;
    while (remoteFetchUrls.has(remoteName)) {
      remoteName = `${preferredName}-${suffix}`;
      suffix += 1;
    }

    return yield* executeGitWithStableDiagnostics(
      "GitVcsDriver.ensureRemote.add",
      input.cwd,
      ["remote", "add", "--", remoteName, input.url],
      { writesSharedConfig: true, retryConfigLock: true },
    ).pipe(
      Effect.as(remoteName),
      Effect.catch((error) =>
        listRemoteFetchUrls.pipe(
          Effect.flatMap((current) => {
            const added = Array.from(current).find(
              ([, url]) =>
                sourceControlDefinitions.repositoryKeyFromRemote(url) === normalizedTargetUrl,
            )?.[0];
            return added === undefined ? Effect.fail(error) : Effect.succeed(added);
          }),
        ),
      ),
    );
  });

  const resolveComparisonBaseRef = Effect.fn("resolveComparisonBaseRef")(function* (
    cwd: string,
    baseRef: string,
  ) {
    const comparisonRef =
      baseRef.startsWith("refs/heads/") || baseRef.startsWith("refs/remotes/")
        ? baseRef
        : baseRef.includes("/") && !baseRef.startsWith("refs/")
          ? `refs/remotes/${baseRef}`
          : null;
    if (comparisonRef === null) return null;
    const resolved = yield* executeGit(
      "GitVcsDriver.resolveComparisonBaseRef",
      cwd,
      ["show-ref", "--verify", "--quiet", comparisonRef],
      { allowNonZeroExit: true },
    );
    return resolved.exitCode === 0 ? { baseRef, comparisonRef } : null;
  });

  // Tracking may point to a different remote than the primary one. Resolve its
  // full ref so a similarly named local branch or tag cannot shadow it.
  const resolveTrackedRemoteBaseRef = Effect.fn("resolveTrackedRemoteBaseRef")(function* (
    cwd: string,
    refName: string,
  ) {
    const upstream = yield* executeGit(
      "GitVcsDriver.resolveTrackedRemoteBaseRef",
      cwd,
      ["rev-parse", "--symbolic-full-name", `${refName}@{upstream}`],
      { allowNonZeroExit: true },
    );
    const comparisonRef = trimAsciiWhitespace(upstream.stdout);
    if (upstream.exitCode !== 0 || !comparisonRef.startsWith("refs/remotes/")) return null;
    return { baseRef: comparisonRef.slice("refs/remotes/".length), comparisonRef };
  });

  const resolveBaseBranchForNoUpstream = Effect.fn("resolveBaseBranchForNoUpstream")(function* (
    cwd: string,
    refName: string,
    options?: {
      readonly allowRemoteOfCurrent?: boolean;
      readonly knownOriginDefaultBranch?: string | null;
    },
  ) {
    const configuredBaseRef = yield* readConfigValue(cwd, `branch.${refName}.t3-merge-base-ref`);
    if (
      configuredBaseRef?.startsWith("refs/heads/") ||
      configuredBaseRef?.startsWith("refs/remotes/")
    ) {
      const base = yield* resolveComparisonBaseRef(cwd, configuredBaseRef);
      if (base !== null) {
        const shortRef = configuredBaseRef.replace(/^refs\/remotes\//, "");
        return {
          ...base,
          baseRef: (yield* branchExists(cwd, shortRef)) ? configuredBaseRef : shortRef,
        };
      }
    }

    const configuredBaseBranch = (yield* readBranchBase(cwd, refName)) ?? "";
    const configuredBase = yield* resolveComparisonBaseRef(cwd, configuredBaseBranch);
    if (
      configuredBase !== null &&
      configuredBaseBranch.includes("/") &&
      !configuredBaseBranch.startsWith("refs/") &&
      (yield* branchExists(cwd, configuredBaseBranch))
    ) {
      const comparisonRef = `refs/heads/${configuredBaseBranch}`;
      return { baseRef: comparisonRef, comparisonRef };
    }
    if (configuredBase !== null) return configuredBase;
    if (configuredBaseBranch.length > 0 && configuredBaseBranch !== refName) {
      const trackedBase = yield* resolveTrackedRemoteBaseRef(cwd, configuredBaseBranch);
      if (trackedBase !== null) return trackedBase;
    }
    const primaryRemoteName = yield* resolvePrimaryRemoteName(cwd).pipe(
      Effect.orElseSucceed(() => null),
    );
    const candidates = [
      Effect.succeed(configuredBaseBranch),
      primaryRemoteName === null
        ? Effect.succeed(null)
        : primaryRemoteName === "origin" && options?.knownOriginDefaultBranch != null
          ? Effect.succeed(options.knownOriginDefaultBranch)
          : resolveDefaultBranchName(cwd, primaryRemoteName),
      ...DEFAULT_BASE_BRANCH_CANDIDATES.map(Effect.succeed),
    ];

    for (const readCandidate of candidates) {
      const candidate = yield* readCandidate;
      if (!candidate) {
        continue;
      }

      const remotePrefix =
        primaryRemoteName && primaryRemoteName !== "origin" ? `${primaryRemoteName}/` : null;
      const normalizedCandidate = candidate.startsWith("origin/")
        ? candidate.slice("origin/".length)
        : remotePrefix && candidate.startsWith(remotePrefix)
          ? candidate.slice(remotePrefix.length)
          : candidate;
      if (normalizedCandidate.length === 0) {
        continue;
      }
      if (normalizedCandidate === refName) {
        if (options?.allowRemoteOfCurrent) {
          const trackedRemoteBase = yield* resolveTrackedRemoteBaseRef(cwd, refName);
          if (trackedRemoteBase !== null) return trackedRemoteBase;
          if (
            primaryRemoteName &&
            (yield* remoteBranchExists({
              cwd,
              remoteName: primaryRemoteName,
              refName: normalizedCandidate,
            }))
          ) {
            return {
              baseRef: `${primaryRemoteName}/${normalizedCandidate}`,
              comparisonRef: `refs/remotes/${primaryRemoteName}/${normalizedCandidate}`,
            };
          }
        }
        continue;
      }

      if (
        primaryRemoteName &&
        (yield* remoteBranchExists({
          cwd,
          remoteName: primaryRemoteName,
          refName: normalizedCandidate,
        }))
      ) {
        return {
          baseRef: `${primaryRemoteName}/${normalizedCandidate}`,
          comparisonRef: `refs/remotes/${primaryRemoteName}/${normalizedCandidate}`,
        };
      }

      if (yield* branchExists(cwd, normalizedCandidate)) {
        return { baseRef: normalizedCandidate, comparisonRef: `refs/heads/${normalizedCandidate}` };
      }
    }

    return null;
  });

  const computeAheadCountAgainstBase = Effect.fn("computeAheadCountAgainstBase")(function* (
    cwd: string,
    refName: string,
    options?: { readonly knownOriginDefaultBranch: string | null },
  ) {
    const base = yield* resolveBaseBranchForNoUpstream(cwd, refName, options);
    if (!base) {
      return 0;
    }

    const result = yield* executeGit(
      "GitVcsDriver.computeAheadCountAgainstBase",
      cwd,
      ["rev-list", "--count", "--end-of-options", `${base.comparisonRef}..HEAD`],
      { allowNonZeroExit: true },
    );
    if (result.exitCode !== 0) {
      return 0;
    }

    const parsed = Number.parseInt(result.stdout.trim(), 10);
    return Number.isFinite(parsed) ? Math.max(0, parsed) : 0;
  });

  const readStatusDetailsRemote = Effect.fn("readStatusDetailsRemote")(function* (
    cwd: string,
    refreshUpstream: boolean,
    includeAheadOfDefault = true,
  ) {
    const branchResult = yield* executeGitWithStableDiagnostics(
      "GitVcsDriver.statusDetailsRemote.branch",
      cwd,
      ["rev-parse", "--symbolic-full-name", "HEAD"],
      { allowNonZeroExit: true },
    ).pipe(
      Effect.catchTags({
        GitCommandError: (error) =>
          isMissingGitCwdError(error) ? Effect.succeed(null) : Effect.fail(error),
      }),
    );

    if (branchResult === null) {
      return NON_REPOSITORY_REMOTE_STATUS_DETAILS;
    }
    let branch: string | null;
    let headRef: string;
    if (branchResult.exitCode !== 0) {
      if (isNonRepositoryGitStderr(branchResult.stderr)) {
        return NON_REPOSITORY_REMOTE_STATUS_DETAILS;
      }
      if (!isUnbornHeadStderr(branchResult.stderr)) {
        return yield* new GitCommandError({
          ...gitCommandContext({
            operation: "GitVcsDriver.statusDetailsRemote.branch",
            cwd,
            args: ["rev-parse", "--symbolic-full-name", "HEAD"],
          }),
          detail: "Git branch lookup failed.",
          exitCode: branchResult.exitCode,
          stdoutLength: branchResult.stdout.length,
          stderrLength: branchResult.stderr.length,
        });
      }

      const branchValue = yield* runGitStdout(
        "GitVcsDriver.statusDetailsRemote.unbornBranch",
        cwd,
        ["symbolic-ref", "--quiet", "HEAD"],
      );
      branch = branchNameFromHeadRef(branchValue);
      // An unborn branch has no ref, so for-each-ref below cannot report its upstream.
      headRef = "";
    } else {
      branch = branchNameFromHeadRef(branchResult.stdout);
      headRef = trimAsciiWhitespace(branchResult.stdout);
    }
    let upstreamRemoteName: string | undefined;
    if (refreshUpstream) {
      // A detached HEAD prints `HEAD`, which has no upstream to refresh.
      yield* refreshStatusUpstreamIfStale(cwd, headRef.startsWith("refs/") ? headRef : "").pipe(
        Effect.map((remoteName) => {
          upstreamRemoteName = remoteName;
        }),
        Effect.catchTags({
          GitCommandError: (error) =>
            isMissingGitCwdError(error) ? Effect.void : Effect.fail(error),
        }),
        Effect.ignoreCause({ log: true }),
      );
    }
    // `%(upstream:remotename)` is empty exactly when `@{upstream}` does not resolve.
    const currentUpstreamRef =
      upstreamRemoteName === "" ? null : yield* readCurrentUpstreamRef(cwd);
    let upstreamRef = currentUpstreamRef;
    // Trimming a remote that starts with Unicode whitespace can leave a leading slash.
    if (currentUpstreamRef?.startsWith("/")) {
      upstreamRef = (yield* resolveCurrentUpstream(cwd, currentUpstreamRef))?.upstreamRef ?? null;
    }
    let aheadCount = 0;
    let behindCount = 0;

    if (upstreamRef) {
      const divergence = yield* executeGit(
        "GitVcsDriver.statusDetailsRemote.divergence",
        cwd,
        ["rev-list", "--left-right", "--count", "HEAD...@{upstream}"],
        { allowNonZeroExit: true },
      );
      if (divergence.exitCode === 0) {
        const [aheadRaw, behindRaw] = divergence.stdout.trim().split(/\s+/);
        const parsedAhead = Number.parseInt(aheadRaw ?? "0", 10);
        const parsedBehind = Number.parseInt(behindRaw ?? "0", 10);
        aheadCount = Number.isFinite(parsedAhead) ? Math.max(0, parsedAhead) : 0;
        behindCount = Number.isFinite(parsedBehind) ? Math.max(0, parsedBehind) : 0;
      }
    } else if (branch) {
      aheadCount = yield* computeAheadCountAgainstBase(cwd, branch).pipe(
        Effect.orElseSucceed(() => 0),
      );
    }

    const hasPrimaryRemote = yield* hasAnyRemote(cwd);
    const defaultBranch = hasPrimaryRemote
      ? yield* resolvePrimaryDefaultBranch(cwd, [], executeGit)
      : null;
    const isDefaultBranch =
      branch !== null &&
      (branch === defaultBranch ||
        (defaultBranch === null && (branch === "main" || branch === "master")));
    const aheadOfDefaultCount =
      branch && !isDefaultBranch && includeAheadOfDefault
        ? upstreamRef === null
          ? aheadCount
          : yield* computeAheadCountAgainstBase(cwd, branch, {
              knownOriginDefaultBranch: defaultBranch,
            }).pipe(Effect.orElseSucceed(() => 0))
        : 0;

    return {
      isRepo: true,
      hasPrimaryRemote,
      defaultBranch,
      isDefaultBranch,
      branch,
      upstreamRef,
      hasUpstream: upstreamRef !== null,
      aheadCount,
      behindCount,
      aheadOfDefaultCount,
    };
  });

  const readStatusDetailsLocal = Effect.fn("readStatusDetailsLocal")(function* (
    cwd: string,
    options?: GitVcsDriver.GitLocalStatusOptions,
  ) {
    const includeDivergence = options?.includeDivergence !== false;
    const untrackedConfig = yield* runGitStdout(
      "GitVcsDriver.status.untrackedConfig",
      cwd,
      ["config", "--get", "status.showUntrackedFiles"],
      true,
    ).pipe(Effect.orElseSucceed(() => "no"));
    const hidden = !["", "normal", "all", "true", "yes", "on", "1"].includes(
      untrackedConfig.trim().toLowerCase(),
    );
    const statusArgs = [
      "status",
      "--porcelain=2",
      "--branch",
      "-z",
      ...(hidden ? ["--untracked-files=normal"] : []),
      ...(includeDivergence ? [] : ["--no-ahead-behind"]),
    ];
    const statusPaths = yield* readStatusPaths(
      cwd,
      path,
      fileSystem,
      executeGitWithStableDiagnostics,
    );
    if (statusPaths === undefined) return NON_REPOSITORY_STATUS_DETAILS;
    const { index, commonDir, root } = statusPaths;
    const repositoryPaths =
      commonDir && root
        ? {
            gitCommonDir: yield* fileSystem
              .realPath(commonDir)
              .pipe(Effect.orElseSucceed(() => path.normalize(commonDir))),
            worktreeRoot: path.normalize(root),
          }
        : yield* resolveRepositoryPaths(cwd).pipe(
            Effect.catchTags({ GitCommandError: () => Effect.succeed(null) }),
          );
    const statusCacheKey = repositoryPaths?.gitCommonDir;
    const refsGeneration =
      statusCacheKey === undefined ? undefined : currentListRefsGeneration(statusCacheKey);
    const readStatus = executeGitWithStableDiagnostics(
      "GitVcsDriver.statusDetails.status",
      cwd,
      statusArgs,
      {
        allowNonZeroExit: true,
        maxOutputBytes: REVIEW_METADATA_MAX_OUTPUT_BYTES,
      },
    ).pipe(
      Effect.catchTags({
        GitCommandError: (error) =>
          isMissingGitCwdError(error) ? Effect.succeed(null) : Effect.fail(error),
      }),
    );
    // Porcelain diff rewrites indexes despite GIT_OPTIONAL_LOCKS=0; plumbing with -M preserves rename detection.
    const readNumstat = (ref: string) =>
      executeGitWithStableDiagnostics(
        "GitVcsDriver.statusDetails.numstat",
        cwd,
        ["diff-index", "-M", "--numstat", "-z", ref, "--"],
        { allowNonZeroExit: true, maxOutputBytes: REVIEW_METADATA_MAX_OUTPUT_BYTES },
      );
    // diff-index does not read status output, so both spawn together; a non-repository discards it.
    const [statusResult, numstatResult, [hasPrimaryRemote, defaultBranch]] = yield* Effect.all(
      [
        readStatus,
        readNumstat("HEAD").pipe(
          Effect.filterOrElse(
            (result) => result.exitCode === 0 || !isUnbornHeadStderr(result.stderr),
            () => Effect.flatMap(readEmptyTreeHash(cwd), readNumstat),
          ),
          Effect.flatMap((result) => {
            if (result.exitCode === 0) return Effect.succeed(parseReviewNumstat(result.stdout));
            return Effect.fail(
              new GitCommandError({
                ...gitCommandContext({
                  operation: "GitVcsDriver.statusDetails.numstat",
                  cwd,
                  args: ["diff-index", "-M", "--numstat", "-z", "HEAD", "--"],
                }),
                detail: "git diff-index HEAD --numstat failed.",
                exitCode: result.exitCode,
                stdoutLength: result.stdout.length,
                stderrLength: result.stderr.length,
              }),
            );
          }),
          Effect.result,
        ),
        (statusCacheKey
          ? Cache.get(primaryRemoteExistsCache, statusCacheKey)
          : listRemoteNames(cwd).pipe(Effect.map((names) => names.length > 0))
        ).pipe(
          Effect.orElseSucceed(() => false),
          Effect.flatMap((hasRemote) =>
            (hasRemote
              ? statusCacheKey
                ? Cache.get(defaultBranchCache, statusCacheKey)
                : resolvePrimaryDefaultBranch(cwd, [], executeGit)
              : Effect.succeed(null)
            ).pipe(
              Effect.orElseSucceed(() => null),
              Effect.map((defaultBranch) => [hasRemote, defaultBranch] as const),
            ),
          ),
        ),
      ],
      { concurrency: "unbounded" },
    );
    if (statusResult === null) {
      return NON_REPOSITORY_STATUS_DETAILS;
    }

    if (statusResult.exitCode !== 0) {
      if (isNonRepositoryGitStderr(statusResult.stderr)) {
        return NON_REPOSITORY_STATUS_DETAILS;
      }
      return yield* new GitCommandError({
        ...gitCommandContext({
          operation: "GitVcsDriver.statusDetails.status",
          cwd,
          args: statusArgs,
        }),
        detail: "Git status failed.",
        exitCode: statusResult.exitCode,
        stdoutLength: statusResult.stdout.length,
        stderrLength: statusResult.stderr.length,
      });
    }

    const numstatEntries = yield* Effect.fromResult(numstatResult);
    const statusStdout = statusResult.stdout;

    let refName: string | null = null;
    let upstreamRef: string | null = null;
    let aheadCount = 0;
    let behindCount = 0;
    let aheadOfDefaultCount = 0;
    let hasWorkingTreeChanges = false;
    const changedFilesWithoutNumstat = new Set<string>();
    const untrackedRoots: string[] = [];

    const statusRecords = statusStdout.split("\0");
    const statusOid = statusRecords.find((line) => line.startsWith("# branch.oid "))?.slice(13);
    const headOid = statusOid && statusOid !== "(initial)" ? statusOid : null;
    for (let index = 0; index < statusRecords.length; index++) {
      const line = statusRecords[index]!;
      if (line.startsWith("# branch.head ")) {
        const value = trimAsciiWhitespace(line.slice("# branch.head ".length));
        refName = value === "(detached)" || value === "(unknown)" ? null : value;
        continue;
      }
      if (line.startsWith("# branch.upstream ")) {
        const value = trimAsciiWhitespace(line.slice("# branch.upstream ".length));
        upstreamRef = value.length > 0 ? value : null;
        continue;
      }
      if (includeDivergence && line.startsWith("# branch.ab ")) {
        const value = line.slice("# branch.ab ".length).trim();
        const parsed = parseBranchAb(value);
        aheadCount = parsed.ahead;
        behindCount = parsed.behind;
        continue;
      }
      if (line.length > 0 && !line.startsWith("#")) {
        hasWorkingTreeChanges = true;
        const pathValue = parsePorcelainPath(line);
        if (pathValue) {
          changedFilesWithoutNumstat.add(pathValue);
          if (line.startsWith("? ")) untrackedRoots.push(pathValue);
        }
        // A rename record is followed by its original path as a separate record. Listing it
        // keeps the deletion selectable when committing only some files.
        if (line.startsWith("2 ")) {
          const originalPath = statusRecords[++index];
          if (originalPath) changedFilesWithoutNumstat.add(originalPath);
        }
      }
    }

    if (commonDir && root && repositoryPaths?.worktreeRoot) {
      const { gitCommonDir, worktreeRoot } = repositoryPaths;
      const cacheKey = normalizeRepositoryPathsCacheKey(cwd);
      if (!(yield* Cache.has(repositoryPathsCache, cacheKey))) {
        const isAtRepositoryRoot = yield* fileSystem.realPath(cwd).pipe(
          Effect.map((physicalCwd) => path.relative(worktreeRoot, physicalCwd) === ""),
          Effect.orElseSucceed(() => undefined),
        );
        if (
          currentListRefsGeneration(gitCommonDir) === refsGeneration &&
          !(yield* Cache.has(repositoryPathsCache, cacheKey))
        ) {
          yield* Cache.set(repositoryPathsCache, cacheKey, {
            gitCommonDir,
            worktreeRoot,
            isAtRepositoryRoot,
            currentBranch: refName,
          });
        }
      }
    }

    upstreamRef = liveUpstreamRef(statusStdout, upstreamRef);
    const isDefaultBranch =
      refName !== null &&
      (refName === defaultBranch ||
        (defaultBranch === null && (refName === "main" || refName === "master")));
    const needsFallbackAhead = includeDivergence && !upstreamRef && refName !== null;
    const needsAheadOfDefault = includeDivergence && refName !== null && !isDefaultBranch;
    const [baseAheadCount, branchChanges] = yield* Effect.all(
      [
        refName !== null && (needsFallbackAhead || needsAheadOfDefault)
          ? computeAheadCountAgainstBase(cwd, refName, {
              knownOriginDefaultBranch: defaultBranch,
            }).pipe(Effect.orElseSucceed(() => 0))
          : Effect.succeed(0),
        options?.includeBranchChanges
          ? readBranchChangeTotals(repositoryPaths?.worktreeRoot ?? cwd, refName, {
              knownOriginDefaultBranch: defaultBranch,
              untrackedRoots,
              headOid,
              ...(index ? { indexPath: index } : {}),
            }).pipe(Effect.orElseSucceed(() => undefined))
          : Effect.undefined,
      ],
      { concurrency: "unbounded" },
    );

    if (needsFallbackAhead) {
      aheadCount = baseAheadCount;
      behindCount = 0;
    }
    if (needsAheadOfDefault) {
      aheadOfDefaultCount = baseAheadCount;
    }

    const fileStatMap = new Map<string, { insertions: number; deletions: number }>();
    for (const entry of numstatEntries) {
      const stat = fileStatMap.get(entry.path) ?? { insertions: 0, deletions: 0 };
      stat.insertions += entry.additions;
      stat.deletions += entry.deletions;
      fileStatMap.set(entry.path, stat);
    }

    let insertions = 0;
    let deletions = 0;
    const files = Array.from(fileStatMap.entries()).map(([filePath, stat]) => {
      insertions += stat.insertions;
      deletions += stat.deletions;
      return { path: filePath, insertions: stat.insertions, deletions: stat.deletions };
    });

    for (const filePath of changedFilesWithoutNumstat) {
      if (fileStatMap.has(filePath)) continue;
      files.push({ path: filePath, insertions: 0, deletions: 0 });
    }
    files.sort((a, b) => a.path.localeCompare(b.path));

    return {
      isRepo: true,
      hasOriginRemote: hasPrimaryRemote,
      isDefaultBranch,
      branch: refName,
      upstreamRef,
      hasWorkingTreeChanges,
      workingTree: {
        ...(repositoryPaths?.worktreeRoot ? { rootPath: repositoryPaths.worktreeRoot } : {}),
        files,
        insertions,
        deletions,
      },
      ...(branchChanges ? { branchChanges } : {}),
      hasUpstream: upstreamRef !== null,
      aheadCount,
      behindCount,
      aheadOfDefaultCount,
    };
  });

  const statusDetailsLocal: GitVcsDriver.GitVcsDriver["Service"]["statusDetailsLocal"] = Effect.fn(
    "statusDetailsLocal",
  )(function* (cwd, options) {
    return yield* readStatusDetailsLocal(cwd, options);
  });

  const refreshStatusUpstream = (cwd: string) =>
    refreshStatusUpstreamIfStale(cwd).pipe(
      Effect.catchTags({
        GitCommandError: (error) =>
          isMissingGitCwdError(error) ? Effect.void : Effect.fail(error),
      }),
      Effect.ignoreCause({ log: true }),
    );

  const statusDetails: GitVcsDriver.GitVcsDriver["Service"]["statusDetails"] = Effect.fn(
    "statusDetails",
  )(function* (cwd) {
    yield* refreshStatusUpstream(cwd);
    return yield* readStatusDetailsLocal(cwd);
  });

  const statusDetailsRemote: GitVcsDriver.GitVcsDriver["Service"]["statusDetailsRemote"] =
    Effect.fn("statusDetailsRemote")(function* (cwd, options) {
      return yield* readStatusDetailsRemote(
        cwd,
        options?.refreshUpstream !== false,
        options?.includeAheadOfDefault !== false,
      );
    });

  const status: GitVcsDriver.GitVcsDriver["Service"]["status"] = (input) =>
    statusDetails(input.cwd).pipe(
      Effect.map((details) => ({
        isRepo: details.isRepo,
        hasPrimaryRemote: details.hasOriginRemote,
        isDefaultRef: details.isDefaultBranch,
        refName: details.branch,
        hasWorkingTreeChanges: details.hasWorkingTreeChanges,
        workingTree: details.workingTree,
        hasUpstream: details.hasUpstream,
        aheadCount: details.aheadCount,
        behindCount: details.behindCount,
        aheadOfDefaultCount: details.aheadOfDefaultCount,
        pr: null,
      })),
    );

  // git add takes --pathspec-from-file from Git 2.25; older Git keeps the argument form.
  let pathspecFromFileSupported: boolean | undefined;
  const supportsPathspecFromFile = Effect.fn("GitVcsDriver.supportsPathspecFromFile")(function* (
    cwd: string,
  ) {
    if (pathspecFromFileSupported !== undefined) return pathspecFromFileSupported;
    const version = yield* executeGit("GitVcsDriver.version", cwd, ["version"]).pipe(Effect.option);
    if (Option.isNone(version)) return false;
    pathspecFromFileSupported = gitSupportsPathspecFromFile(version.value.stdout);
    return pathspecFromFileSupported;
  });

  const stageCommitChanges = Effect.fnUntraced(function* (
    cwd: string,
    filePaths?: readonly string[],
    env?: NodeJS.ProcessEnv,
  ) {
    const config = env
      ? ["-c", "core.splitIndex=false", "-c", "splitIndex.sharedIndexExpire=never"]
      : [];
    let preserveUnselectedConflicts = false;
    if (filePaths && filePaths.length > 0) {
      if (env) {
        const head = yield* executeGit(
          "GitVcsDriver.prepareCommitContext.head",
          cwd,
          ["rev-parse", "--verify", "--quiet", "HEAD"],
          { allowNonZeroExit: true },
        );
        // Even with GIT_INDEX_FILE, reset clears the repository's merge state.
        yield* runGit(
          "GitVcsDriver.prepareCommitContext.readTree",
          cwd,
          [...config, "read-tree", ...(head.exitCode === 0 ? ["HEAD"] : ["--empty"])],
          { env },
        );
      } else {
        const headPaths = yield* runGitStdout("GitVcsDriver.commit.mergeHead", cwd, [
          "rev-parse",
          ...inProgressHeads.flatMap(({ head }) => ["--git-path", head]),
        ]);
        const resolvedHeadPaths = headPaths.trim().split("\n");
        // Git's relative paths use the physical cwd, even when the project uses a symlink.
        const physicalCwd = yield* fileSystem.realPath(cwd).pipe(Effect.orElseSucceed(() => cwd));
        // Reftable keeps CHERRY_PICK_HEAD and REVERT_HEAD as refs with no file under .git. A
        // same-named branch resolves to its full name; an ambiguity warning would blank stdout.
        const operationRefs = new Set<string>(["CHERRY_PICK_HEAD", "REVERT_HEAD"]);
        const isOperationRef = (head: string) =>
          runGitStdout(
            "GitVcsDriver.commit.operationRef",
            cwd,
            [
              "-c",
              "core.warnAmbiguousRefs=false",
              "rev-parse",
              "--verify",
              "--quiet",
              "--symbolic-full-name",
              head,
            ],
            true,
          ).pipe(Effect.map((ref) => ref.trim() === head));
        const inProgress = yield* Effect.findFirst(inProgressHeads, ({ head }, index) =>
          fileSystem.exists(path.resolve(physicalCwd, resolvedHeadPaths[index] ?? "")).pipe(
            Effect.filterOrElse(
              (exists) => exists || !operationRefs.has(head),
              () => isOperationRef(head),
            ),
          ),
        ).pipe(
          Effect.mapError(
            (cause) =>
              new GitCommandError({
                operation: "GitVcsDriver.commit.mergeHead",
                command: "git commit",
                cwd,
                detail: "Could not check whether a merge, cherry-pick or revert is in progress.",
                cause,
              }),
          ),
        );
        // Like git commit --only, reject partial commits before reset can discard their state.
        if (Option.isSome(inProgress)) {
          const { operation } = inProgress.value;
          return yield* new GitCommandError({
            operation: "GitVcsDriver.commit",
            command: "git commit",
            cwd,
            detail: `Cannot commit selected files during a ${operation}. Commit all files to finish the ${operation}.`,
          });
        }
        const selectedFiles = new Set(filePaths);
        const unmergedPaths = yield* runGitStdoutWithOptions(
          "GitVcsDriver.commit.unmergedPaths",
          cwd,
          ["-c", "diff.relative=false", "diff", "--cached", "--name-only", "--diff-filter=U", "-z"],
          { maxOutputBytes: REVIEW_METADATA_MAX_OUTPUT_BYTES },
        );
        // Reset drops every conflict stage, so keep the index while unselected files are conflicted.
        preserveUnselectedConflicts = unmergedPaths
          .split("\0")
          .some((file) => file.length > 0 && !selectedFiles.has(file));
        if (!preserveUnselectedConflicts) {
          yield* runGit("GitVcsDriver.commit.reset", cwd, ["reset", "--quiet"]);
        }
      }
      // Status paths are repository-relative, while cwd can be a subdirectory.
      const pathspecs = filePaths.map((file) => `:(top,literal)${file}`);
      const fromStdin = yield* supportsPathspecFromFile(cwd);
      yield* runGit(
        "GitVcsDriver.commit.addSelected",
        cwd,
        fromStdin
          ? [...config, "add", "-A", "--pathspec-from-file=-", "--pathspec-file-nul"]
          : [...config, "add", "-A", "--", ...pathspecs],
        {
          ...(env ? { env } : {}),
          ...(fromStdin ? { stdin: pathspecs.map((pathspec) => `${pathspec}\0`).join("") } : {}),
        },
      );
    } else {
      yield* checkConflictMarkers(cwd, env, executeGit, readEmptyTreeHash);
      yield* runGit(
        "GitVcsDriver.commit.addAll",
        cwd,
        [...config, "add", "-A"],
        env ? { env } : {},
      );
    }
    return preserveUnselectedConflicts && filePaths
      ? filePaths.map((file) => `:(top,literal)${file}`)
      : undefined;
  });

  const prepareCommitContext: GitVcsDriver.GitVcsDriver["Service"]["prepareCommitContext"] =
    Effect.fn("prepareCommitContext")(function* (cwd, filePaths, options) {
      return yield* Effect.scoped(
        Effect.gen(function* () {
          const directory = yield* fileSystem.makeTempDirectoryScoped({
            prefix: "goat-commit-index-",
          });
          const tempIndexPath = path.join(directory, "index");
          const { indexPath, env } = yield* commitContextObjects(
            cwd,
            directory,
            hostPlatform,
            fileSystem,
            path,
            runGitStdout,
          );
          const config = [
            "-c",
            "core.splitIndex=false",
            "-c",
            "splitIndex.sharedIndexExpire=never",
          ];
          if (yield* fileSystem.exists(indexPath)) {
            const { mtime } = yield* fileSystem.stat(indexPath);
            yield* fileSystem.copyFile(indexPath, tempIndexPath);
            const indexTime = Option.isSome(mtime)
              ? Math.max(0, Math.floor(mtime.value.getTime() / 1000))
              : 0;
            yield* fileSystem.utimes(tempIndexPath, indexTime, indexTime);
            yield* runGit(
              "GitVcsDriver.prepareCommitContext.expandSplitIndex",
              cwd,
              [...config, "update-index", "--no-split-index"],
              { env },
            );
          } else {
            yield* runGit(
              "GitVcsDriver.prepareCommitContext.emptyIndex",
              cwd,
              [...config, "read-tree", "--empty"],
              { env },
            );
          }
          yield* stageCommitChanges(cwd, filePaths, env);

          const stagedSummary = yield* runGitStdoutWithOptions(
            "GitVcsDriver.prepareCommitContext.stagedSummary",
            cwd,
            stagedSummaryArgs,
            { env, maxOutputBytes: REVIEW_METADATA_MAX_OUTPUT_BYTES },
          ).pipe(Effect.map((stdout) => stdout.trim()));
          if (
            stagedSummary.length === 0 &&
            !(yield* mergeHeadExists(cwd, fileSystem, path, runGitStdout))
          ) {
            return null;
          }

          // A user-supplied message needs change detection, but no patch for generation.
          if (options?.includePatch === false) return { stagedSummary, stagedPatch: "" };

          const stagedPatch = yield* runGitStdoutWithOptions(
            "GitVcsDriver.prepareCommitContext.stagedPatch",
            cwd,
            stagedPatchArgs,
            {
              env,
              maxOutputBytes: PREPARED_COMMIT_PATCH_MAX_OUTPUT_BYTES,
              appendTruncationMarker: true,
            },
          );

          return {
            stagedSummary,
            stagedPatch,
          };
        }),
      ).pipe(
        Effect.catchTags({
          PlatformError: (cause) =>
            new GitCommandError({
              operation: "GitVcsDriver.prepareCommitContext",
              command: "git",
              cwd,
              detail: "Failed to prepare the temporary commit index.",
              cause,
            }),
        }),
      );
    });

  const commit: GitVcsDriver.GitVcsDriver["Service"]["commit"] = Effect.fn("commit")(function* (
    cwd,
    subject,
    body,
    options?: GitVcsDriver.GitCommitOptions,
  ) {
    const partialCommitPaths =
      options?.stage !== undefined
        ? yield* stageCommitChanges(cwd, options.stage.filePaths)
        : undefined;
    const args = ["commit", "-m", subject];
    const trimmedBody = body.trim();
    if (trimmedBody.length > 0) {
      args.push("-m", trimmedBody);
    }
    const onlyFromStdin = partialCommitPaths ? yield* supportsPathspecFromFile(cwd) : false;
    const onlyPathspecArgs = onlyFromStdin
      ? ["--pathspec-from-file=-", "--pathspec-file-nul"]
      : ["--", ...(partialCommitPaths ?? [])];
    const onlyPathspecStdin =
      partialCommitPaths && onlyFromStdin
        ? { stdin: partialCommitPaths.map((pathspec) => `${pathspec}\0`).join("") }
        : {};
    if (partialCommitPaths) {
      args.push("--only", ...onlyPathspecArgs);
    }
    const progress =
      options?.progress?.onOutputLine === undefined
        ? options?.progress
        : {
            ...options.progress,
            onStdoutLine: (line: string) =>
              options.progress?.onOutputLine?.({ stream: "stdout", text: line }) ?? Effect.void,
            onStderrLine: (line: string) =>
              options.progress?.onOutputLine?.({ stream: "stderr", text: line }) ?? Effect.void,
          };
    yield* executeGit("GitVcsDriver.commit.commit", cwd, args, {
      maxOutputBytes: REVIEW_METADATA_MAX_OUTPUT_BYTES,
      ...onlyPathspecStdin,
      ...(options?.timeoutMs !== undefined ? { timeoutMs: options.timeoutMs } : {}),
      ...(progress ? { progress } : {}),
    }).pipe(Effect.asVoid);
    if (partialCommitPaths) {
      // --only runs hooks on a temporary index, so a hook's `git add` never reaches the real one.
      yield* runGit(
        "GitVcsDriver.commit.syncSelectedIndex",
        cwd,
        ["reset", "--quiet", "HEAD", ...onlyPathspecArgs],
        onlyPathspecStdin,
      );
    }
    const commitSha = yield* runGitStdout("GitVcsDriver.commit.revParseHead", cwd, [
      "rev-parse",
      "HEAD",
    ]).pipe(Effect.map((stdout) => stdout.trim()));

    return { commitSha };
  });

  const recordPush = (cwd: string, branch: string, remote: string, publishBranch: string) =>
    recordPushedUpstream({
      branch,
      remote,
      publishBranch,
      read: (key) => readConfigValue(cwd, key),
      write: (key, value) =>
        runGit("GitVcsDriver.recordPush", cwd, ["config", key, value], {
          writesSharedConfig: true,
          retryConfigLock: true,
          env: { LC_ALL: "C" },
        }),
    });
  // `publishes` is false only when HEAD goes to the head of its current `upstream`.
  const resolvePushDestination = Effect.fn("resolvePushDestination")(function* (
    cwd: string,
    branch: string,
    hasUpstream: boolean,
  ) {
    if (!hasUpstream)
      return yield* resolveGonePushDestination(
        cwd,
        branch,
        readConfigValue,
        resolvePushRemoteName,
        resolvePublishBranchName,
      );

    const local = yield* localTrackingDestination(
      cwd,
      branch,
      readConfigValue,
      readCurrentUpstreamRef,
      resolvePushRemoteName,
    );
    if (local.local)
      return local.destination === null ? null : { ...local.destination, pushRemote: null };
    const upstream = yield* resolveCurrentUpstream(cwd).pipe(Effect.orElseSucceed(() => null));
    if (!upstream) return null;
    // Differently named upstreams are bases, not publish targets; pushing HEAD there would write features to shared branches.
    if (isAliasOfUpstreamHead(branch, upstream.branchName, upstream.upstreamRef)) {
      // A fork workflow pushes to the configured push remote and keeps the upstream for pulls, as plain `git push` does.
      const configuredPushRemote = yield* resolveConfiguredPushRemoteName(cwd, branch).pipe(
        Effect.orElseSucceed(() => null),
      );
      const pushRemote =
        configuredPushRemote && configuredPushRemote !== upstream.remoteName
          ? configuredPushRemote
          : null;
      return {
        remoteName: pushRemote ?? upstream.remoteName,
        branchName: upstream.branchName,
        publishes: false,
        upstream,
        pushRemote,
      };
    }
    const remote = yield* resolvePushRemoteName(cwd, branch).pipe(Effect.orElseSucceed(() => null));
    const branchName = yield* resolvePublishBranchName(cwd, branch, remote ?? upstream.remoteName);
    return {
      remoteName: remote ?? upstream.remoteName,
      branchName,
      publishes: true,
      upstream,
      pushRemote: null,
    };
  });

  const resolvePushTarget: GitVcsDriver.GitVcsDriver["Service"]["resolvePushTarget"] = Effect.fn(
    "resolvePushTarget",
  )(function* (cwd, current) {
    const destination = yield* resolvePushDestination(cwd, current.branch, current.hasUpstream);
    return destination
      ? {
          remoteName: destination.remoteName,
          branchName: destination.branchName,
          viaPushRemote: destination.pushRemote !== null,
        }
      : null;
  });

  const pushCurrentBranch: GitVcsDriver.GitVcsDriver["Service"]["pushCurrentBranch"] = Effect.fn(
    "pushCurrentBranch",
  )(function* (cwd, fallbackBranch, options) {
    // Refresh first so the branch, upstream and divergence reads below stay close together.
    yield* refreshStatusUpstream(cwd);
    const details = yield* readStatusDetailsRemote(cwd, false, false);
    const branch = details.branch ?? fallbackBranch;
    if (!branch) {
      return yield* new GitCommandError({
        ...gitCommandContext({
          operation: "GitVcsDriver.pushCurrentBranch",
          cwd,
          args: ["push"],
        }),
        detail: "Cannot push from detached HEAD.",
      });
    }

    const requestedRemoteName = options?.remoteName?.trim() || null;
    if (requestedRemoteName) {
      const publishBranch = yield* resolvePublishBranchName(cwd, branch, requestedRemoteName);
      yield* executeGitWithStableDiagnostics(
        "GitVcsDriver.pushCurrentBranch.pushWithRequestedRemote",
        cwd,
        ["push", "--", requestedRemoteName, `HEAD:refs/heads/${publishBranch}`],
        { timeoutMs: null },
      );
      return {
        status: "pushed" as const,
        branch,
        upstreamBranch: `${requestedRemoteName}/${publishBranch}`,
        setUpstream: yield* recordPush(cwd, branch, requestedRemoteName, publishBranch),
      };
    }

    const hasNoLocalDelta = details.aheadCount === 0 && details.behindCount === 0;
    const tracksLocal =
      details.hasUpstream && (yield* readConfigValue(cwd, `branch.${branch}.remote`)) === ".";
    const destination = yield* resolvePushDestination(cwd, branch, details.hasUpstream);
    if (hasNoLocalDelta && details.hasUpstream && destination?.upstream?.remoteName !== ".") {
      if (!destination?.pushRemote) {
        if (
          !destination ||
          (yield* pushesOnlyToFetchUrl(runGitStdout, cwd, destination.remoteName))
        ) {
          return {
            status: "skipped_up_to_date" as const,
            branch,
            ...(details.upstreamRef ? { upstreamBranch: details.upstreamRef } : {}),
          };
        }
      } else {
        const { pushRemote, branchName } = destination;
        const pushRemoteRef = `${pushRemote}/${branchName}`;
        // The local ref can be stale when the branch was deleted or rewound elsewhere.
        const pushRemoteHasHead =
          (yield* pushesOnlyToFetchUrl(runGitStdout, cwd, pushRemote)) &&
          (yield* fetchRemoteTrackingBranch({
            cwd,
            remoteName: pushRemote,
            remoteBranch: branchName,
          }).pipe(
            Effect.andThen(remoteRefContainsHead(cwd, pushRemoteRef)),
            Effect.orElseSucceed(() => false),
          ));
        if (pushRemoteHasHead) {
          return {
            status: "skipped_up_to_date" as const,
            branch,
            upstreamBranch: pushRemoteRef,
            pushRemote,
          };
        }
      }
    } else if (hasNoLocalDelta) {
      const comparableBaseBranch = yield* resolveBaseBranchForNoUpstream(cwd, branch).pipe(
        Effect.orElseSucceed(() => null),
      );
      if (comparableBaseBranch) {
        if (!destination) {
          return {
            status: "skipped_up_to_date" as const,
            branch,
          };
        }

        // The configured diff base can contain HEAD while the publish branch is still behind.
        if (
          (yield* remoteRefContainsHead(
            cwd,
            `${destination.remoteName}/${destination.branchName}`,
          )) &&
          (yield* pushesOnlyToFetchUrl(runGitStdout, cwd, destination.remoteName))
        ) {
          return {
            status: "skipped_up_to_date" as const,
            branch,
          };
        }
      }
    }

    if (!destination && (!details.hasUpstream || tracksLocal)) {
      return yield* new GitCommandError({
        ...gitCommandContext({
          operation: "GitVcsDriver.pushCurrentBranch",
          cwd,
          args: ["push"],
        }),
        detail: "Cannot push because no git remote is configured for this repository.",
      });
    }

    if (destination?.publishes) {
      const { remoteName, branchName: publishBranch, upstream } = destination;
      // Publishing retargets the upstream, so preserve its comparison base first.
      if (upstream && (yield* readBranchBase(cwd, branch)) === null) {
        yield* writeConfigValue({
          cwd,
          key: branchBaseConfigKey(branch),
          value: upstream.branchName,
        });
        if (!(yield* readConfigValue(cwd, `branch.${branch}.t3-merge-base-ref`))) {
          yield* writeConfigValue({
            cwd,
            key: `branch.${branch}.t3-merge-base-ref`,
            value:
              upstream.remoteName === "."
                ? `refs/heads/${upstream.branchName}`
                : `refs/remotes/${upstream.upstreamRef}`,
          });
        }
      }
      yield* executeGitWithStableDiagnostics(
        upstream
          ? "GitVcsDriver.pushCurrentBranch.pushOwnBranch"
          : "GitVcsDriver.pushCurrentBranch.pushWithUpstream",
        cwd,
        ["push", "--", remoteName, `HEAD:refs/heads/${publishBranch}`],
        { timeoutMs: null },
      );
      return {
        status: "pushed" as const,
        branch,
        upstreamBranch: `${remoteName}/${publishBranch}`,
        setUpstream: yield* recordPush(cwd, branch, remoteName, publishBranch),
      };
    }

    if (destination?.upstream) {
      yield* executeGitWithStableDiagnostics(
        "GitVcsDriver.pushCurrentBranch.pushUpstream",
        cwd,
        ["push", "--", destination.remoteName, `HEAD:refs/heads/${destination.branchName}`],
        { timeoutMs: null },
      );
      return {
        status: "pushed" as const,
        branch,
        ...(destination.pushRemote
          ? {
              upstreamBranch: `${destination.remoteName}/${destination.branchName}`,
              pushRemote: destination.pushRemote,
            }
          : { upstreamBranch: destination.upstream.upstreamRef }),
        setUpstream: false,
      };
    }

    yield* executeGitWithStableDiagnostics("GitVcsDriver.pushCurrentBranch.push", cwd, ["push"], {
      timeoutMs: null,
    });
    return {
      status: "pushed" as const,
      branch,
      ...(details.upstreamRef ? { upstreamBranch: details.upstreamRef } : {}),
      setUpstream: false,
    };
  });

  const pullCurrentBranch: GitVcsDriver.GitVcsDriver["Service"]["pullCurrentBranch"] = Effect.fn(
    "pullCurrentBranch",
  )(function* (cwd) {
    const [refName, currentUpstreamRef] = yield* Effect.all(
      [
        readCurrentBranch("GitVcsDriver.pullCurrentBranch.branch", cwd),
        readCurrentUpstreamRef(cwd),
      ],
      { concurrency: 2 },
    );
    let upstreamRef = currentUpstreamRef;
    // `@{upstream}` needs the tracking ref, which an unborn branch's first pull has not fetched.
    if (upstreamRef === null && refName) {
      const head = yield* executeGit(
        "GitVcsDriver.pullCurrentBranch.head",
        cwd,
        ["rev-parse", "--verify", "--quiet", "HEAD"],
        { allowNonZeroExit: true },
      );
      if (head.exitCode !== 0) {
        const [configuredRemote, mergeRef] = yield* Effect.all([
          readConfigValue(cwd, `branch.${refName}.remote`),
          readConfigValue(cwd, `branch.${refName}.merge`),
        ]);
        const mergeBranch = mergeRef?.replace(/^refs\/heads\//, "");
        if (configuredRemote && mergeBranch) {
          upstreamRef =
            configuredRemote === "." ? mergeBranch : `${configuredRemote}/${mergeBranch}`;
        }
      }
    }
    if (!refName) {
      return yield* new GitCommandError({
        ...gitCommandContext({
          operation: "GitVcsDriver.pullCurrentBranch",
          cwd,
          args: ["pull", "--ff-only"],
        }),
        detail: "Cannot pull from detached HEAD.",
      });
    }
    if (upstreamRef === null) {
      return yield* new GitCommandError({
        ...gitCommandContext({
          operation: "GitVcsDriver.pullCurrentBranch",
          cwd,
          args: ["pull", "--ff-only"],
        }),
        detail: "Current branch has no upstream configured. Push with upstream first.",
      });
    }
    const remote = yield* readConfigValue(cwd, `branch.${refName}.remote`);
    let fetchedUpstreamOnly = false;
    if (remote) {
      const gitCommonDir = yield* resolveGitCommonDir(cwd);
      const pending = statusFetches.get(`${gitCommonDir}\0${remote}`);
      // The status wait can finish while its fetch still owns reference locks.
      // Let our existing writer finish before starting the pull's fetch.
      if (pending) {
        const claimed = yield* Effect.uninterruptible(
          Effect.gen(function* () {
            if (pending.state.phase !== "queued") return false;
            pending.state.phase = "claimed";
            yield* Effect.addFinalizer((exit) =>
              Deferred.succeed(
                pending.state.finished,
                Exit.isSuccess(exit) && !fetchedUpstreamOnly,
              ),
            );
            yield* Deferred.succeed(pending.state.claimed, undefined);
            return true;
          }),
        );
        if (!claimed) {
          yield* Effect.annotateCurrentSpan("statusFetch.waiting", true);
          yield* Fiber.await(pending.fiber);
        }
      }
    }
    const beforeSha = yield* runGitStdout(
      "GitVcsDriver.pullCurrentBranch.beforeSha",
      cwd,
      ["rev-parse", "HEAD"],
      true,
    ).pipe(Effect.map((stdout) => stdout.trim()));
    // After a successful pull, HEAD before and after decides the result, so its output is not
    // needed. A large fast-forward's diffstat can exceed the output cap, which must not fail a
    // pull Git applied.
    // A deadline would kill git mid-checkout (e.g. a slow LFS smudge) and strand a half-updated tree.
    const options = {
      timeoutMs: null,
      stallTimeoutMs: WORKTREE_ADD_STALL_TIMEOUT_MS,
      appendTruncationMarker: true,
      allowNonZeroExit: true,
    };
    let args = ["pull", "--ff-only", "--progress"];
    let result = yield* executeGitWithStableDiagnostics(
      "GitVcsDriver.pullCurrentBranch.pull",
      cwd,
      args,
      options,
    );
    if (result.exitCode !== 0 && isRefLockFailure(result.stderr)) {
      const [remote, mergeRefs, currentBranch, currentSha] = yield* Effect.all([
        readConfigValue(cwd, `branch.${refName}.remote`),
        runGitStdout(
          "GitVcsDriver.pullCurrentBranch.mergeRefs",
          cwd,
          ["config", "--get-all", `branch.${refName}.merge`],
          true,
        ).pipe(Effect.map((stdout) => trimAsciiWhitespace(stdout).split("\n").filter(Boolean))),
        runGitStdout(
          "GitVcsDriver.pullCurrentBranch.currentBranch",
          cwd,
          ["symbolic-ref", "--quiet", "HEAD"],
          true,
        ).pipe(Effect.map(branchNameFromHeadRef)),
        runGitStdout("GitVcsDriver.pullCurrentBranch.currentSha", cwd, ["rev-parse", "HEAD"]).pipe(
          Effect.map((stdout) => stdout.trim()),
        ),
      ]);
      // A full fetch can fail on an unrelated branch's lock. Keep that fetch as the
      // default, but retry only the configured upstream before any checkout movement.
      const [mergeRef] = mergeRefs;
      if (
        remote &&
        mergeRef &&
        mergeRefs.length === 1 &&
        currentBranch === refName &&
        currentSha === beforeSha
      ) {
        args = ["pull", "--ff-only", "--progress", "--", remote, mergeRef];
        fetchedUpstreamOnly = true;
        result = yield* executeGitWithStableDiagnostics(
          "GitVcsDriver.pullCurrentBranch.pull",
          cwd,
          args,
          options,
        );
      }
    }
    if (result.exitCode !== 0) {
      const reason = classifyGitFailure(result.stderr);
      return yield* new GitCommandError({
        ...gitCommandContext({ operation: "GitVcsDriver.pullCurrentBranch.pull", cwd, args }),
        ...(reason === null ? {} : { reason }),
        detail: fetchFailureDetail(result.stderr) ?? "git pull failed",
        exitCode: result.exitCode,
        stdoutLength: result.stdout.length,
        stderrLength: result.stderr.length,
      });
    }
    const afterSha = yield* runGitStdout(
      "GitVcsDriver.pullCurrentBranch.afterSha",
      cwd,
      ["rev-parse", "HEAD"],
      true,
    ).pipe(Effect.map((stdout) => stdout.trim()));

    return {
      status:
        beforeSha.length > 0 && beforeSha === afterSha
          ? ("skipped_up_to_date" as const)
          : ("pulled" as const),
      refName,
      upstreamRef,
    };
  }, Effect.scoped);

  const readRangeContext: GitVcsDriver.GitVcsDriver["Service"]["readRangeContext"] = Effect.fn(
    "readRangeContext",
  )(function* (cwd, baseRef) {
    const commitRange = `${baseRef}..HEAD`;
    const diffRange = `${baseRef}...HEAD`;
    const [commitSummary, diffSummary, diffPatch] = yield* Effect.all(
      [
        runGitStdoutWithOptions(
          "GitVcsDriver.readRangeContext.log",
          cwd,
          rangeLogArgs(commitRange),
          {
            maxOutputBytes: RANGE_COMMIT_SUMMARY_MAX_OUTPUT_BYTES,
            appendTruncationMarker: true,
          },
        ),
        runGitStdoutWithOptions(
          "GitVcsDriver.readRangeContext.diffStat",
          cwd,
          rangeStatArgs(diffRange),
          {
            maxOutputBytes: RANGE_DIFF_SUMMARY_MAX_OUTPUT_BYTES,
            appendTruncationMarker: true,
          },
        ),
        runGitStdoutWithOptions(
          "GitVcsDriver.readRangeContext.diffPatch",
          cwd,
          rangePatchArgs(diffRange),
          {
            maxOutputBytes: RANGE_DIFF_PATCH_MAX_OUTPUT_BYTES,
            appendTruncationMarker: true,
          },
        ),
      ],
      { concurrency: "unbounded" },
    );

    return {
      commitSummary,
      diffSummary,
      diffPatch,
    };
  });

  const prepareReviewIndex = Effect.fn("prepareReviewIndex")(function* (
    cwd: string,
    untrackedPaths: ReadonlyArray<string>,
    includeStagedDeletions = false,
    allowPartial = true,
    knownIndexPath?: string,
  ) {
    const [stagedDeletionsStdout, indexValue] = yield* Effect.all(
      [
        runGitStdoutWithOptions(
          "GitVcsDriver.readUnifiedWorkingTreeReviewDiff.stagedDeletions",
          cwd,
          [
            "diff",
            "--cached",
            "--no-renames",
            "--name-only",
            "--diff-filter=D",
            "-z",
            "HEAD",
            "--",
          ],
          { allowNonZeroExit: true, maxOutputBytes: REVIEW_METADATA_MAX_OUTPUT_BYTES },
        ),
        knownIndexPath === undefined
          ? runGitStdout("GitVcsDriver.readUnifiedWorkingTreeReviewDiff.indexPath", cwd, [
              "rev-parse",
              "--git-path",
              "index",
            ])
          : Effect.succeed(knownIndexPath),
      ],
      { concurrency: 2 },
    );
    const stagedDeletions = new Set(stagedDeletionsStdout.split("\0").filter(Boolean));
    const candidates = yield* Effect.filter(
      untrackedPaths.filter(
        (relativePath) => includeStagedDeletions || !stagedDeletions.has(relativePath),
      ),
      (relativePath) =>
        relativePath.endsWith("/")
          ? executeGit(
              "GitVcsDriver.readUnifiedWorkingTreeReviewDiff.nestedRepositoryHead",
              path.resolve(cwd, relativePath),
              ["rev-parse", "--verify", "--quiet", "HEAD"],
              { allowNonZeroExit: true },
            ).pipe(Effect.map((result) => result.exitCode !== 1))
          : Effect.succeed(true),
      { concurrency: 16 },
    );
    const { selected: pathsToAdd, omitted } = yield* selectUntrackedWithinLimit(cwd, candidates);
    if (pathsToAdd.length === 0 || (omitted && !allowPartial)) return { env: undefined, omitted };

    const indexPath = knownIndexPath ?? path.resolve(cwd, indexValue.replace(/\n$/, ""));
    const tempIndexPath = yield* fileSystem.makeTempFileScoped({
      prefix: `goat-review-index-${process.pid}-`,
    });
    const indexExists = yield* fileSystem.exists(indexPath);
    if (indexExists) {
      const { mtime } = yield* fileSystem.stat(indexPath);
      yield* fileSystem.copyFile(indexPath, tempIndexPath);
      // stat truncates bigint times to ms; floor seconds to avoid making preceding-second files racy.
      const indexTime = Option.isSome(mtime)
        ? Math.max(0, Math.floor(mtime.value.getTime() / 1000))
        : 0;
      yield* fileSystem.utimes(tempIndexPath, indexTime, indexTime);
    }
    const env = { GIT_INDEX_FILE: tempIndexPath } satisfies NodeJS.ProcessEnv;
    const tempIndexConfig = [
      "-c",
      "core.splitIndex=false",
      "-c",
      "splitIndex.sharedIndexExpire=never",
    ];
    if (!indexExists) {
      yield* executeGit("GitVcsDriver.review.emptyIndex", cwd, ["read-tree", "--empty"], { env });
    }
    yield* executeGit(
      "GitVcsDriver.readUnifiedWorkingTreeReviewDiff.expandSplitIndex",
      cwd,
      [...tempIndexConfig, "update-index", "--no-split-index"],
      { env },
    );
    yield* executeGit(
      "GitVcsDriver.readUnifiedWorkingTreeReviewDiff.addUntracked",
      cwd,
      [
        ...tempIndexConfig,
        // Avoid redundant tracked-entry pathspec matching in this disposable index.
        "-c",
        "core.preloadIndex=false",
        // Sparse checkout refuses to add untracked files outside the cone, failing the whole review.
        "-c",
        "core.sparseCheckout=false",
        "--literal-pathspecs",
        "add",
        "--intent-to-add",
        "--pathspec-from-file=-",
        "--pathspec-file-nul",
      ],
      { env, stdin: `${pathsToAdd.join("\0")}\0` },
    );
    return { env, omitted };
  });

  const readEmptyTreeHash = Effect.fn("readEmptyTreeHash")(function* (cwd: string) {
    const stdout = yield* runGitStdout("GitVcsDriver.review.emptyTree", cwd, [
      "hash-object",
      "-t",
      "tree",
      (yield* HostProcess.Platform) === "win32" ? "NUL" : "/dev/null",
    ]);
    return stdout.trim();
  });

  const prepareUntrackedReviewIndexOrReason = Effect.fn("prepareUntrackedReviewIndex")(function* (
    cwd: string,
    pathArgs: ReadonlyArray<string>,
    onlyPath?: string,
    includeStagedDeletions = false,
    allowPartial = true,
    knownIndexPath?: string,
  ) {
    const untracked = yield* executeGit(
      "GitVcsDriver.review.listUntracked",
      cwd,
      ["ls-files", "--others", "--exclude-standard", "-z", "--", ...pathArgs],
      { maxOutputBytes: REVIEW_METADATA_MAX_OUTPUT_BYTES },
    ).pipe(Effect.catchTags({ GitCommandError: failedUntrackedListing }));
    if ("unavailable" in untracked) return untracked;
    const paths = splitNullSeparatedGitStdoutPaths(untracked).filter(
      (candidate) =>
        onlyPath === undefined || candidate === onlyPath || candidate === `${onlyPath}/`,
    );
    if (paths.length === 0) return { env: undefined, omitted: false };
    if (paths.length > REVIEW_UNTRACKED_MAX_FILES)
      return { unavailable: "Too many untracked files to count." };
    const index = yield* prepareReviewIndex(
      cwd,
      paths,
      includeStagedDeletions,
      allowPartial,
      knownIndexPath,
    ).pipe(
      Effect.catchTags({
        PlatformError: (cause) =>
          Effect.fail(
            new GitCommandError({
              operation: "GitVcsDriver.prepareReviewIndex",
              cwd,
              command: "git diff",
              detail: "Could not prepare the review index.",
              cause,
            }),
          ),
      }),
    );
    if (index.omitted && !allowPartial)
      return { unavailable: "Untracked files are too large to count." };
    return index;
  });
  const prepareUntrackedReviewIndex = (
    ...args: Parameters<typeof prepareUntrackedReviewIndexOrReason>
  ) =>
    prepareUntrackedReviewIndexOrReason(...args).pipe(
      Effect.map((result) => ("unavailable" in result ? null : result)),
    );
  const untrackedTotalsBackoff = makeUntrackedTotalsBackoff(STATUS_UPSTREAM_REFRESH_CACHE_CAPACITY);
  const branchTotalsDiffBackoff = makeBranchTotalsDiffBackoff(
    STATUS_UPSTREAM_REFRESH_CACHE_CAPACITY,
  );

  const resolveReviewMergeBase = Effect.fn("resolveReviewMergeBase")(function* (
    cwd: string,
    branch: string | null,
    explicitBaseRef?: string,
    knownOriginDefaultBranch: string | null = null,
  ) {
    const base =
      explicitBaseRef !== undefined
        ? ((yield* resolveComparisonBaseRef(cwd, explicitBaseRef)) ?? {
            baseRef: explicitBaseRef,
            comparisonRef:
              !explicitBaseRef.startsWith("refs/") && (yield* branchExists(cwd, explicitBaseRef))
                ? `refs/heads/${explicitBaseRef}`
                : explicitBaseRef,
          })
        : branch
          ? yield* resolveBaseBranchForNoUpstream(cwd, branch, {
              allowRemoteOfCurrent: true,
              knownOriginDefaultBranch,
            }).pipe(Effect.orElseSucceed(() => null))
          : null;
    if (base === null) return { baseRef: null, mergeBase: "HEAD" };
    const { baseRef, comparisonRef } = base;
    const args = ["merge-base", "--end-of-options", comparisonRef, "HEAD"];
    const result = yield* executeGit("GitVcsDriver.resolveReviewMergeBase", cwd, args, {
      allowNonZeroExit: true,
    });
    const mergeBase = result.stdout.trim();
    if (result.exitCode !== 0 || mergeBase.length === 0) {
      const head = yield* executeGit(
        "GitVcsDriver.resolveReviewMergeBase.head",
        cwd,
        ["rev-parse", "--verify", "--quiet", "HEAD"],
        { allowNonZeroExit: true },
      );
      if (explicitBaseRef === undefined && head.exitCode !== 0) {
        return { baseRef: null, mergeBase: "HEAD" };
      }
      return yield* new GitCommandError({
        ...gitCommandContext({ operation: "GitVcsDriver.resolveReviewMergeBase", cwd, args }),
        detail: `Could not find a common commit between '${baseRef}' and HEAD.`,
        exitCode: result.exitCode,
      });
    }
    return { baseRef, mergeBase };
  });

  const readBranchChangeTotals = Effect.fn("readBranchChangeTotals")(function* (
    cwd: string,
    branch: string | null,
    options?: {
      readonly knownOriginDefaultBranch: string | null;
      readonly untrackedRoots: ReadonlyArray<string>;
      readonly headOid: string | null;
      readonly indexPath?: string;
    },
  ) {
    const resolved = yield* resolveReviewMergeBase(
      cwd,
      branch,
      undefined,
      options?.knownOriginDefaultBranch ?? null,
    );
    // A rename after `git status` read HEAD moves the base config away, so the base was guessed.
    const { baseRef, mergeBase } =
      branch === null || (yield* branchExists(cwd, branch))
        ? resolved
        : { baseRef: null, mergeBase: "HEAD" };
    const roots = options?.untrackedRoots ?? [];
    // Bound pathspec matching work and stay below Windows' command-line limit.
    const pathspecs =
      roots.length <= 128 && roots.reduce((length, root) => length + root.length + 16, 0) < 8_000
        ? roots.map((root) => `:(top,literal)${root}`)
        : [];
    // Empty status can mean untracked files are hidden; retain the full scan.
    const untracked = yield* untrackedTotalsBackoff(
      cwd,
      roots,
      prepareUntrackedReviewIndexOrReason(
        cwd,
        pathspecs,
        undefined,
        false,
        false,
        options?.indexPath,
      ),
    );
    const readNumstat = (ref: string) =>
      executeGit(
        "GitVcsDriver.readBranchChangeTotals",
        cwd,
        ["diff-index", "-M", "--numstat", "-z", ref, "--"],
        {
          allowNonZeroExit: true,
          maxOutputBytes: REVIEW_METADATA_MAX_OUTPUT_BYTES,
          env: untracked.env,
        },
      );
    let result = yield* branchTotalsDiffBackoff(
      cwd,
      options?.headOid ? `${options.headOid}\0${mergeBase}` : null,
      readNumstat(mergeBase),
    );
    if (result.exitCode !== 0 && mergeBase === "HEAD" && isUnbornHeadStderr(result.stderr)) {
      result = yield* readNumstat(yield* readEmptyTreeHash(cwd));
    }
    if (result.exitCode !== 0) {
      return yield* new GitCommandError({
        operation: "GitVcsDriver.readBranchChangeTotals",
        command: "git diff --numstat",
        cwd,
        detail: "Could not read Changes totals.",
        exitCode: result.exitCode,
      });
    }
    let insertions = 0;
    let deletions = 0;
    for (const file of parseReviewNumstat(result.stdout)) {
      insertions += file.additions;
      deletions += file.deletions;
    }
    return { baseRef, insertions, deletions };
  }, Effect.scoped);

  const resolveReviewRepository = Effect.fn("resolveReviewRepository")(function* (
    cwd: string,
    needsCurrentBranch: boolean,
  ) {
    if (!(yield* fileSystem.exists(cwd).pipe(Effect.orElseSucceed(() => true)))) return null;
    const repository = yield* resolveRepositoryPaths(cwd);
    if (!repository?.worktreeRoot) return null;
    if (
      !(yield* fileSystem
        .exists(path.join(repository.worktreeRoot, ".git"))
        .pipe(Effect.orElseSucceed(() => true)))
    )
      return null;
    const currentBranch = needsCurrentBranch
      ? yield* readCurrentBranch("GitVcsDriver.review.currentBranch", cwd)
      : null;
    return { worktreeRoot: repository.worktreeRoot, currentBranch };
  });

  const getReviewDiffPreview = Effect.fn("getReviewDiffPreview")(function* (
    input: ReviewDiffPreviewInput,
  ) {
    const pathArgs = input.file
      ? [input.file.path, ...(input.file.previousPath ? [input.file.previousPath] : [])].map(
          (path) => `:(top,literal)${path}`,
        )
      : [];
    const metadataOnly = input.metadataOnly === true && input.file === undefined;
    const trackedOnly = metadataOnly && input.trackedOnly === true;
    const patchLimit = input.file
      ? REVIEW_DIFF_FILE_MAX_OUTPUT_BYTES
      : REVIEW_DIFF_PATCH_MAX_OUTPUT_BYTES;
    const requestedScope = input.file?.sourceKind ?? input.scope;
    const previewMergeBase =
      input.file?.sourceKind === "branch-range" ? input.mergeBase : undefined;
    const needsCurrentBranch =
      previewMergeBase === undefined &&
      (requestedScope === undefined || requestedScope === "branch-range");
    const repository = yield* resolveReviewRepository(input.cwd, needsCurrentBranch).pipe(
      Effect.catchTags({
        GitCommandError: (error) =>
          isMissingGitCwdError(error) ? Effect.succeed(null) : Effect.fail(error),
      }),
    );
    if (!repository?.worktreeRoot) {
      return {
        cwd: input.cwd,
        generatedAt: yield* DateTime.now,
        sources: [],
      };
    }

    const cwd = repository.worktreeRoot;
    // A scoped request only reads its own source; old clients still receive both original views.
    const scope = input.file?.sourceKind ?? input.scope;
    const dirtyRef = scope === "branch-range" ? null : "HEAD";
    const review =
      scope !== undefined && scope !== "branch-range"
        ? { baseRef: input.baseRef ?? null, mergeBase: null }
        : previewMergeBase !== undefined
          ? { baseRef: input.baseRef ?? null, mergeBase: previewMergeBase }
          : yield* resolveReviewMergeBase(cwd, repository.currentBranch, input.baseRef);

    const diffArgs = [
      ...REVIEW_DIFF_ARGS,
      ...(input.ignoreWhitespace ? ["--ignore-all-space"] : []),
    ];
    const readStats = Effect.fn("GitVcsDriver.getReviewDiffPreview.stat")(function* (
      ref: string | null,
      env?: NodeJS.ProcessEnv,
      cached = false,
    ) {
      const args = [...diffArgs, ...(cached ? ["--cached"] : []), "--raw", "--numstat", "-z"];
      const result = yield* executeGit(
        "GitVcsDriver.getReviewDiffPreview.stat",
        cwd,
        [...args, ...(ref === null ? [] : [ref]), "--", ...pathArgs],
        { allowNonZeroExit: true, maxOutputBytes: REVIEW_METADATA_MAX_OUTPUT_BYTES, env },
      );
      if (result.exitCode === 0) return { ref, files: parseReviewNumstat(result.stdout) };
      if (ref === "HEAD" && isUnbornHeadStderr(result.stderr)) {
        const emptyTree = yield* readEmptyTreeHash(cwd);
        const stdout = yield* runGitStdoutWithOptions(
          "GitVcsDriver.getReviewDiffPreview.unbornStat",
          cwd,
          [...args, emptyTree, "--", ...pathArgs],
          { maxOutputBytes: REVIEW_METADATA_MAX_OUTPUT_BYTES, env },
        );
        return { ref: emptyTree, files: parseReviewNumstat(stdout) };
      }
      return yield* new GitCommandError({
        operation: "GitVcsDriver.getReviewDiffPreview.stat",
        cwd,
        command: "git diff --numstat",
        detail: "Could not read complete diff statistics.",
        exitCode: result.exitCode,
      });
    });
    const indexedRef =
      input.file && input.file.changeType && input.file.changeType !== "new"
        ? (dirtyRef ?? review.mergeBase)
        : null;
    const indexedStat = indexedRef === null ? undefined : yield* readStats(indexedRef);
    const indexed =
      indexedStat?.files.some(
        (file) =>
          file.path === input.file?.path &&
          file.changeType !== undefined &&
          file.changeType !== "deleted",
      ) === true;
    const readTrackedDiff = Effect.fn("GitVcsDriver.getReviewDiffPreview.tracked")(function* (
      ref: string | null,
      env?: NodeJS.ProcessEnv,
      deferPatch = false,
    ) {
      if (ref === null) return { stdout: "", stdoutTruncated: false, files: [] };
      const stat =
        env === undefined && ref === indexedRef && indexedStat !== undefined
          ? indexedStat
          : yield* readStats(ref, env);
      if (deferPatch || stat.files.length === 0)
        return { stdout: "", stdoutTruncated: false, files: stat.files };
      const patch = yield* executeGit(
        "GitVcsDriver.getReviewDiffPreview.patch",
        cwd,
        [...diffArgs, "--patch", ...(stat.ref === null ? [] : [stat.ref]), "--", ...pathArgs],
        { maxOutputBytes: patchLimit, appendTruncationMarker: true, env },
      );
      return { ...patch, files: stat.files };
    });
    const hashDiff = yield* makeReviewDiffHash(random, digest, cwd, metadataOnly);
    // Index scopes use Git's real index as the boundary. Only Unstaged adds untracked paths
    // to a disposable copy; the real index is never refreshed or written by review reads.
    if (scope === "staged" || scope === "unstaged") {
      const source = yield* Effect.gen(function* () {
        const untracked =
          scope === "unstaged" && !trackedOnly
            ? yield* prepareUntrackedReviewIndex(cwd, pathArgs, input.file?.path, true)
            : { env: undefined, omitted: false };
        const complete = untracked !== null && !untracked.omitted;
        const stat = yield* readStats(
          scope === "staged" ? "HEAD" : null,
          untracked?.env,
          scope === "staged",
        );
        const patch =
          (metadataOnly && complete) || stat.files.length === 0
            ? { stdout: "", stdoutTruncated: false }
            : yield* executeGit(
                "GitVcsDriver.getReviewDiffPreview.patch",
                cwd,
                [
                  ...diffArgs,
                  ...(scope === "staged" ? ["--cached"] : []),
                  "--patch",
                  ...(stat.ref === null ? [] : [stat.ref]),
                  "--",
                  ...pathArgs,
                ],
                { maxOutputBytes: patchLimit, appendTruncationMarker: true, env: untracked?.env },
              );
        return {
          id: scope,
          kind: scope,
          title: scope === "staged" ? "Staged" : "Unstaged",
          baseRef: scope === "staged" ? stat.ref : null,
          headRef: null,
          diff: patch.stdout,
          diffHash: yield* hashDiff(patch.stdout, stat.files),
          truncated: patch.stdoutTruncated || !complete,
          ...(metadataOnly && complete ? { patchesDeferred: true } : {}),
          ...(complete ? { files: stat.files } : {}),
        } satisfies ReviewDiffPreviewSource;
      }).pipe(Effect.scoped);
      return {
        cwd: input.cwd,
        generatedAt: yield* DateTime.now,
        sources: [source],
        ...(trackedOnly ? { incomplete: true } : {}),
      };
    }
    const [dirtyTrackedResult, baseResult] = yield* Effect.gen(function* () {
      const untracked =
        trackedOnly || indexed
          ? { env: undefined, omitted: false }
          : yield* prepareUntrackedReviewIndex(cwd, pathArgs, input.file?.path);
      const complete = untracked !== null && !untracked.omitted;
      const [dirty, base] =
        review.mergeBase === dirtyRef
          ? yield* readTrackedDiff(dirtyRef, untracked?.env, metadataOnly && complete).pipe(
              Effect.map((result) => [result, result] as const),
            )
          : yield* Effect.all(
              [
                readTrackedDiff(dirtyRef, untracked?.env, metadataOnly && complete),
                readTrackedDiff(review.mergeBase, untracked?.env, metadataOnly && complete),
              ],
              { concurrency: 2 },
            );
      if (complete) return [dirty, base] as const;
      const incomplete = (ref: string | null, result: typeof dirty) =>
        ref === null ? result : { ...result, files: undefined, stdoutTruncated: true };
      return [incomplete(dirtyRef, dirty), incomplete(review.mergeBase, base)] as const;
    }).pipe(Effect.scoped);
    const dirtyFiles = dirtyTrackedResult.files;
    const baseFiles = baseResult.files;
    const dirtyDiff = dirtyTrackedResult.stdout;
    const baseDiff = baseResult.stdout;
    const [dirtyDiffHash, baseDiffHash] = yield* Effect.all([
      hashDiff(dirtyDiff, dirtyFiles ?? []),
      hashDiff(baseDiff, baseFiles ?? []),
    ]);

    const sources: ReviewDiffPreviewSource[] = [
      {
        id: "working-tree",
        kind: "working-tree",
        title: "Uncommitted",
        baseRef: "HEAD",
        headRef: null,
        diff: dirtyDiff,
        ...(dirtyFiles === undefined ? {} : { files: dirtyFiles }),
        diffHash: dirtyDiffHash,
        truncated: dirtyTrackedResult.stdoutTruncated,
        ...(metadataOnly && dirtyFiles !== undefined ? { patchesDeferred: true } : {}),
      },
      {
        id: "branch-range",
        kind: "branch-range",
        title: review.baseRef ? `Changes vs ${review.baseRef}` : "Changes",
        baseRef: review.baseRef,
        headRef: repository.currentBranch ?? "HEAD",
        ...(review.mergeBase === null ? {} : { mergeBase: review.mergeBase }),
        diff: baseDiff,
        ...(baseFiles === undefined ? {} : { files: baseFiles }),
        diffHash: baseDiffHash,
        truncated: baseResult.stdoutTruncated,
        ...(metadataOnly && baseFiles !== undefined ? { patchesDeferred: true } : {}),
      },
    ];

    return {
      cwd: input.cwd,
      generatedAt: yield* DateTime.now,
      sources:
        input.scope === undefined ? sources : sources.filter((source) => source.kind === scope),
      ...(trackedOnly ? { incomplete: true } : {}),
    };
  });

  const reviewDiffFileError = (
    input: ReviewDiffFileContentsInput,
    detail: string,
    cause?: unknown,
  ) =>
    new GitCommandError({
      operation: "GitVcsDriver.getReviewDiffFileContents",
      command: "git",
      cwd: input.cwd,
      detail,
      ...(cause === undefined ? {} : { cause }),
    });

  const isPathWithinRoot = (root: string, candidate: string) => {
    const relative = path.relative(root, candidate);
    return (
      relative === "" ||
      (relative !== ".." && !relative.startsWith(`..${path.sep}`) && !path.isAbsolute(relative))
    );
  };

  const readReviewFileAtRevision = Effect.fn("readReviewFileAtRevision")(function* (
    input: ReviewDiffFileContentsInput,
    revision: string,
    relativePath: string,
  ) {
    const result = yield* executeGit(
      "GitVcsDriver.getReviewDiffFileContents.revision",
      input.cwd,
      ["show", "--end-of-options", `${revision}:${relativePath}`],
      { maxOutputBytes: REVIEW_DIFF_FILE_MAX_OUTPUT_BYTES },
    );
    if (result.stdout.includes("\0")) {
      return yield* reviewDiffFileError(input, `Cannot expand binary file '${relativePath}'.`);
    }
    return result.stdout;
  });

  const readWorkingTreeReviewFile = Effect.fn("readWorkingTreeReviewFile")(function* (
    input: ReviewDiffFileContentsInput,
    repositoryRoot: string,
  ) {
    const fileError = (stage: string, detail: string, cause?: unknown) =>
      new GitCommandError({
        operation: `GitVcsDriver.getReviewDiffFileContents.workingTree.${stage}`,
        command: stage,
        cwd: input.cwd,
        detail,
        ...(cause === undefined ? {} : { cause }),
      });
    const requestedPath = path.resolve(repositoryRoot, input.newPath);
    if (!isPathWithinRoot(repositoryRoot, requestedPath)) {
      return yield* fileError(
        "path.resolve",
        `Diff file '${input.newPath}' resolves outside the review workspace.`,
      );
    }

    const [realRepositoryRoot, realTarget] = yield* Effect.all([
      fileSystem.realPath(repositoryRoot),
      fileSystem.realPath(requestedPath),
    ]).pipe(
      Effect.mapError((cause) =>
        fileError("fs.realPath", `Could not resolve diff file '${input.newPath}'.`, cause),
      ),
    );
    if (!isPathWithinRoot(realRepositoryRoot, realTarget)) {
      return yield* fileError(
        "fs.realPath",
        `Diff file '${input.newPath}' resolves outside the review workspace.`,
      );
    }
    if (yield* isServerInternalPath(realTarget)) {
      return yield* fileError("fs.realPath", `Diff file '${input.newPath}' is not available.`);
    }

    const info = yield* fileSystem
      .stat(realTarget)
      .pipe(
        Effect.mapError((cause) =>
          fileError("fs.stat", `Could not inspect diff file '${input.newPath}'.`, cause),
        ),
      );
    if (info.type !== "File") {
      return yield* fileError("fs.stat", `Diff path '${input.newPath}' is not a file.`);
    }
    if (info.size > BigInt(REVIEW_DIFF_FILE_MAX_OUTPUT_BYTES)) {
      return yield* fileError(
        "fs.stat",
        `Diff file '${input.newPath}' exceeds the 1 MB expansion limit.`,
      );
    }

    const bytes = yield* fileSystem
      .readFile(realTarget)
      .pipe(
        Effect.mapError((cause) =>
          fileError("fs.readFile", `Could not read diff file '${input.newPath}'.`, cause),
        ),
      );
    if (bytes.includes(0)) {
      return yield* fileError("fs.readFile", `Cannot expand binary file '${input.newPath}'.`);
    }
    return decodeGitText(bytes);
  });

  // Staged reads HEAD -> index, Unstaged reads index -> disk. The original views
  // retain HEAD/merge-base -> disk, independent of any staged intermediate contents.
  const getReviewDiffFileContents = Effect.fn("getReviewDiffFileContents")(function* (
    input: ReviewDiffFileContentsInput,
  ) {
    const repositoryRoot = yield* runGitStdout(
      "GitVcsDriver.getReviewDiffFileContents.repositoryRoot",
      input.cwd,
      ["rev-parse", "--show-toplevel"],
    ).pipe(Effect.map((value) => value.replace(/\n$/, "")));
    if (repositoryRoot.length === 0) {
      return yield* reviewDiffFileError(input, "Could not resolve the Git repository root.");
    }
    const oldRevision =
      input.sourceKind === "unstaged"
        ? ""
        : input.sourceKind === "branch-range"
          ? (yield* resolveReviewMergeBase(input.cwd, null, input.baseRef ?? undefined)).mergeBase
          : (input.baseRef ?? "HEAD");
    const [oldContents, newContents] = yield* Effect.all(
      [
        input.changeType === "new"
          ? Effect.succeed("")
          : readReviewFileAtRevision(input, oldRevision, input.oldPath),
        input.changeType === "deleted"
          ? Effect.succeed("")
          : input.sourceKind === "staged"
            ? readReviewFileAtRevision(input, "", input.newPath)
            : readWorkingTreeReviewFile(input, repositoryRoot),
      ],
      { concurrency: 2 },
    );
    return { oldContents, newContents };
  });

  const readConfigValue = yield* makeCachedGitConfigReader((cwd, key) =>
    runGitStdout("GitVcsDriver.readConfigValue", cwd, ["config", "--get", key], true).pipe(
      Effect.map((stdout) => trimAsciiWhitespace(stdout) || null),
    ),
  );

  const readBranchBase: GitVcsDriver.GitVcsDriver["Service"]["readBranchBase"] = Effect.fn(
    "GitVcsDriver.readBranchBase",
  )(function* (cwd, branch) {
    const base = yield* readConfigValue(cwd, branchBaseConfigKey(branch));
    return base ?? (yield* readConfigValue(cwd, legacyBranchBaseConfigKey(branch)));
  });

  const resolveBranchBase = Effect.fn("GitVcsDriver.resolveBranchBase")(function* (
    cwd: string,
    refName: string,
  ) {
    const result = yield* executeGitWithStableDiagnostics(
      "GitVcsDriver.resolveBranchName.resolveRef",
      cwd,
      ["rev-parse", "--symbolic-full-name", "--verify", "--end-of-options", refName],
      { allowNonZeroExit: true },
    );
    if (result.exitCode !== 0) {
      if (isUnresolvableBranchBaseRef(result.stderr, refName)) return null;
      const remoteName = yield* findPrimaryRemoteName(cwd).pipe(Effect.orElseSucceed(() => null));
      return remoteName && (yield* remoteBranchExists({ cwd, remoteName, refName }))
        ? { baseRef: `refs/remotes/${remoteName}/${refName}`, branchName: refName }
        : null;
    }
    const ref = trimAsciiWhitespace(result.stdout);
    if (ref.startsWith("refs/heads/")) return { baseRef: ref, branchName: ref.slice(11) };
    if (!ref.startsWith("refs/remotes/")) return null;
    const remoteNames = yield* listRemoteNames(cwd);
    const remoteRef = parseRemoteRefWithRemoteNames(
      ref.slice("refs/remotes/".length),
      remoteNames.toSorted((left, right) => right.length - left.length),
    );
    return remoteRef ? { baseRef: ref, branchName: remoteRef.branchName } : null;
  });

  const resolveBranchName = Effect.fn("GitVcsDriver.resolveBranchName")(function* (
    cwd: string,
    refName: string,
  ) {
    const base = yield* resolveBranchBase(cwd, refName);
    return base?.branchName ?? null;
  });

  const readGitRefsSnapshot = Effect.fn("readGitRefsSnapshot")(function* (gitCommonDir: string) {
    const fetchCwd =
      path.basename(gitCommonDir) === ".git" ? path.dirname(gitCommonDir) : gitCommonDir;
    const gitDirArgs = ["--git-dir", gitCommonDir] as const;
    const [refsResult, defaultRefResult, worktreeListResult, remoteNamesResult] = yield* Effect.all(
      [
        executeGitWithStableDiagnostics(
          "GitVcsDriver.listRefs.snapshotRefs",
          fetchCwd,
          [
            ...gitDirArgs,
            "for-each-ref",
            "--format=%(refname)%09%(committerdate:unix)%09%(symref)%09%(upstream)",
            "refs/heads",
            "refs/remotes",
          ],
          {
            timeoutMs: 30_000,
            maxOutputBytes: 16 * 1024 * 1024,
            fallbackErrorDetail: "Git ref snapshot enumeration failed.",
          },
        ),
        executeGit(
          "GitVcsDriver.listRefs.defaultRef",
          fetchCwd,
          [...gitDirArgs, ...remoteHeadRefArgs("origin")],
          {
            timeoutMs: 5_000,
            allowNonZeroExit: true,
          },
        ),
        executeWorktreeList("GitVcsDriver.listRefs.worktreeList", fetchCwd, gitDirArgs, {
          timeoutMs: 30_000,
          allowNonZeroExit: true,
          maxOutputBytes: 16 * 1024 * 1024,
        }),
        executeGit("GitVcsDriver.listRefs.remoteNames", fetchCwd, [...gitDirArgs, "remote"], {
          timeoutMs: 5_000,
          allowNonZeroExit: true,
        }),
      ],
      { concurrency: 2 },
    );

    const remoteNamesInGitOrder =
      remoteNamesResult.exitCode === 0 ? parseRemoteNamesInGitOrder(remoteNamesResult.stdout) : [];
    const remoteNames =
      remoteNamesResult.exitCode === 0 ? parseRemoteNames(remoteNamesResult.stdout) : [];
    if (remoteNamesResult.exitCode !== 0 && remoteNamesResult.stderr.trim().length > 0) {
      yield* Effect.logWarning(
        `GitVcsDriver.listRefs: remote name lookup returned code ${remoteNamesResult.exitCode} for ${gitCommonDir}: ${remoteNamesResult.stderr.trim()}. Falling back to an empty remote name list.`,
      );
    }
    const originDefaultBranch =
      defaultRefResult.exitCode === 0
        ? parseDefaultBranchFromRemoteHeadRef(defaultRefResult.stdout, "origin")
        : null;
    const parsedWorktreeEntries =
      worktreeListResult.exitCode === 0
        ? [...parseWorktreeBranchPaths(worktreeListResult.stdout)].map(
            ([branchName, worktreePath]) =>
              [branchName, path.normalize(path.resolve(worktreePath))] as const,
          )
        : [];
    // Without `core.worktree`, Git reports a separate git dir as the main checkout.
    const normalizedGitCommonDir = path.normalize(path.resolve(gitCommonDir));
    const existingWorktreeEntries = yield* Effect.filter(
      parsedWorktreeEntries,
      ([, worktreePath]) =>
        worktreePath === normalizedGitCommonDir
          ? Effect.succeed(false)
          : fileSystem.stat(worktreePath).pipe(
              Effect.as(true),
              Effect.orElseSucceed(() => false),
            ),
      { concurrency: 16 },
    );
    const worktreeMap = new Map(existingWorktreeEntries);
    const fallbackRemoteName = fallbackDefaultRemote(originDefaultBranch, remoteNamesInGitOrder);
    const defaultBranch =
      fallbackRemoteName === null
        ? originDefaultBranch
        : yield* resolveDefaultBranchName(fetchCwd, fallbackRemoteName, gitDirArgs);
    const defaultRemoteName = fallbackRemoteName ?? "origin";
    const localBranches: Array<{ readonly ref: VcsRef; readonly lastCommit: number }> = [];
    const remoteBranches: Array<{ readonly ref: VcsRef; readonly lastCommit: number }> = [];

    for (const line of refsResult.stdout.split("\n")) {
      if (line.length === 0) continue;
      const [fullRefName, lastCommitRaw, symbolicTarget, upstreamRef] = line.split("\t");
      if (!fullRefName || symbolicTarget) continue;
      const parsedLastCommit = Number.parseInt(lastCommitRaw ?? "0", 10);
      const lastCommit = Number.isFinite(parsedLastCommit) ? parsedLastCommit : 0;

      if (fullRefName.startsWith("refs/heads/")) {
        const name = fullRefName.slice("refs/heads/".length);
        localBranches.push({
          ref: {
            name,
            current: false,
            isRemote: false,
            isDefault: name === defaultBranch,
            worktreePath: worktreeMap.get(name) ?? null,
            ...(upstreamRef ? { upstreamRef } : {}),
          },
          lastCommit,
        });
        continue;
      }
      if (!fullRefName.startsWith("refs/remotes/")) continue;

      const name = fullRefName.slice("refs/remotes/".length);
      const parsedRemoteRef = parseRemoteRefWithRemoteNames(name, remoteNames);
      const remoteBranch: VcsRef = {
        name,
        current: false,
        isRemote: true,
        isDefault:
          defaultBranch !== null &&
          parsedRemoteRef?.remoteName === defaultRemoteName &&
          parsedRemoteRef.branchName === defaultBranch,
        worktreePath: null,
        ...(parsedRemoteRef ? { remoteName: parsedRemoteRef.remoteName } : {}),
      };
      remoteBranches.push({ ref: remoteBranch, lastCommit });
    }

    const byRecencyThenName = (
      left: { readonly ref: VcsRef; readonly lastCommit: number },
      right: { readonly ref: VcsRef; readonly lastCommit: number },
    ) =>
      left.lastCommit !== right.lastCommit
        ? right.lastCommit - left.lastCommit
        : left.ref.name.localeCompare(right.ref.name);

    return {
      defaultBranch,
      localBranches: localBranches.toSorted(byRecencyThenName).map(({ ref }) => ref),
      remoteBranches: remoteBranches.toSorted(byRecencyThenName).map(({ ref }) => ref),
      hasPrimaryRemote: remoteNames.length > 0,
    } satisfies GitRefsSnapshot;
  });

  const { epochs: listRefsEpochByCommonDir, advance: advanceEpoch } = makeRefEpochs(
    LIST_REFS_SNAPSHOT_CACHE_CAPACITY,
  );
  const { current: currentListRefsGeneration, bump: bumpListRefsGeneration } = makeRefGenerations(
    LIST_REFS_SNAPSHOT_CACHE_CAPACITY,
  );
  const listRefsSnapshotCache = yield* Cache.makeWith(
    (cacheKey: GitRefsSnapshotCacheKey) => readGitRefsSnapshot(cacheKey.gitCommonDir),
    {
      capacity: LIST_REFS_SNAPSHOT_CACHE_CAPACITY,
      timeToLive: (exit) => (Exit.isSuccess(exit) ? LIST_REFS_SNAPSHOT_CACHE_TTL : Duration.zero),
    },
  );
  const advanceListRefsEpoch = (gitCommonDir: string) =>
    advanceEpoch(gitCommonDir, (epoch) =>
      Cache.invalidate(listRefsSnapshotCache, new GitRefsSnapshotCacheKey({ gitCommonDir, epoch })),
    );
  const listRefsRefreshSnapshotCache = yield* Cache.makeWith(
    (cacheKey: GitRefsRefreshCacheKey) =>
      advanceListRefsEpoch(cacheKey.gitCommonDir).pipe(
        Effect.flatMap((epoch) =>
          Cache.get(
            listRefsSnapshotCache,
            new GitRefsSnapshotCacheKey({ gitCommonDir: cacheKey.gitCommonDir, epoch }),
          ),
        ),
      ),
    {
      capacity: LIST_REFS_SNAPSHOT_CACHE_CAPACITY,
      timeToLive: (exit) =>
        Exit.isSuccess(exit) ? LIST_REFS_REFRESH_COALESCE_TTL : LIST_REFS_REFRESH_FAILURE_COOLDOWN,
    },
  );
  const resolveListRefsSnapshot = Effect.fn("resolveListRefsSnapshot")(function* (
    gitCommonDir: string,
    refresh: boolean,
  ) {
    while (true) {
      const generation = currentListRefsGeneration(gitCommonDir);
      const currentEpoch = listRefsEpochByCommonDir.get(gitCommonDir);
      const snapshot =
        refresh || currentEpoch === undefined
          ? // Cache the entire snapshot read so slow scans stay single-flight beyond the coalescing TTL.
            yield* Cache.get(
              listRefsRefreshSnapshotCache,
              new GitRefsRefreshCacheKey({ gitCommonDir, generation }),
            )
          : yield* Cache.get(
              listRefsSnapshotCache,
              new GitRefsSnapshotCacheKey({ gitCommonDir, epoch: currentEpoch }),
            );
      if (currentListRefsGeneration(gitCommonDir) === generation) {
        return snapshot;
      }
    }
  });
  const invalidateListRefsSnapshot = Effect.fn("invalidateListRefsSnapshot")(function* (
    cwd: string,
  ) {
    const repositoryPathsCacheKey = normalizeRepositoryPathsCacheKey(cwd);
    const repositoryPaths = yield* Cache.get(repositoryPathsCache, repositoryPathsCacheKey);
    if (repositoryPaths === null) return;
    const previousGeneration = currentListRefsGeneration(repositoryPaths.gitCommonDir);
    bumpListRefsGeneration(repositoryPaths.gitCommonDir);
    yield* advanceListRefsEpoch(repositoryPaths.gitCommonDir);
    yield* Cache.invalidate(
      listRefsRefreshSnapshotCache,
      new GitRefsRefreshCacheKey({
        gitCommonDir: repositoryPaths.gitCommonDir,
        generation: previousGeneration,
      }),
    );
    yield* Cache.invalidate(repositoryPathsRefreshCache, repositoryPathsCacheKey);
    yield* Cache.invalidate(repositoryPathsCache, repositoryPathsCacheKey);
  });

  const listRefs: GitVcsDriver.GitVcsDriver["Service"]["listRefs"] = Effect.fn("listRefs")(
    function* (input) {
      const repositoryPaths = yield* resolveRepositoryPaths(input.cwd, input.refresh === true).pipe(
        Effect.catchTags({
          GitCommandError: (error) =>
            isMissingGitCwdError(error) ? Effect.succeed(null) : Effect.fail(error),
        }),
      );
      if (repositoryPaths === null) {
        return {
          refs: [],
          isRepo: false,
          hasPrimaryRemote: false,
          nextCursor: null,
          totalCount: 0,
        };
      }

      // Both caches outlive a checkout made outside GOAT, so this checkout's branch is read
      // on every call and replaces whatever the cached snapshot claims for it.
      const [snapshot, currentBranch] = yield* Effect.all(
        [
          resolveListRefsSnapshot(repositoryPaths.gitCommonDir, input.refresh === true),
          readCurrentBranch("GitVcsDriver.listRefs.currentBranch", input.cwd).pipe(
            Effect.orElseSucceed(() => repositoryPaths.currentBranch),
          ),
        ],
        { concurrency: 2 },
      );
      // NTFS folds case, so git's `C:/Users/Super/repo` is the stored `C:\Users\super\repo`.
      const worktreeRoot =
        hostPlatform === "win32" && repositoryPaths.worktreeRoot !== null
          ? normalizeProjectPathForComparison(repositoryPaths.worktreeRoot)
          : repositoryPaths.worktreeRoot;
      const isCurrentWorktree = (worktreePath: string | null) =>
        worktreePath !== null &&
        (hostPlatform === "win32"
          ? normalizeProjectPathForComparison(worktreePath)
          : worktreePath) === worktreeRoot;

      // The snapshot misses a branch created outside GOAT until it refreshes. An unborn HEAD
      // names a branch with no ref yet, so the ref must exist before it is listed.
      const currentBranchUnlisted =
        currentBranch !== null && !snapshot.localBranches.some((ref) => ref.name === currentBranch);
      const unlistedCurrentBranch: ReadonlyArray<VcsRef> =
        currentBranchUnlisted &&
        (yield* branchExists(input.cwd, currentBranch).pipe(Effect.orElseSucceed(() => false)))
          ? [
              {
                name: currentBranch,
                current: true,
                isRemote: false,
                isDefault: currentBranch === snapshot.defaultBranch,
                worktreePath: repositoryPaths.worktreeRoot,
              },
            ]
          : [];
      const listedBranches = snapshot.localBranches.map((ref) => {
        const current = ref.name === currentBranch;
        return {
          ...ref,
          worktreePath:
            repositoryPaths.worktreeRoot === null
              ? ref.worktreePath
              : current
                ? repositoryPaths.worktreeRoot
                : isCurrentWorktree(ref.worktreePath)
                  ? null
                  : ref.worktreePath,
          current,
        };
      });
      const localBranches = [...unlistedCurrentBranch, ...listedBranches];
      const combinedBranches = input.includeMatchingRemoteRefs
        ? [...localBranches, ...snapshot.remoteBranches]
        : dedupeRemoteBranchesWithLocalMatches([...localBranches, ...snapshot.remoteBranches]);
      const allBranches = combinedBranches.toSorted((left, right) => {
        const leftPriority = left.current ? 0 : left.isDefault ? 1 : 2;
        const rightPriority = right.current ? 0 : right.isDefault ? 1 : 2;
        return leftPriority - rightPriority;
      });
      const branchesForKind =
        input.refKind === "local"
          ? allBranches.filter((ref) => !ref.isRemote)
          : input.refKind === "remote"
            ? allBranches.filter((ref) => ref.isRemote)
            : allBranches;
      const refs = paginateBranches({
        refs: filterBranchesForListQuery(branchesForKind, input.query),
        cursor: input.cursor,
        limit: input.limit,
      });

      return {
        ...(repositoryPaths.isAtRepositoryRoot === undefined
          ? {}
          : { isAtRepositoryRoot: repositoryPaths.isAtRepositoryRoot }),
        refs: [...refs.refs],
        isRepo: true,
        hasPrimaryRemote: snapshot.hasPrimaryRemote,
        nextCursor: refs.nextCursor,
        totalCount: refs.totalCount,
      };
    },
  );

  const readBranchTip = (cwd: string, branch: string) =>
    executeGit(
      "GitVcsDriver.readBranchTip",
      cwd,
      ["rev-parse", "--verify", "--quiet", `refs/heads/${branch}^{commit}`],
      { allowNonZeroExit: true, timeoutMs: 10_000 },
    ).pipe(Effect.map((result) => (result.exitCode === 0 ? result.stdout.trim() : null)));

  const inspectExistingBranch: GitVcsDriver.GitVcsDriver["Service"]["inspectExistingBranch"] =
    Effect.fn("inspectExistingBranch")(function* (input) {
      const tip = yield* readBranchTip(input.cwd, input.branch);
      if (tip === null) return null;
      const baseSha = (yield* runGitStdout("GitVcsDriver.inspectExistingBranch.base", input.cwd, [
        "rev-parse",
        "--verify",
        "--end-of-options",
        `${input.baseRef}^{commit}`,
      ])).trim();
      // A record whose folder is gone still claims the branch until pruned.
      yield* runGit("GitVcsDriver.inspectExistingBranch.prune", input.cwd, ["worktree", "prune"], {
        timeoutMs: 15_000,
      });
      const checkout = (yield* readWorktreeRecords(
        "GitVcsDriver.inspectExistingBranch.find",
        input.cwd,
      )).find((record) => record.branch === `refs/heads/${input.branch}`);
      if (checkout?.lockReason?.startsWith("goat-create-")) {
        const originalReason = checkout.lockReason;
        const holderState = yield* Effect.sync(() => worktreeCreationHolder(originalReason));
        const recovered =
          holderState === "dead"
            ? yield* tryWithWorkspaceSubtree(
                checkout.path,
                Effect.gen(function* () {
                  const current = (yield* readWorktreeRecords(
                    "GitVcsDriver.recheckCreationLock",
                    input.cwd,
                  )).find((record) => isSameWorktreePath(record.path, checkout.path, hostPlatform));
                  if (current?.lockReason !== originalReason || current.branch !== checkout.branch)
                    return false;
                  yield* runGit("GitVcsDriver.recoverCreationLock", input.cwd, [
                    "worktree",
                    "unlock",
                    "--",
                    current.path,
                  ]);
                  return true;
                }),
              ).pipe(Effect.orElseSucceed(() => Option.none()))
            : Option.none();
        if (!Option.getOrElse(recovered, () => false)) {
          const recovery =
            holderState === "live"
              ? "It is still being prepared."
              : 'GOAT cannot tell if it is still being prepared. After confirming no GOAT setup is using it, run git worktree unlock -- "<checkout path>" from the project, then retry.';
          return yield* new GitCommandError({
            operation: "GitVcsDriver.inspectExistingBranch",
            command: "git worktree list",
            cwd: input.cwd,
            reason: "branch_already_exists",
            detail: `Branch ${input.branch} has a reserved checkout at ${checkout.path}. ${recovery}`,
          });
        }
      }
      const worktreePath = checkout?.path ?? null;
      const uniqueCommits = Number(
        (yield* runGitStdout("GitVcsDriver.inspectExistingBranch.count", input.cwd, [
          "rev-list",
          "--count",
          "--end-of-options",
          `${baseSha}..${tip}`,
        ])).trim(),
      );
      const dirty =
        worktreePath !== null &&
        (yield* runGitStdout("GitVcsDriver.inspectExistingBranch.status", worktreePath, [
          "-c",
          "status.showUntrackedFiles=normal",
          "status",
          "--porcelain",
        ])).trim() !== "";
      return { tip, baseSha, uniqueCommits, worktreePath, dirty };
    });

  /** The project file as committed at `ref`, which is what the new worktree will contain. */
  const readProjectFileAtRef = Effect.fn("GitVcsDriver.readProjectFileAtRef")(function* (
    cwd: string,
    ref: string,
  ) {
    for (const name of [GOAT_PROJECT_FILE_NAME, LEGACY_PROJECT_FILE_NAME]) {
      const result = yield* executeGit(
        "GitVcsDriver.readProjectFileAtRef",
        cwd,
        ["show", `${ref}:${name}`],
        { allowNonZeroExit: true, timeoutMs: 10_000 },
      );
      if (result.exitCode === 0) return parseGoatProjectFile(result.stdout);
    }
    return null;
  });

  // A sparse worktree replays post-checkout through `git hook run` (Git 2.36+); without it,
  // a new worktree's hook would see the wrong arguments, so older Git checks out fully.
  const supportsHookRun = makeHookRunProbe(executeGit, hostPlatform);

  const readWorktreeSparseCheckout = Effect.fn("GitVcsDriver.readWorktreeSparseCheckout")(
    function* (cwd: string, ref: string) {
      const file = yield* readProjectFileAtRef(cwd, ref).pipe(
        Effect.catchTags({
          GitCommandError: (cause) =>
            Effect.logWarning("Could not read the project file; checking out every file", {
              cause,
            }).pipe(Effect.as(null)),
        }),
      );
      const excluded = file?.worktreeSparseExclude ?? [];
      const patterns = worktreeSparseCheckoutPatterns(excluded);
      if (patterns === null) return null;
      if (!(yield* supportsHookRun(cwd))) {
        yield* Effect.logWarning("Git lacks git hook run; checking out every file");
        return null;
      }
      return { patterns, excluded };
    },
  );

  const applyWindowsCheckoutSettings = Effect.fn("GitVcsDriver.applyWindowsCheckoutSettings")(
    function* (cwd: string) {
      const current = new Map<string, string | null>();
      for (const { key } of WINDOWS_CHECKOUT_SETTINGS) {
        current.set(key, yield* readConfigValue(cwd, key));
      }
      const missing = missingWindowsCheckoutSettings((key) => current.get(key) ?? null);
      for (const setting of missing) {
        yield* runGit(
          "GitVcsDriver.applyWindowsCheckoutSettings",
          cwd,
          ["config", "--local", setting.key, setting.value],
          { writesSharedConfig: true, retryConfigLock: true, env: { LC_ALL: "C" } },
        );
      }
      if (missing.length > 0) {
        yield* Effect.logInfo("Turned on Windows checkout settings for this repository", {
          cwd,
          keys: missing.map((setting) => setting.key),
        });
      }
    },
    // Tuning is best effort; a repository whose config cannot be written still checks out.
    Effect.catchTags({
      GitCommandError: (cause) =>
        Effect.logWarning("Could not apply Windows checkout settings", { cause }),
    }),
  );

  const createWorktree: GitVcsDriver.GitVcsDriver["Service"]["createWorktree"] = Effect.fn(
    "createWorktree",
  )(function* (input, options) {
    yield* refuseOptionLikeRefName("GitVcsDriver.createWorktree", input.cwd, input.refName);
    yield* refuseOptionLikeRefName("GitVcsDriver.createWorktree", input.cwd, input.newRefName);
    const targetBranch = input.newRefName ?? input.refName;
    let worktreePath = input.path === null ? null : path.resolve(input.cwd, input.path);
    let legacyPath: string | null = null;
    const progress = options?.progress;
    if (worktreePath == null) {
      const repository = yield* resolveRepositoryPathsUncached(input.cwd);
      const repoName = path.basename(repository?.worktreeRoot ?? path.resolve(input.cwd));
      const names = yield* generatedWorktreeNames(
        targetBranch,
        repository?.gitCommonDir ?? path.resolve(input.cwd),
        hostPlatform,
        options?.reuseExistingBranch === true && input.newRefName !== undefined,
      ).pipe(
        Effect.provideService(SecureRandom.SecureRandom, random),
        Effect.provideService(Digest.Digest, digest),
      );
      const location = yield* resolveAvailableWorktreesDirectory(
        {
          setting: options?.worktreesDirectory ?? "",
          defaultDir: worktreesDir,
        },
        fileSystem,
        path,
      );
      if (location.unavailable !== null) {
        const unavailable = location.unavailable;
        yield* Effect.logWarning(
          `Worktree location "${location.configured}" ${describeWorktreesDirectoryUnavailable(unavailable.reason)}; using ${location.directory}`,
        );
        if (progress?.onWorktreesDirectoryFallback) {
          yield* progress.onWorktreesDirectoryFallback({ ...location, unavailable });
        }
      }
      worktreePath = path.join(location.directory, repoName, names.current);
      if (names.legacy !== null) legacyPath = path.join(location.directory, repoName, names.legacy);
    }
    let targetPath = worktreePath;
    const newBranch = input.newRefName;
    const reuse = newBranch !== undefined && options?.reuseExistingBranch === true;
    const state = reuse
      ? yield* inspectExistingBranch({ cwd: input.cwd, branch: newBranch, baseRef: input.refName })
      : null;
    const existingTip = newBranch
      ? reuse
        ? (state?.tip ?? null)
        : yield* readBranchTip(input.cwd, newBranch)
      : null;
    let existing: "reused" | "added" | null = null;
    if (newBranch && state !== null) {
      const checkedOutAt = state.worktreePath;
      const startSha = state.baseSha;
      const conflict = (problem: string) =>
        new GitCommandError({
          operation: "GitVcsDriver.createWorktree",
          command: "git worktree add",
          cwd: input.cwd,
          reason: "branch_already_exists",
          detail: existingBranchConflictDetail({
            branch: newBranch,
            problem,
            worktreePath: checkedOutAt,
            suggestedPath: targetPath,
          }),
        });
      if (state.uniqueCommits > 0) {
        return yield* conflict(uniqueCommitsProblem(state.uniqueCommits, input.refName));
      }
      if (checkedOutAt !== null) {
        const matchesLegacy = yield* matchesLegacyWorktree(
          fileSystem,
          legacyPath,
          checkedOutAt,
          (a, b) => isSameWorktreePath(a, b, hostPlatform),
        );
        const realTarget = yield* fileSystem
          .realPath(targetPath)
          .pipe(Effect.orElseSucceed(() => targetPath));
        if (
          !isSameWorktreePath(checkedOutAt, targetPath, hostPlatform) &&
          !isSameWorktreePath(checkedOutAt, realTarget, hostPlatform) &&
          !matchesLegacy
        ) {
          return yield* conflict(
            `is checked out at ${checkedOutAt}, outside this launch's worktree folder ${targetPath}`,
          );
        }
        if (state.dirty) {
          return yield* conflict(`its worktree ${checkedOutAt} has uncommitted changes`);
        }
        if (matchesLegacy) worktreePath = targetPath = checkedOutAt;
        const reused = yield* tryWithWorkspaceLease(
          checkedOutAt,
          Effect.gen(function* () {
            const current = yield* inspectExistingBranch({
              cwd: input.cwd,
              branch: newBranch,
              baseRef: input.refName,
            });
            if (
              current?.worktreePath !== checkedOutAt ||
              current.tip !== existingTip ||
              current.dirty
            )
              return yield* conflict("changed while GOAT was checking its worktree");
            if (existingTip !== startSha) {
              yield* runGit("GitVcsDriver.createWorktree.fastForward", checkedOutAt, [
                "merge",
                "--ff-only",
                "--quiet",
                startSha,
              ]);
            }
          }),
        ).pipe(
          Effect.catchTags({
            WorkspaceLeaseUnavailableError: (error) => Effect.fail(conflict(error.message)),
          }),
        );
        if (Option.isNone(reused)) return yield* conflict("has a worktree that is in use");
        existing = "reused";
      } else {
        if (existingTip !== startSha) {
          yield* runGit("GitVcsDriver.createWorktree.fastForward", input.cwd, [
            "branch",
            "--force",
            "--",
            newBranch,
            startSha,
          ]);
        }
        existing = "added";
      }
      if (progress?.onExistingBranch) {
        yield* progress.onExistingBranch({
          worktree: existing,
          fastForwarded: existingTip !== startSha,
        });
      }
    }
    if (input.path === null && existing !== "reused")
      targetPath = worktreePath = yield* availableWorktreePath(fileSystem, input.cwd, worktreePath);
    const addHelp =
      existing === "reused"
        ? null
        : yield* executeGit(
            "GitVcsDriver.createWorktree.capabilities",
            input.cwd,
            ["worktree", "add", "-h"],
            { allowNonZeroExit: true },
          );
    const lockOnAdd =
      addHelp !== null && `${addHelp.stdout}\n${addHelp.stderr}`.includes("--reason");
    const lockReason =
      existing === "reused" ? null : worktreeCreationReason(yield* random.uuidV4());
    const args = [
      "worktree",
      "add",
      ...(lockOnAdd && lockReason !== null ? ["--lock", "--reason", lockReason] : []),
      ...(newBranch && existing === null ? ["-b", newBranch] : []),
      "--",
      worktreePath,
      existing === "added" ? (newBranch ?? input.refName) : input.refName,
    ];
    const onCheckoutProgress = progress?.onCheckoutProgress;
    const pathExisted = yield* fileSystem.exists(targetPath).pipe(Effect.orElseSucceed(() => true));
    const registration = Effect.fn("GitVcsDriver.createWorktree.registration")(function* () {
      if (lockReason === null) return;
      const physicalPath = yield* fileSystem
        .realPath(targetPath)
        .pipe(Effect.orElseSucceed(() => targetPath));
      const records = yield* readWorktreeRecords(
        "GitVcsDriver.createWorktree.registrationList",
        input.cwd,
      );
      return records.find(
        (record) =>
          record.lockReason === lockReason &&
          (isSameWorktreePath(record.path, targetPath, hostPlatform) ||
            isSameWorktreePath(record.path, physicalPath, hostPlatform)),
      );
    });
    const unlock = (ownedPath: string) =>
      runGit("GitVcsDriver.createWorktree.unlock", input.cwd, [
        "worktree",
        "unlock",
        "--",
        ownedPath,
      ]);
    const release = Effect.fn("GitVcsDriver.createWorktree.release")(
      function* () {
        const owned = yield* registration();
        if (owned !== undefined) yield* unlock(owned.path);
      },
      Effect.catchCause((cause) =>
        Effect.logWarning("could not unlock the created worktree", {
          worktreePath: targetPath,
          cause,
        }),
      ),
    );
    if (hostPlatform === "win32" && existing !== "reused") {
      yield* applyWindowsCheckoutSettings(input.cwd);
    }
    const [configuredCheckoutWorkers, base] = yield* Effect.all(
      [
        readConfigValue(input.cwd, "checkout.workers"),
        input.newRefName && input.baseRefName
          ? resolveBranchBase(input.cwd, input.baseRefName)
          : Effect.succeed(null),
      ],
      { concurrency: "unbounded" },
    );
    const checkoutWorkers = configuredCheckoutWorkers ?? defaultCheckoutWorkers(hostPlatform);
    // Writes files for the new worktree. Every output line, a hook's included, counts as
    // progress. Git runs post-checkout only after the worktree is complete and unlocked, so
    // a post-checkout hook that goes silent costs the hook, not the checkout. Earlier hooks,
    // such as reference-transaction while the branch is created, run before any file lands.
    const runCheckoutCommand = (
      operation: string,
      cwd: string,
      commandArgs: string[],
      hook?: string,
    ) => {
      let postCheckoutStarted = hook !== undefined;
      return executeGitWithStableDiagnostics(
        operation,
        cwd,
        [
          "-c",
          `checkout.workers=${checkoutWorkers}`,
          ...(commandArgs[0] === "worktree" && commandArgs.includes("-b")
            ? ["-c", "branch.autoSetupMerge=false"]
            : []),
          ...commandArgs,
        ],
        {
          fallbackErrorDetail: "git worktree add failed",
          stallTimeoutMs: WORKTREE_ADD_STALL_TIMEOUT_MS,
          // A hook installing dependencies can print far more than the buffered copy keeps.
          appendTruncationMarker: true,
          keepLineCallbacksAfterTruncation: true,
          env: {
            // Git only prints checkout progress when stderr is a tty or the delay
            // elapsed. GIT_PROGRESS_DELAY=0 forces it through the pipe.
            GIT_PROGRESS_DELAY: "0",
            ...(hook === undefined ? {} : { GOAT_POST_CHECKOUT_HOOK: hook }),
            ...(options?.skipSetupHook ? { GOAT_WORKTREE_SETUP: "0" } : {}),
          },
          progress: {
            onStderrLine: (line) => {
              const parsed = onCheckoutProgress ? parseGitCheckoutProgressLine(line) : null;
              return parsed && onCheckoutProgress ? onCheckoutProgress(parsed) : Effect.void;
            },
            onHookStarted: (hookName) =>
              Effect.suspend(() => {
                if (hookName !== "post-checkout") return Effect.void;
                postCheckoutStarted = true;
                return progress?.onHookStarted?.(hookName) ?? Effect.void;
              }),
          },
        },
      ).pipe(
        Effect.asVoid,
        Effect.catchTags({
          GitCommandError: (error) => {
            const hookName = "post-checkout";
            if (error.reason !== "stalled" || !postCheckoutStarted) return Effect.fail(error);
            // On Windows the hook keeps running after git is stopped: Git Bash re-creates
            // processes on exec, which detaches them from git's process tree, so neither
            // killing git nor taskkill /T reaches it. Thread launches skip this repository's
            // dependency-installing hook (skipSetupHook), so it does not race their setup step.
            return Effect.logWarning("Git hook stalled after checkout; keeping the worktree", {
              worktreePath: targetPath,
              hookName,
              detail: error.detail,
            }).pipe(
              Effect.andThen(
                progress?.onHookStalled?.({ hookName, detail: error.detail }) ?? Effect.void,
              ),
            );
          },
        }),
      );
    };
    if (existing !== "reused") {
      let transferred = false;
      const sparse = yield* readWorktreeSparseCheckout(
        input.cwd,
        existing === "added" ? newBranch! : input.refName,
      );
      const root = yield* readWorktreeRoot(executeGit, path, input.cwd);
      const canReplayHook =
        sparse !== null || (root.checkoutApart && (yield* supportsHookRun(input.cwd)));
      yield* Effect.gen(function* () {
        if (options?.beforeAdd) yield* options.beforeAdd(targetPath);
        if (sparse === null && !root.checkoutApart) {
          yield* runCheckoutCommand("GitVcsDriver.createWorktree", input.cwd, [...args]);
          if (root.pin) yield* pinWorktreeRoot(executeGit, fileSystem, targetPath);
          return;
        }
        // --no-checkout writes no files and runs no hook, so the patterns apply before
        // the first file lands; checkout -f then fills the worktree around them.
        const [worktreeVerb, addVerb, ...rest] = args;
        yield* runCheckoutCommand("GitVcsDriver.createWorktree", input.cwd, [
          worktreeVerb!,
          addVerb!,
          "--no-checkout",
          ...rest,
        ]);
        if (sparse !== null) {
          yield* runGit(
            "GitVcsDriver.createWorktree.sparseCheckout",
            targetPath,
            ["sparse-checkout", "set", "--no-cone", "--stdin"],
            { stdin: sparse.patterns },
          );
        }
        if (root.pin) yield* pinWorktreeRoot(executeGit, fileSystem, targetPath);
        // checkout prints progress to a pipe only when asked, and would run post-checkout as a
        // same-commit switch. Hooks are off for it, then post-checkout runs with the
        // all-zero previous HEAD a new worktree gets, which is how hooks tell one apart.
        yield* runCheckoutCommand("GitVcsDriver.createWorktree.checkout", targetPath, [
          "-c",
          `core.hooksPath=${hostPlatform === "win32" ? "NUL" : "/dev/null"}`,
          "checkout",
          "-f",
          "--progress",
        ]);
        if (sparse && progress?.onSparseCheckout) yield* progress.onSparseCheckout(sparse.excluded);
        yield* replayPostCheckout({
          git: executeGit,
          fileSystem,
          path,
          cwd: input.cwd,
          target: targetPath,
          canReplayHook,
          run: runCheckoutCommand,
          onStarted: () => progress?.onHookStarted?.("post-checkout") ?? Effect.void,
        });
      }).pipe(
        Effect.andThen(
          Effect.gen(function* () {
            if (!newBranch || existing !== null) return;
            const startPoint = input.refName === "-" ? "@{-1}" : input.refName;
            const startRef = yield* executeGit(
              "GitVcsDriver.createWorktree.resolveStartPoint",
              input.cwd,
              ["rev-parse", "--symbolic-full-name", startPoint],
              { allowNonZeroExit: true },
            );
            const symbolic = startRef.exitCode === 0 ? trimAsciiWhitespace(startRef.stdout) : "";
            if (symbolic.startsWith("refs/remotes/")) {
              yield* executeGitWithStableDiagnostics(
                "GitVcsDriver.createWorktree.track",
                input.cwd,
                ["branch", `--set-upstream-to=${symbolic}`, "--", newBranch],
                { writesSharedConfig: true, retryConfigLock: true },
              );
            }
          }),
        ),
        Effect.andThen(
          Effect.uninterruptible(
            Effect.gen(function* () {
              if (!lockOnAdd && lockReason !== null && progress?.onWorktreeOwnership) {
                yield* runGit("GitVcsDriver.createWorktree.lock", input.cwd, [
                  "worktree",
                  "lock",
                  "--reason",
                  lockReason,
                  "--",
                  targetPath,
                ]).pipe(
                  Effect.catch((cause) =>
                    Effect.logWarning("Git could not reserve the checkout for preparation", {
                      worktreePath: targetPath,
                      cause,
                    }),
                  ),
                );
              }
              yield* progress?.onWorktreeClaimed?.(targetPath) ?? Effect.void;
              if (progress?.onWorktreeOwnership !== undefined) {
                yield* progress.onWorktreeOwnership({
                  path: targetPath,
                  release: release(),
                });
                transferred = true;
              }
            }),
          ),
        ),
        Effect.catch((error) =>
          registration().pipe(
            Effect.option,
            Effect.flatMap((owned) =>
              Option.getOrUndefined(owned) === undefined
                ? Effect.fail(error)
                : Effect.fail(
                    new GitCommandError({
                      ...error,
                      detail: `${error.detail}. The unfinished checkout and branch were kept at ${targetPath}.`,
                    }),
                  ),
            ),
          ),
        ),
        Effect.ensuring(Effect.suspend(() => (transferred ? Effect.void : release()))),
      );

      yield* refreshNewWorktreeIndex(worktreePath, executeGit, fileSystem, path, serviceScope).pipe(
        Effect.catch((cause) =>
          Effect.logWarning("worktree index refresh failed", { worktreePath, cause }),
        ),
      );
    }

    // worktree add leaves submodules empty, potentially omitting project skills, tools or source.
    const hasSubmodules = yield* fileSystem
      .exists(path.join(worktreePath, ".gitmodules"))
      .pipe(Effect.orElseSucceed(() => false));
    let projectFileName = GOAT_PROJECT_FILE_NAME;
    const submoduleMode = !hasSubmodules
      ? { value: "none" as const, source: "environment" as const }
      : resolveProjectFileBackedSetting(
          "worktreeSubmodules",
          options?.submodules ?? null,
          options?.submodules != null
            ? null
            : yield* fileSystem
                .readFileString(path.join(worktreePath, GOAT_PROJECT_FILE_NAME))
                .pipe(
                  Effect.catchTags({
                    PlatformError: (error) => {
                      if (error.reason._tag !== "NotFound") return Effect.fail(error);
                      projectFileName = LEGACY_PROJECT_FILE_NAME;
                      return fileSystem.readFileString(path.join(worktreePath, projectFileName));
                    },
                  }),
                  Effect.flatMap((contents) => {
                    const file = parseGoatProjectFile(contents);
                    return file === null
                      ? Effect.logWarning(
                          `${projectFileName} is invalid; initializing submodules recursively`,
                          {
                            worktreePath,
                          },
                        ).pipe(Effect.as(null))
                      : Effect.succeed(file);
                  }),
                  Effect.orElseSucceed(() => null),
                ),
        );
    if (hasSubmodules && submoduleMode.value === "none" && progress?.onSubmodulesDisabled) {
      yield* progress.onSubmodulesDisabled({
        source: submoduleMode.source === "t3.json" ? "t3.json" : "settings",
      });
    }
    if (submoduleMode.value !== "none") {
      if (progress?.onSubmodulesStarted) {
        yield* progress.onSubmodulesStarted();
      }
      const onSubmoduleLine = progress?.onSubmoduleLine;
      const submoduleUpdate = (args: readonly string[]) =>
        runGit(
          "GitVcsDriver.createWorktree.updateSubmodules",
          worktreePath,
          ["submodule", "update", "--init", ...(onSubmoduleLine ? ["--progress"] : []), ...args],
          {
            timeoutMs: null,
            ...(onSubmoduleLine
              ? {
                  env: { LANGUAGE: "C" },
                  appendTruncationMarker: true,
                  keepLineCallbacksAfterTruncation: true,
                  progress: { onStdoutLine: onSubmoduleLine, onStderrLine: onSubmoduleLine },
                }
              : {}),
          },
        );
      yield* runGit(
        "GitVcsDriver.createWorktree.initSubmodules",
        worktreePath,
        ["submodule", "init"],
        { writesSharedConfig: true },
      ).pipe(
        Effect.andThen(
          Effect.gen(function* () {
            const candidates =
              existing === "reused" || pathExisted
                ? Effect.succeed([])
                : yield* captureEmptySubmodules({
                    cwd: worktreePath,
                    fs: fileSystem,
                    path,
                    git: (operation, cwd, args) => runGitStdout(operation, cwd, args),
                  }).pipe(Effect.orElseSucceed(() => Effect.succeed([])));

            yield* submoduleUpdate(submoduleMode.value === "recursive" ? ["--recursive"] : []).pipe(
              Effect.tapError(() =>
                Effect.gen(function* () {
                  const cloned = yield* candidates;
                  if (cloned.length > 0)
                    yield* submoduleUpdate(["--force", "--checkout", "--", ...cloned]);
                }).pipe(
                  Effect.catch((cause) =>
                    Effect.logWarning("could not check out cloned worktree submodules", {
                      worktreePath,
                      cause,
                    }),
                  ),
                ),
              ),
            );
          }),
        ),
        Effect.matchEffect({
          onFailure: (cause) =>
            Effect.logWarning("worktree submodule checkout failed; submodules may be incomplete", {
              worktreePath,
              cause,
            }).pipe(
              Effect.andThen(
                progress?.onSubmodulesFinished
                  ? progress.onSubmodulesFinished({ ok: false, detail: cause.message })
                  : Effect.void,
              ),
            ),
          onSuccess: () =>
            progress?.onSubmodulesFinished
              ? progress.onSubmodulesFinished({ ok: true, detail: null })
              : Effect.void,
        }),
      );
    }

    const newRefName = input.newRefName;
    if (newRefName && base) {
      yield* Effect.gen(function* () {
        yield* runGit(
          "GitVcsDriver.createWorktree.configureBaseRef",
          input.cwd,
          ["config", branchBaseConfigKey(newRefName), base.branchName],
          { writesSharedConfig: true, retryConfigLock: true, env: { LC_ALL: "C" } },
        );
        if (base.baseRef.startsWith("refs/remotes/")) {
          // The base key names a branch on the host; this one keeps the remote it came from.
          yield* runGit(
            "GitVcsDriver.createWorktree.configureComparisonRef",
            input.cwd,
            ["config", `branch.${input.newRefName}.t3-merge-base-ref`, base.baseRef],
            { writesSharedConfig: true, retryConfigLock: true, env: { LC_ALL: "C" } },
          );
        }
      }).pipe(
        Effect.catchTags({
          GitCommandError: () =>
            Effect.logWarning("worktree base-ref configuration failed; using base-branch fallback"),
        }),
      );
    }

    return {
      worktree: {
        path: worktreePath,
        refName: targetBranch,
      },
    };
  });

  const fetchRefIntoBranch: GitVcsDriver.GitVcsDriver["Service"]["fetchRefIntoBranch"] = Effect.fn(
    "GitVcsDriver.fetchRefIntoBranch",
  )(function* (input) {
    const remoteName = yield* resolvePrimaryRemoteName(input.cwd);
    yield* executeGit(
      "GitVcsDriver.fetchRefIntoBranch",
      input.cwd,
      [
        "fetch",
        "--quiet",
        "--no-tags",
        "--",
        remoteName,
        `+${input.ref}:refs/heads/${input.branch}`,
      ],
      {
        fallbackErrorDetail: "git fetch ref into branch failed",
      },
    );
  });

  const resolveCommit: GitVcsDriver.GitVcsDriver["Service"]["resolveCommit"] = Effect.fn(
    "resolveCommit",
  )(function* (input) {
    yield* refuseOptionLikeRefName("GitVcsDriver.resolveCommit", input.cwd, input.revision);
    const revision = input.revision === "-" ? "@{-1}" : input.revision;
    const commit = revision.startsWith(":/") ? revision : `${revision}^{commit}`;
    const commitSha = (yield* executeGitWithStableDiagnostics(
      "GitVcsDriver.resolveCommit",
      input.cwd,
      ["rev-parse", "--verify", commit],
    )).stdout.trim();

    return { commitSha };
  });

  const fetchRefCommit: GitVcsDriver.GitVcsDriver["Service"]["fetchRefCommit"] = Effect.fn(
    "GitVcsDriver.fetchRefCommit",
  )(function* (input) {
    const remoteName = yield* resolvePrimaryRemoteName(input.cwd);
    // No refspec destination: the ref lands in FETCH_HEAD (per worktree) instead of a branch,
    // which is the only way to read it while that branch is checked out somewhere.
    yield* executeGit(
      "GitVcsDriver.fetchRefCommit",
      input.cwd,
      ["fetch", "--quiet", "--no-tags", "--", remoteName, input.ref],
      {
        fallbackErrorDetail: "git fetch ref failed",
      },
    );

    return yield* resolveCommit({ cwd: input.cwd, revision: "FETCH_HEAD" });
  });

  const refreshCheckedOutBranch: GitVcsDriver.GitVcsDriver["Service"]["refreshCheckedOutBranch"] =
    Effect.fn("refreshCheckedOutBranch")(function* (input) {
      const { commitSha: headCommit } = yield* resolveCommit({ cwd: input.cwd, revision: "HEAD" });
      if (headCommit === input.targetCommit) {
        return { headCommit, moved: false, onTarget: true };
      }

      const worktreeChanges = yield* runGitStdout(
        "GitVcsDriver.refreshCheckedOutBranch.status",
        input.cwd,
        ["status", "--porcelain"],
      );
      if (worktreeChanges.trim().length > 0) {
        return { headCommit, moved: false, onTarget: false };
      }

      const isAncestor = yield* executeGit(
        "GitVcsDriver.refreshCheckedOutBranch.isAncestor",
        input.cwd,
        ["merge-base", "--is-ancestor", headCommit, input.targetCommit],
        { allowNonZeroExit: true },
      ).pipe(Effect.map((result) => result.exitCode === 0));
      if (!isAncestor) {
        return { headCommit, moved: false, onTarget: false };
      }

      yield* executeGit(
        "GitVcsDriver.refreshCheckedOutBranch.move",
        input.cwd,
        ["merge", "--ff-only", "--no-overwrite-ignore", input.targetCommit],
        {
          // Killing a slow checkout partway through strands a half-updated working tree.
          timeoutMs: null,
          stallTimeoutMs: WORKTREE_ADD_STALL_TIMEOUT_MS,
          fallbackErrorDetail: "git failed to move the checkout onto the pull request head",
        },
      );

      return { headCommit: input.targetCommit, moved: true, onTarget: true };
    });

  const fetchRemote = Effect.fn("fetchRemote")(function* (input: GitVcsDriver.GitFetchRemoteInput) {
    const args = ["fetch", "--quiet", "--", input.remoteName];
    const options = {
      env: STATUS_UPSTREAM_REFRESH_ENV,
      fallbackErrorDetail: `git fetch ${input.remoteName} failed`,
      timeoutMs: FETCH_REMOTE_TIMEOUT_MS,
    };
    // Another fetch in the same repository, such as the background status
    // poll, can win the race for a remote-tracking ref. The loser fails, but
    // the ref is free again by the time a rerun needs it, so retry once.
    const runFetch = (fetchArgs: readonly string[]) => {
      const run = executeGitWithStableDiagnostics(
        "GitVcsDriver.fetchRemote",
        input.cwd,
        fetchArgs,
        {
          ...options,
          allowNonZeroExit: true,
        },
      );
      return run.pipe(
        Effect.filterOrElse(
          (result) => !(result.exitCode !== 0 && isRefLockFailure(result.stderr)),
          (_result) => run,
        ),
      );
    };
    const fetchAll = runFetch(args).pipe(
      Effect.flatMap((result) =>
        result.exitCode === 0
          ? Effect.void
          : Effect.fail(
              new GitCommandError({
                ...gitCommandContext({
                  operation: "GitVcsDriver.fetchRemote",
                  cwd: input.cwd,
                  args,
                }),
                detail: fetchFailureDetail(result.stderr) ?? options.fallbackErrorDetail,
                ...(result.exitCode === null ? {} : { exitCode: result.exitCode }),
                stdoutLength: result.stdout.length,
                stderrLength: result.stderr.length,
              }),
            ),
      ),
    );
    if (input.refName === undefined) {
      return yield* fetchAll.pipe(Effect.as(true));
    }
    const branch =
      parseRemoteRefWithRemoteNames(input.refName, [input.remoteName])?.branchName ?? input.refName;
    const scopedArgs = [
      "fetch",
      "--quiet",
      "--no-tags",
      "--",
      input.remoteName,
      `+refs/heads/${branch}:refs/remotes/${input.remoteName}/${branch}`,
    ];
    const result = yield* runFetch(scopedArgs);
    if (result.exitCode === 0) return true;
    if (
      result.stderr.split(/\r?\n/).includes(`fatal: couldn't find remote ref refs/heads/${branch}`)
    ) {
      return false;
    }
    return yield* new GitCommandError({
      ...gitCommandContext({
        operation: "GitVcsDriver.fetchRemote",
        cwd: input.cwd,
        args: scopedArgs,
      }),
      detail: fetchFailureDetail(result.stderr) ?? options.fallbackErrorDetail,
      ...(result.exitCode === null ? {} : { exitCode: result.exitCode }),
      stdoutLength: result.stdout.length,
      stderrLength: result.stderr.length,
    });
  });

  const resolveRemoteTrackingCommit: GitVcsDriver.GitVcsDriver["Service"]["resolveRemoteTrackingCommit"] =
    Effect.fn("resolveRemoteTrackingCommit")(function* (input) {
      const remoteNames = yield* listRemoteNames(input.cwd);
      const parsedRemoteRef = parseRemoteRefWithRemoteNames(
        input.refName,
        remoteNames.toSorted((left, right) => right.length - left.length),
      );
      const remoteRefName =
        parsedRemoteRef?.remoteRef ?? `${input.fallbackRemoteName}/${input.refName}`;
      const commitSha = yield* runGitStdout("GitVcsDriver.resolveRemoteTrackingCommit", input.cwd, [
        "rev-parse",
        "--verify",
        `refs/remotes/${remoteRefName}^{commit}`,
      ]).pipe(Effect.map((stdout) => stdout.trim()));

      return { commitSha, remoteRefName };
    });

  const resolveWorktreeBaseRemote: GitVcsDriver.GitVcsDriver["Service"]["resolveWorktreeBaseRemote"] =
    Effect.fn("resolveWorktreeBaseRemote")(function* (input) {
      const refName = input.refName.replace(/^refs\/heads\//, "");
      const remoteNames = (yield* listRemoteNames(input.cwd)).toSorted(
        (left, right) => right.length - left.length,
      );
      // Upstream atoms read config even before the tracking ref has been fetched.
      // Match the exact local ref: for-each-ref also returns its descendants.
      const localBranch = yield* runGitStdout("GitVcsDriver.resolveWorktreeBaseRemote", input.cwd, [
        "for-each-ref",
        "--format=%(refname)\t%(upstream:remotename)\t%(upstream:remoteref)",
        `refs/heads/${refName}`,
      ]).pipe(
        Effect.map((stdout) =>
          stdout
            .split("\n")
            .map((line) => line.split("\t"))
            .find(([name]) => name === `refs/heads/${refName}`),
        ),
      );
      let target: { remoteName: string; branchName: string } | null;
      if (localBranch) {
        // A remote of "." tracks another local branch; it is not a remote name.
        const [, remoteName = "", merge = ""] = localBranch;
        target =
          remoteNames.includes(remoteName) && merge.startsWith("refs/heads/")
            ? { remoteName, branchName: merge.slice("refs/heads/".length) }
            : null;
      } else {
        target = parseRemoteRefWithRemoteNames(refName, remoteNames);
      }
      const { remoteName, branchName } = target ?? {
        remoteName: "origin",
        branchName: refName,
      };
      if (branchName.startsWith("-") || /[\x00-\x20\x7f~^:?*[\]\\]|\.\.|@\{/.test(branchName))
        return null;
      return servedRemoteBranch(remoteNames, { remoteName, branchName });
    });

  /**
   * Removes the temporary packs fetches leave in objects/pack when they are killed. Only
   * files untouched for a whole stall window go, because a fetch still receiving data
   * keeps writing its own. Best effort: a pack that cannot be read or removed stays.
   */
  const removeStaleTemporaryPacks = Effect.fn("GitVcsDriver.removeStaleTemporaryPacks")(
    function* (cwd: string, untouchedForMs: number) {
      const packDirectory = path.resolve(
        cwd,
        (yield* runGitStdout("GitVcsDriver.removeStaleTemporaryPacks", cwd, [
          "rev-parse",
          "--git-path",
          "objects/pack",
        ])).trim(),
      );
      const now = yield* Clock.currentTimeMillis;
      let removed = 0;
      for (const name of yield* fileSystem.readDirectory(packDirectory)) {
        if (!name.startsWith("tmp_pack_") && !name.startsWith("tmp_idx_")) continue;
        const file = path.join(packDirectory, name);
        const { mtime } = yield* fileSystem.stat(file);
        if (Option.isNone(mtime) || now - mtime.value.getTime() < untouchedForMs) continue;
        yield* fileSystem.remove(file);
        removed += 1;
      }
      return removed;
    },
    Effect.catch((cause) =>
      Effect.logWarning("Could not remove stale temporary packs", { cause }).pipe(Effect.as(0)),
    ),
  );

  /**
   * Fetches one branch for a new worktree. Unlike other fetches it has no fixed time limit:
   * it fails only after WORKTREE_BASE_FETCH_STALL_TIMEOUT_MS without output, and a stalled
   * fetch is retried once after the packs it abandoned are cleared. Tags are left out; a
   * worktree base never needs them and they can be most of a first fetch.
   */
  const fetchWorktreeBase = Effect.fn("GitVcsDriver.fetchWorktreeBase")(function* (
    input: GitVcsDriver.GitFetchWorktreeBaseCommitInput,
    remoteName: string,
    branch: string,
  ) {
    const args = [
      "fetch",
      "--progress",
      "--no-tags",
      "--",
      remoteName,
      `+refs/heads/${branch}:refs/remotes/${remoteName}/${branch}`,
    ];
    const onLine = input.onOutputLine;
    const once = executeGitWithStableDiagnostics(
      "GitVcsDriver.fetchWorktreeBase",
      input.cwd,
      args,
      {
        env: STATUS_UPSTREAM_REFRESH_ENV,
        allowNonZeroExit: true,
        stallTimeoutMs: WORKTREE_BASE_FETCH_STALL_TIMEOUT_MS,
        ...(onLine === undefined
          ? {}
          : { progress: { onStdoutLine: onLine, onStderrLine: onLine } }),
      },
    );
    // Another fetch in the same repository can win the race for the tracking ref.
    const run = once.pipe(
      Effect.flatMap((result) =>
        result.exitCode !== 0 && isRefLockFailure(result.stderr) ? once : Effect.succeed(result),
      ),
    );
    const result = yield* run.pipe(
      Effect.catchIf(
        (error) => error.reason === "stalled",
        (stall) =>
          Effect.gen(function* () {
            const removed = yield* removeStaleTemporaryPacks(
              input.cwd,
              WORKTREE_BASE_FETCH_STALL_TIMEOUT_MS,
            );
            yield* Effect.logWarning("Worktree base fetch stalled; retrying once", {
              cwd: input.cwd,
              remoteName,
              branch,
              detail: stall.detail,
              removedTemporaryPacks: removed,
            });
            if (onLine !== undefined) {
              yield* onLine(
                `${stall.detail} Retrying once${removed === 0 ? "" : ` after removing ${removed} abandoned temporary pack file${removed === 1 ? "" : "s"}`}.`,
              );
            }
            return yield* run.pipe(
              Effect.mapError((retryError) =>
                retryError.reason === "stalled"
                  ? new GitCommandError({
                      ...gitCommandContext({
                        operation: "GitVcsDriver.fetchWorktreeBase",
                        cwd: input.cwd,
                        args,
                      }),
                      reason: "stalled",
                      detail: `${retryError.detail} It had already stalled once and was retried.`,
                    })
                  : retryError,
              ),
            );
          }),
      ),
    );
    if (result.exitCode === 0) return true;
    if (
      result.stderr.split(/\r?\n/).includes(`fatal: couldn't find remote ref refs/heads/${branch}`)
    ) {
      return false;
    }
    return yield* new GitCommandError({
      ...gitCommandContext({ operation: "GitVcsDriver.fetchWorktreeBase", cwd: input.cwd, args }),
      detail: fetchFailureDetail(result.stderr) ?? `git fetch ${remoteName} failed`,
      ...(result.exitCode === null ? {} : { exitCode: result.exitCode }),
      stdoutLength: result.stdout.length,
      stderrLength: result.stderr.length,
    });
  });

  const fetchWorktreeBaseCommit: GitVcsDriver.GitVcsDriver["Service"]["fetchWorktreeBaseCommit"] =
    Effect.fn("fetchWorktreeBaseCommit")(function* (input) {
      const target = input.remote ?? (yield* resolveWorktreeBaseRemote(input));
      if (target === null) return null;
      const { remoteName, branchName } = target;
      const remoteRefName = `${remoteName}/${branchName}`;
      // A missing remote branch can leave a stale tracking ref; never resolve it.
      if (!(yield* fetchWorktreeBase(input, remoteName, branchName))) {
        return null;
      }
      const resolved = yield* executeGit(
        "GitVcsDriver.fetchWorktreeBaseCommit",
        input.cwd,
        ["rev-parse", "--verify", "--quiet", `refs/remotes/${remoteRefName}^{commit}`],
        { allowNonZeroExit: true },
      );
      return resolved.exitCode === 0 ? { commitSha: resolved.stdout.trim(), remoteRefName } : null;
    });

  const fetchRemoteBranch: GitVcsDriver.GitVcsDriver["Service"]["fetchRemoteBranch"] = Effect.fn(
    "fetchRemoteBranch",
  )(function* (input) {
    yield* runGit("GitVcsDriver.fetchRemoteBranch.fetch", input.cwd, [
      "fetch",
      "--quiet",
      "--no-tags",
      "--",
      input.remoteName,
      `+refs/heads/${input.remoteBranch}:refs/remotes/${input.remoteName}/${input.remoteBranch}`,
    ]);

    const localBranchAlreadyExists = yield* branchExists(input.cwd, input.localBranch);
    const targetRef = `${input.remoteName}/${input.remoteBranch}`;
    if (!localBranchAlreadyExists)
      return yield* createBranch({
        cwd: input.cwd,
        branch: input.localBranch,
        startPoint: targetRef,
      });
    yield* runGit(
      "GitVcsDriver.fetchRemoteBranch.materialize",
      input.cwd,
      ["branch", "--force", "--", input.localBranch, targetRef],
      { writesSharedConfig: true },
    );
  });

  const fetchRemoteTrackingBranch: GitVcsDriver.GitVcsDriver["Service"]["fetchRemoteTrackingBranch"] =
    Effect.fn("fetchRemoteTrackingBranch")(function* (input) {
      const args = trackingFetchArgs(input);
      const result = yield* executeGitWithStableDiagnostics(
        "GitVcsDriver.fetchRemoteTrackingBranch",
        input.cwd,
        args,
        { timeoutMs: FETCH_REMOTE_TIMEOUT_MS, allowNonZeroExit: true },
      );
      if (result.exitCode === 0) return;
      return yield* trackingFetchError(input.cwd, args, result);
    });

  const setBranchUpstream: GitVcsDriver.GitVcsDriver["Service"]["setBranchUpstream"] = Effect.fn(
    "setBranchUpstream",
  )(function* (input) {
    const args = [
      "branch",
      "--set-upstream-to",
      `refs/remotes/${input.remoteName}/${input.remoteBranch}`,
      "--",
      input.branch,
    ];
    yield* withSharedConfigWrite(
      sharedConfigRepository(input.cwd),
      Effect.gen(function* () {
        const result = yield* executeGitWithStableDiagnostics(
          "GitVcsDriver.setBranchUpstream",
          input.cwd,
          args,
          { allowNonZeroExit: true, retryConfigLock: true },
        );
        if (result.exitCode === 0) return;
        if (
          /^fatal: cannot set up tracking information; starting point '.+' is not a branch$/m.test(
            result.stderr,
          )
        ) {
          yield* executeGitWithStableDiagnostics(
            "GitVcsDriver.setBranchUpstream.addFetchMapping",
            input.cwd,
            [
              "config",
              "--add",
              `remote.${input.remoteName}.fetch`,
              `+refs/heads/${input.remoteBranch}*:refs/remotes/${input.remoteName}/${input.remoteBranch}*`,
            ],
            { retryConfigLock: true },
          );
        }
        yield* executeGitWithStableDiagnostics("GitVcsDriver.setBranchUpstream", input.cwd, args, {
          retryConfigLock: true,
        });
      }),
    );
  });

  const writeConfigValue: GitVcsDriver.GitVcsDriver["Service"]["writeConfigValue"] = (input) =>
    runGit("GitVcsDriver.writeConfigValue", input.cwd, ["config", input.key, input.value], {
      writesSharedConfig: true,
      retryConfigLock: true,
      env: { LC_ALL: "C" },
    });
  const createBranch: GitVcsDriver.GitVcsDriver["Service"]["createBranch"] = Effect.fn(
    "GitVcsDriver.createBranch",
  )(function* (input) {
    yield* refuseOptionLikeRefName("GitVcsDriver.createBranch", input.cwd, input.startPoint);
    const start = input.startPoint === "-" ? "@{-1}" : input.startPoint;
    yield* runGit("GitVcsDriver.createBranch", input.cwd, [
      "branch",
      "--no-track",
      "--",
      input.branch,
      start,
    ]);
    const ref = yield* executeGit(
      "GitVcsDriver.createBranch.resolve",
      input.cwd,
      ["rev-parse", "--symbolic-full-name", start],
      { allowNonZeroExit: true },
    );
    const symbolic = ref.exitCode === 0 ? ref.stdout.trim() : "";
    if (symbolic.startsWith("refs/remotes/"))
      yield* runGit(
        "GitVcsDriver.createBranch.track",
        input.cwd,
        ["branch", `--set-upstream-to=${symbolic}`, "--", input.branch],
        { writesSharedConfig: true, retryConfigLock: true, env: { LC_ALL: "C" } },
      );
  });

  /**
   * Unlinks links under `target` without following them and removes the
   * directories that leaves empty. Returns false when anything else remains.
   */
  // Recursive filesystem traversal can visit many entries; removeWorktree owns the operation span.
  const removeLeftoverLinks = Effect.fnUntraced(function* (
    target: string,
  ): Effect.fn.Return<boolean, PlatformError.PlatformError | Cause.UnknownError> {
    if (Option.isSome(yield* fileSystem.readLink(target).pipe(Effect.option))) {
      yield* fileSystem.remove(target);
      return true;
    }
    if ((yield* fileSystem.stat(target)).type !== "Directory") return false;
    let empty = true;
    for (const name of yield* fileSystem.readDirectory(target)) {
      if (!(yield* removeLeftoverLinks(path.join(target, name)))) empty = false;
    }
    // Only an empty directory goes, so files written since the listing stay.
    return empty && (yield* removeEmptyDirectory(target));
  });

  const removeWorktree: GitVcsDriver.GitVcsDriver["Service"]["removeWorktree"] = Effect.fn(
    "removeWorktree",
  )(function* (input) {
    // Git also matches a worktree by its short name, which can name a different
    // folder than this path. Resolving it once keeps Git, the Windows deletion
    // in removeLinkedWorktree, and the leftover cleanup below on one directory.
    const target = path.resolve(input.cwd, input.path);
    const result = yield* removeLinkedWorktree({
      operation: "GitVcsDriver.removeWorktree",
      cwd: input.cwd,
      worktreePath: target,
      force: input.force === true,
      execute,
      run: (args) =>
        executeGitWithStableDiagnostics("GitVcsDriver.removeWorktree", input.cwd, args, {
          timeoutMs: WORKTREE_REMOVE_TIMEOUT_MS,
          allowNonZeroExit: true,
        }).pipe(Effect.map((result) => ({ ...result, args }))),
    }).pipe(
      Effect.provideService(FileSystem.FileSystem, fileSystem),
      Effect.provideService(Path.Path, path),
    );
    if (result.exitCode === 0) {
      // Git for Windows reports success without removing NTFS junctions or their parent directories.
      // Log leftover cleanup failures: Git already unregistered the worktree, so removal cannot be retried.
      if (yield* fileSystem.exists(target).pipe(Effect.orElseSucceed(() => false))) {
        const removed = yield* removeLeftoverLinks(target).pipe(
          Effect.catch((error) =>
            Effect.logWarning("GitVcsDriver.removeWorktree: failed to delete leftover links", {
              path: target,
              error,
            }).pipe(Effect.as(true)),
          ),
        );
        if (!removed) {
          yield* Effect.logWarning(
            "GitVcsDriver.removeWorktree: kept files written after git removed the worktree",
            { path: target },
          );
        }
      }
      return;
    }
    // Threads share paths and outside Git can remove worktrees; already-gone removals are no-ops.
    const alreadyGone =
      isMissingWorktreeStderr(result.stderr) &&
      !(yield* fileSystem.exists(target).pipe(Effect.orElseSucceed(() => false)));
    if (alreadyGone) {
      yield* pruneWorktrees({ cwd: input.cwd });
      return;
    }
    yield* Effect.logWarning(
      `GitVcsDriver.removeWorktree: git worktree remove exited with code ${result.exitCode} for ${input.path} (stderr length ${result.stderr.length}).`,
    );
    return yield* new GitCommandError({
      ...gitCommandContext({
        operation: "GitVcsDriver.removeWorktree",
        cwd: input.cwd,
        args: result.args,
      }),
      detail: "git worktree remove failed",
      ...(result.exitCode === null ? {} : { exitCode: result.exitCode }),
      stdoutLength: result.stdout.length,
      stderrLength: result.stderr.length,
    });
  });

  const pruneWorktrees: GitVcsDriver.GitVcsDriver["Service"]["pruneWorktrees"] = Effect.fn(
    "pruneWorktrees",
  )(function* (input) {
    yield* executeGit("GitVcsDriver.pruneWorktrees", input.cwd, ["worktree", "prune"], {
      timeoutMs: 15_000,
      fallbackErrorDetail: "git worktree prune failed",
    });
  });

  const deleteLocalBranch: GitVcsDriver.GitVcsDriver["Service"]["deleteLocalBranch"] = Effect.fn(
    "deleteLocalBranch",
  )(function* (input) {
    yield* executeGit(
      "GitVcsDriver.deleteLocalBranch",
      input.cwd,
      ["branch", input.force === true ? "-D" : "-d", "--", input.refName],
      {
        timeoutMs: 10_000,
        fallbackErrorDetail: "git branch delete failed",
        writesSharedConfig: true,
      },
    );
  });

  const renameBranch: GitVcsDriver.GitVcsDriver["Service"]["renameBranch"] = Effect.fn(
    "renameBranch",
  )(function* (input) {
    if (input.oldBranch === input.newBranch) {
      return { branch: input.newBranch };
    }
    // Parallel launches often generate the same name; picking it under the lock that serializes
    // the renames keeps a second launch from choosing a name the first is about to take.
    return yield* withSharedConfigWrite(
      sharedConfigRepository(input.cwd),
      Effect.gen(function* () {
        const targetBranch = input.exactName
          ? input.newBranch
          : yield* resolveAvailableBranchName(input.cwd, input.newBranch);

        yield* executeGit(
          "GitVcsDriver.renameBranch",
          input.cwd,
          ["branch", "-m", "--", input.oldBranch, targetBranch],
          {
            timeoutMs: 10_000,
            fallbackErrorDetail: "git branch rename failed",
          },
        ).pipe(
          Effect.catch((error) =>
            recoverBranchRename(
              error,
              branchExists(input.cwd, input.oldBranch),
              branchExists(input.cwd, targetBranch),
            ),
          ),
        );

        return { branch: targetBranch };
      }),
    );
  });

  const switchRef: GitVcsDriver.GitVcsDriver["Service"]["switchRef"] = Effect.fn("switchRef")(
    function* (input) {
      const [localInputExists, remoteExists] = yield* Effect.all(
        [
          executeGit(
            "GitVcsDriver.switchRef.localInputExists",
            input.cwd,
            ["show-ref", "--verify", "--quiet", `refs/heads/${input.refName}`],
            {
              timeoutMs: 5_000,
              allowNonZeroExit: true,
            },
          ).pipe(Effect.map((result) => result.exitCode === 0)),
          executeGit(
            "GitVcsDriver.switchRef.remoteExists",
            input.cwd,
            ["show-ref", "--verify", "--quiet", `refs/remotes/${input.refName}`],
            {
              timeoutMs: 5_000,
              allowNonZeroExit: true,
            },
          ).pipe(Effect.map((result) => result.exitCode === 0)),
        ],
        { concurrency: "unbounded" },
      );

      const localTrackingBranch =
        remoteExists && !localInputExists
          ? yield* executeGit(
              "GitVcsDriver.switchRef.localTrackingBranch",
              input.cwd,
              ["for-each-ref", "--format=%(refname:lstrip=2)\t%(upstream)", "refs/heads"],
              {
                timeoutMs: 5_000,
                allowNonZeroExit: true,
              },
            ).pipe(
              Effect.map((result) =>
                result.exitCode === 0
                  ? parseTrackingBranchByUpstreamRef(result.stdout, `refs/remotes/${input.refName}`)
                  : null,
              ),
            )
          : null;
      const localTrackedBranchCandidate =
        remoteExists && !localInputExists && !localTrackingBranch
          ? yield* executeGit("GitVcsDriver.switchRef.remoteNames", input.cwd, ["remote"], {
              timeoutMs: 5_000,
              allowNonZeroExit: true,
            }).pipe(
              Effect.map((result) => {
                const remoteNames = result.exitCode === 0 ? parseRemoteNames(result.stdout) : [];
                return (
                  parseRemoteRefWithRemoteNames(input.refName, remoteNames)?.branchName ??
                  deriveLocalBranchNameFromRemoteRef(input.refName)
                );
              }),
            )
          : null;
      const localTrackedBranchTargetExists =
        localTrackedBranchCandidate !== null
          ? yield* executeGit(
              "GitVcsDriver.switchRef.localTrackedBranchTargetExists",
              input.cwd,
              ["show-ref", "--verify", "--quiet", `refs/heads/${localTrackedBranchCandidate}`],
              {
                timeoutMs: 5_000,
                allowNonZeroExit: true,
              },
            ).pipe(Effect.map((result) => result.exitCode === 0))
          : false;
      const { branch: newTrackingBranch, args: checkoutArgs } = trackingCheckoutTarget({
        refName: input.refName,
        localInputExists,
        remoteExists,
        localTrackingBranch,
        localTrackedBranchTargetExists,
        localTrackedBranchCandidate,
      });
      yield* refuseOptionLikeRefName("GitVcsDriver.switchRef", input.cwd, checkoutArgs.at(-1));
      yield* createTrackingBranch(input.cwd, newTrackingBranch, input.refName, executeGit);

      // A stale ref must not turn into a path checkout that discards local edits.
      const checkoutResult = yield* executeGitWithStableDiagnostics(
        "GitVcsDriver.switchRef.checkout",
        input.cwd,
        [...checkoutArgs, "--"],
        {
          timeoutMs: null,
          allowNonZeroExit: true,
          writesSharedConfig: checkoutArgs[1] === "--track" || (!localInputExists && !remoteExists),
        },
      );

      yield* checkCheckoutResult(input.cwd, [...checkoutArgs, "--"], checkoutResult);
      const refName = yield* runGitStdout("GitVcsDriver.switchRef.currentBranch", input.cwd, [
        "branch",
        "--show-current",
      ]).pipe(Effect.map((stdout) => trimAsciiWhitespace(stdout) || null));

      return { refName };
    },
  );

  const createRef: GitVcsDriver.GitVcsDriver["Service"]["createRef"] = Effect.fn("createRef")(
    function* (input) {
      yield* executeGit("GitVcsDriver.createRef", input.cwd, ["branch", "--", input.refName], {
        timeoutMs: 10_000,
        fallbackErrorDetail: "git branch create failed",
        writesSharedConfig: true,
      });
      if (input.switchRef) {
        yield* switchRef({ cwd: input.cwd, refName: input.refName });
      }

      return { refName: input.refName };
    },
  );

  const initRepo: GitVcsDriver.GitVcsDriver["Service"]["initRepo"] = (input) =>
    executeGit("GitVcsDriver.initRepo", input.cwd, ["init"], {
      timeoutMs: 10_000,
      fallbackErrorDetail: "git init failed",
    }).pipe(Effect.asVoid);

  const listLocalBranchNames: GitVcsDriver.GitVcsDriver["Service"]["listLocalBranchNames"] = (
    cwd,
  ) =>
    runGitStdout("GitVcsDriver.listLocalBranchNames", cwd, [
      "branch",
      "--list",
      "--no-column",
      "--format=%(refname:lstrip=2)",
    ]).pipe(
      Effect.map((stdout) => {
        const branchNames: Array<string> = [];
        for (const line of stdout.split("\n")) {
          const branchName = trimAsciiWhitespace(line);
          if (branchName.length > 0) {
            branchNames.push(branchName);
          }
        }
        return branchNames;
      }),
    );

  // One record per worktree, each ended by an empty field.
  const readWorktreeRecords = (operation: string, cwd: string) =>
    executeWorktreeList(operation, cwd, []).pipe(
      Effect.map(({ stdout }) =>
        stdout.split("\0\0").flatMap((record) => {
          const fields = record.split("\0");
          const worktree = fields.find((field) => field.startsWith("worktree "));
          if (worktree === undefined) return [];
          return [
            {
              path: path.resolve(cwd, worktree.slice("worktree ".length)),
              branch: fields.find((field) => field.startsWith("branch "))?.slice("branch ".length),
              prunable: fields.some((field) => field.startsWith("prunable")),
              lockReason: fields
                .find((field) => field.startsWith("locked "))
                ?.slice("locked ".length),
            },
          ];
        }),
      ),
    );

  // A `prunable` record's directory is gone, and another checkout may now sit there.
  const listWorktreePaths: GitVcsDriver.GitVcsDriver["Service"]["listWorktreePaths"] = (cwd) =>
    readWorktreeRecords("GitVcsDriver.listWorktreePaths", cwd).pipe(
      Effect.map((records) => records.flatMap((record) => (record.prunable ? [] : [record.path]))),
    );

  // A prunable worktree still holds its branch until `git worktree prune` runs.
  const branchWorktreePath: GitVcsDriver.GitVcsDriver["Service"]["branchWorktreePath"] = (input) =>
    readWorktreeRecords("GitVcsDriver.branchWorktreePath", input.cwd).pipe(
      Effect.map(
        (records) =>
          records.find((record) => record.branch === `refs/heads/${input.branch}`)?.path ?? null,
      ),
    );

  const withListRefsInvalidation = <A, E>(
    cwd: string,
    effect: Effect.Effect<A, E>,
  ): Effect.Effect<A, E> =>
    effect.pipe(
      Effect.ensuring(
        Effect.all([
          invalidateListRefsSnapshot(cwd).pipe(Effect.ignore),
          invalidateStatusStaticCaches(cwd).pipe(Effect.ignore),
        ]),
      ),
    );
  const initRepoWithListRefsInvalidation: GitVcsDriver.GitVcsDriver["Service"]["initRepo"] = (
    input,
  ) =>
    initRepo(input).pipe(
      Effect.ensuring(
        Effect.gen(function* () {
          const cacheKey = normalizeRepositoryPathsCacheKey(input.cwd);
          yield* Cache.invalidate(repositoryPathsRefreshCache, cacheKey);
          yield* Cache.invalidate(repositoryPathsCache, cacheKey);
          yield* invalidateListRefsSnapshot(input.cwd).pipe(Effect.ignore);
        }),
      ),
    );

  const invalidateRefs = Effect.fn("GitVcsDriver.invalidateRefs")(function* (cwd: string) {
    const key = normalizeRepositoryPathsCacheKey(cwd);
    yield* Cache.invalidate(repositoryPathsRefreshCache, key);
    yield* Cache.invalidate(repositoryPathsCache, key);
    yield* withListRefsInvalidation(cwd, Effect.void);
  });

  // Forwarders retain the underlying Git operation spans.
  return GitVcsDriver.GitVcsDriver.of({
    execute,
    status,
    statusDetails,
    statusDetailsLocal,
    statusDetailsRemote,
    prepareCommitContext,
    commit: Effect.fnUntraced(function* (cwd, subject, body, options) {
      return yield* withListRefsInvalidation(cwd, commit(cwd, subject, body, options));
    }),
    resolvePushTarget,
    pushCurrentBranch: Effect.fnUntraced(function* (cwd, fallbackBranch, options) {
      return yield* withListRefsInvalidation(cwd, pushCurrentBranch(cwd, fallbackBranch, options));
    }),
    pullCurrentBranch: Effect.fnUntraced(function* (cwd) {
      return yield* withListRefsInvalidation(cwd, pullCurrentBranch(cwd));
    }),
    readRangeContext,
    getReviewDiffPreview,
    getReviewDiffFileContents,
    readConfigValue,
    readBranchBase,
    resolveBranchName,
    listRefs,
    createWorktree: Effect.fnUntraced(function* (input, options) {
      return yield* withListRefsInvalidation(input.cwd, createWorktree(input, options));
    }),
    inspectExistingBranch,
    fetchRefIntoBranch: Effect.fnUntraced(function* (input) {
      return yield* withListRefsInvalidation(input.cwd, fetchRefIntoBranch(input));
    }),
    fetchRefCommit,
    resolveCommit,
    refreshCheckedOutBranch: Effect.fnUntraced(function* (input) {
      return yield* withListRefsInvalidation(input.cwd, refreshCheckedOutBranch(input));
    }),
    ensureRemote: Effect.fnUntraced(function* (input) {
      return yield* withListRefsInvalidation(input.cwd, ensureRemote(input));
    }),
    resolvePrimaryRemoteName,
    resolveDefaultBranchName,
    fetchRemote: Effect.fnUntraced(function* (input) {
      return yield* withListRefsInvalidation(
        input.cwd,
        fetchRemote(input).pipe(
          Effect.flatMap((fetched) =>
            fetched
              ? Effect.void
              : fetchRemote({ cwd: input.cwd, remoteName: input.remoteName }).pipe(Effect.asVoid),
          ),
        ),
      );
    }),
    remoteExists,
    remoteBranchExists,
    resolveRemoteTrackingCommit,
    resolveWorktreeBaseRemote,
    fetchWorktreeBaseCommit: Effect.fnUntraced(function* (input) {
      return yield* withListRefsInvalidation(input.cwd, fetchWorktreeBaseCommit(input));
    }),
    fetchRemoteBranch: Effect.fnUntraced(function* (input) {
      return yield* withListRefsInvalidation(input.cwd, fetchRemoteBranch(input));
    }),
    fetchRemoteTrackingBranch: Effect.fnUntraced(function* (input) {
      return yield* withListRefsInvalidation(input.cwd, fetchRemoteTrackingBranch(input));
    }),
    setBranchUpstream: Effect.fnUntraced(function* (input) {
      return yield* withListRefsInvalidation(input.cwd, setBranchUpstream(input));
    }),
    createBranch: Effect.fnUntraced(function* (input) {
      return yield* withListRefsInvalidation(input.cwd, createBranch(input));
    }),
    writeConfigValue,
    removeWorktree: Effect.fnUntraced(function* (input) {
      return yield* withListRefsInvalidation(input.cwd, removeWorktree(input));
    }),
    pruneWorktrees: Effect.fnUntraced(function* (input) {
      return yield* withListRefsInvalidation(input.cwd, pruneWorktrees(input));
    }),
    deleteLocalBranch: Effect.fnUntraced(function* (input) {
      return yield* withListRefsInvalidation(input.cwd, deleteLocalBranch(input));
    }),
    renameBranch: Effect.fnUntraced(function* (input) {
      return yield* withListRefsInvalidation(input.cwd, renameBranch(input));
    }),
    createRef: Effect.fnUntraced(function* (input) {
      return yield* withListRefsInvalidation(input.cwd, createRef(input));
    }),
    switchRef: Effect.fnUntraced(function* (input) {
      return yield* withListRefsInvalidation(input.cwd, switchRef(input));
    }),
    initRepo: initRepoWithListRefsInvalidation,
    invalidateRefs,
    listLocalBranchNames,
    listWorktreePaths,
    branchWorktreePath,
  });
});

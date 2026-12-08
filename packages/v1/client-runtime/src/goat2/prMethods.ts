import { getGoat2PullRequestPermissions } from "./prMethods.writes.ts";
import {
  GitCommandError,
  ProjectId,
  PullRequestChecks,
  PullRequestDetail,
  PullRequestFilterOptions,
  PullRequestInvalidateInput,
  PullRequestListResult,
  PullRequestOperationError,
  PullRequestPreview,
  PullRequestSummary,
  PullRequestUnavailableError,
  ReviewDiffFileContentsResult,
  ReviewDiffPreviewResult,
  SourceControlDiscoveryResult,
  SourceControlProviderKind,
  WS_METHODS,
  type PullRequestActor,
  type PullRequestFilterOptionsInput,
  type PullRequestListEntry,
  type PullRequestListInput,
  type PullRequestListProjectError,
  type PullRequestProviderSummary,
  type PullRequestRef,
  type PullRequestReferenceCandidate,
  type ReviewDiffFileContentsInput,
  type ReviewDiffPreviewError,
  type ReviewDiffPreviewInput,
} from "@goat/contracts";
import type {
  DiffList,
  DiffScope,
  ForgeProviderStatus,
  PullRequestDetail as Goat2PullRequestDetail,
  PullRequestInvolvement as Goat2PullRequestInvolvement,
  PullRequestListCursor as Goat2PullRequestListCursor,
  PullRequestListState as Goat2PullRequestListState,
  PullRequestSummary as Goat2PullRequestSummary,
  ThreadPullRequestStatus,
} from "@goat2/contracts-rs";
import * as DateTime from "effect/DateTime";
import * as Deferred from "effect/Deferred";
import * as Effect from "effect/Effect";
import * as Exit from "effect/Exit";
import * as Option from "effect/Option";
import * as Schema from "effect/Schema";
import * as Stream from "effect/Stream";
import {
  findGoat2ThreadIdByCwd,
  getGoat2ProjectRoot,
  getGoat2ThreadCwd,
  listGoat2ProjectRoots,
  type Goat2Wire,
} from "./threadRegistry.ts";
import { wireThread } from "./remoteThreadIdentity.ts";
import type { HostFrame } from "./frames.ts";
import {
  Goat2CommandError,
  Goat2HostStatusTimeoutError,
  Goat2ReadError,
  Goat2ResultUnknownError,
  Goat2WireClosedError,
  Goat2WireError,
} from "./wire.ts";

function wireDetail(error: unknown, fallback: string): string {
  if (
    error instanceof Goat2CommandError ||
    error instanceof Goat2ReadError ||
    error instanceof Goat2WireError
  ) {
    return error.message || fallback;
  }
  if (error instanceof Goat2WireClosedError || error instanceof Goat2ResultUnknownError) {
    return error.reason || fallback;
  }
  if (error instanceof Error && error.message.trim().length > 0) return error.message;
  return fallback;
}

function inferProviderKind(host: string): SourceControlProviderKind {
  const lower = host.toLowerCase();
  if (lower.includes("gitlab")) return SourceControlProviderKind.make("gitlab");
  return SourceControlProviderKind.make("github");
}

function mapPullRequestState(state: string): "open" | "closed" | "merged" {
  if (state === "closed" || state === "merged") return state;
  return "open";
}

function mapMergeability(value: string | undefined): "mergeable" | "conflicting" | "unknown" {
  if (value === "mergeable" || value === "conflicting") return value;
  return "unknown";
}

function mapReviewDecision(
  value: string | undefined,
): "approved" | "changes-requested" | "review-required" | undefined {
  if (value === "approved" || value === "changes-requested" || value === "review-required") {
    return value;
  }
  return undefined;
}

function mapChecksState(value: string | undefined): "passing" | "failing" | "pending" | undefined {
  if (value === "passing" || value === "failing" || value === "pending") return value;
  return undefined;
}

function mapCheckStatus(
  value: string,
): "pending" | "action-required" | "success" | "failure" | "skipped" | "neutral" | "cancelled" {
  switch (value) {
    case "pending":
    case "action-required":
    case "success":
    case "failure":
    case "skipped":
    case "neutral":
    case "cancelled":
      return value;
    default:
      return "pending";
  }
}

function isNoRepositoryWireError(error: unknown): error is Goat2CommandError {
  if (!(error instanceof Goat2CommandError)) return false;
  const reason = error.reason.trim().toLowerCase();
  const code = error.code.trim().toLowerCase();
  return reason === "no_repository" || reason === "not_a_repository" || code === "no_repository";
}

export function mapPullRequestError(
  operation: string,
  error: unknown,
  listResult?: PullRequestListResult,
): PullRequestOperationError | PullRequestUnavailableError {
  if (error instanceof PullRequestOperationError || error instanceof PullRequestUnavailableError) {
    return error;
  }
  const attachList = listResult !== undefined ? { listResult } : {};
  if (error instanceof Goat2CommandError) {
    const reason = error.reason.trim().toLowerCase();
    const code = error.code.trim().toLowerCase();
    const message = error.message.trim();
    if (reason === "cli_missing") {
      return new PullRequestUnavailableError({
        reason: "cli-missing",
        ...(message.length > 0 ? { requirement: message } : {}),
        ...attachList,
        cause: error,
      });
    }
    if (
      reason === "cli_unauthenticated" ||
      reason === "authentication_required" ||
      reason === "unauthenticated" ||
      code === "unauthenticated"
    ) {
      return new PullRequestUnavailableError({
        reason: "cli-unauthenticated",
        ...(message.length > 0 ? { requirement: message } : {}),
        ...attachList,
        cause: error,
      });
    }
    if (reason === "forge_disabled" || (reason === "not_available" && message === "forge service is not configured on this host")) {
      return new PullRequestUnavailableError({
        reason: "provider-unsupported",
        ...attachList,
        cause: error,
      });
    }
    if (code === "not_found" || reason === "not_found" || reason === "pull_request_not_found") {
      return new PullRequestOperationError({
        operation,
        detail: message || "Pull request not found",
        reason: "not-found",
        ...attachList,
        cause: error,
      });
    }
  }
  return new PullRequestOperationError({
    operation,
    detail: wireDetail(error, `Pull request ${operation} failed`),
    ...attachList,
    cause: error,
  });
}

export function toWirePullRequestRef(ref: PullRequestRef) {
  return {
    host: ref.host ?? "github.com",
    repository: ref.repository,
    number: ref.number,
  };
}

export function resolveProjectCwd(
  wire: Goat2Wire,
  ref: PullRequestRef & { readonly threadId?: string },
  operation: string,
): Effect.Effect<string, PullRequestUnavailableError | PullRequestOperationError> {
  const cwd = ref.threadId ? getGoat2ThreadCwd(wire, ref.threadId) : getGoat2ProjectRoot(wire, ref.projectId);
  if (cwd === undefined) {
    return Effect.fail(
      new PullRequestOperationError({
        operation,
        detail: `Workspace root for project "${ref.projectId}" is unknown`,
      }),
    );
  }
  return Effect.succeed(cwd);
}

function toV1PullRequestSummary(
  ref: PullRequestRef,
  summary: Goat2PullRequestSummary,
): PullRequestSummary {
  const updatedAt = summary.updatedAt ?? summary.syncedAt;
  const reviewDecision = mapReviewDecision(summary.reviewDecision);
  const checksState = mapChecksState(summary.checksState);
  return Schema.decodeUnknownSync(PullRequestSummary)({
    provider: inferProviderKind(summary.host),
    projectId: ref.projectId,
    repository: summary.repository,
    number: summary.number,
    title: summary.title,
    url: summary.url,
    state: mapPullRequestState(summary.state),
    isDraft: summary.isDraft,
    headBranch: summary.headBranch,
    baseBranch: summary.baseBranch,
    updatedAt,
    ...(summary.author !== undefined ? { author: summary.author } : {}),
    ...(summary.additions !== undefined ? { additions: summary.additions } : {}),
    ...(summary.deletions !== undefined ? { deletions: summary.deletions } : {}),
    ...(summary.changedFiles !== undefined ? { changedFiles: summary.changedFiles } : {}),
    ...(reviewDecision !== undefined ? { reviewDecision } : {}),
    ...(checksState !== undefined ? { checksState } : {}),
    mergeability: mapMergeability(summary.mergeability),
    ...(summary.rebaseRequired !== undefined ? { rebaseRequired: summary.rebaseRequired } : {}),
  });
}

function toV1PullRequestDetail(
  ref: PullRequestRef,
  cwd: string,
  detail: Goat2PullRequestDetail,
): PullRequestDetail {
  const { summary } = detail;
  const updatedAt = summary.updatedAt ?? summary.syncedAt;
  const projectTitle = cwd.replace(/[\\/]+$/, "").split(/[\\/]/).pop() || cwd;
  return Schema.decodeUnknownSync(PullRequestDetail)({
    provider: inferProviderKind(summary.host),
    capabilities: {
      diff: false,
      comment: false,
      actions: [],
      mergeMethods: [],
      search: false,
      review: { inlineComment: false, reply: false, resolve: false, verdicts: [] },
      reviewers: { request: false, listCandidates: false },
    },
    viewerPermissions: {
      actions: [],
      comment: false,
      resolve: false,
      verdicts: [],
      requestReviewers: false,
    },
    projectId: ref.projectId,
    projectTitle,
    workspaceRoot: cwd,
    repository: summary.repository,
    number: summary.number,
    title: summary.title,
    body: detail.body ?? "",
    url: summary.url,
    author: summary.author ?? null,
    state: mapPullRequestState(summary.state),
    isDraft: summary.isDraft,
    mergeability: mapMergeability(summary.mergeability),
    ...(summary.rebaseRequired !== undefined ? { rebaseRequired: summary.rebaseRequired } : {}),
    additions: summary.additions ?? 0,
    deletions: summary.deletions ?? 0,
    changedFiles: summary.changedFiles ?? 0,
    headBranch: summary.headBranch,
    ...(detail.headSha !== undefined ? { headSha: detail.headSha } : {}),
    baseBranch: summary.baseBranch,
    createdAt: updatedAt,
    updatedAt,
    mergedAt: null,
    closedAt: null,
    reviewers: detail.reviewers ?? [],
    labels: [],
    checks: (detail.checks ?? []).map((check) => ({
      name: check.name,
      status: mapCheckStatus(check.status),
      description: check.description,
      url: check.url,
      ...(check.required !== undefined ? { required: check.required } : {}),
    })),
    mergeCapabilities: {
      merge: detail.mergeCapabilities?.merge ?? false,
      squash: detail.mergeCapabilities?.squash ?? false,
      rebase: detail.mergeCapabilities?.rebase ?? false,
    },
  });
}

const refreshStates = new WeakMap<Goat2Wire, { all: boolean; keys: Set<string> }>();
// Other reads of a reference wait for its refreshing read, so none answers from the cache it replaces.
const refreshingReads = new WeakMap<Goat2Wire, Map<string, Deferred.Deferred<void>>>();
// When each reference's detail, which carries its checks, last came fresh from the forge.
const freshDetailReads = new WeakMap<Goat2Wire, Map<string, number>>();
const MAX_REFRESH_KEYS = 512;
// GOAT 1 keeps checks for 15 s (PullRequestService CHECKS_CACHE_TTL) against the detail's 60 s, so a
// running CI moves; a checks read asks the host for fresh data unless a detail this young came fresh.
const CHECKS_FRESH_MS = 15_000;

function refreshKey(ref: PullRequestRef): string {
  // Routing matches host and repository without case (state/pullRequestRouting.ts matchesReference).
  const host = (ref.host ?? "github.com").toLowerCase();
  return JSON.stringify([ref.projectId, host, ref.repository.toLowerCase(), ref.number]);
}

function takeRefresh(wire: Goat2Wire, key: string): boolean {
  const state = refreshStates.get(wire);
  if (!state) return false;
  if (!state.all) return state.keys.delete(key);
  if (state.keys.has(key)) return false;
  // A full memory ends the refresh-everything request; clearing it would refresh every reference again.
  if (state.keys.size >= MAX_REFRESH_KEYS) refreshStates.delete(wire);
  else state.keys.add(key);
  return true;
}

function restoreRefresh(wire: Goat2Wire, key: string): void {
  const state = refreshStates.get(wire);
  if (!state) refreshStates.set(wire, { all: false, keys: new Set([key]) });
  else if (state.all) state.keys.delete(key);
  else state.keys.add(key);
}

/** Every later summary/detail read asks the host for fresh data once, as pullRequests.invalidate without a reference. */
function oweRefreshForEveryRead(wire: Goat2Wire): void {
  refreshStates.set(wire, { all: true, keys: new Set() });
}

function recordFreshDetail(wire: Goat2Wire, key: string, at: number): void {
  let reads = freshDetailReads.get(wire);
  if (!reads) freshDetailReads.set(wire, (reads = new Map()));
  reads.delete(key);
  if (reads.size >= MAX_REFRESH_KEYS) {
    const oldest = reads.keys().next().value;
    if (oldest !== undefined) reads.delete(oldest);
  }
  reads.set(key, at);
}

interface RefreshOptions {
  /** The read includes the detail, so its refresh also refreshes the checks. */
  readonly detail?: boolean;
  /** Ask the host for fresh data unless a detail read this many milliseconds old already did. */
  readonly freshWithinMs?: number;
}

/**
 * Runs one summary/detail read, asking the host to refresh when an invalidation is pending for it
 * or the caller needs data fresher than the last refreshed detail. One refresh per reference runs
 * at a time; concurrent reads of it wait and then read what it left.
 */
function withRefresh<A, E>(
  wire: Goat2Wire,
  ref: PullRequestRef,
  read: (refresh: boolean) => Effect.Effect<A, E>,
  options: RefreshOptions = {},
): Effect.Effect<A, E> {
  return Effect.clockWith((clock) => {
    const key = refreshKey(ref);
    let reads = refreshingReads.get(wire);
    const pending = reads?.get(key);
    if (pending) return Deferred.await(pending).pipe(Effect.andThen(withRefresh(wire, ref, read, options)));
    const owed = takeRefresh(wire, key);
    const startedAt = clock.currentTimeMillisUnsafe();
    const freshAt = freshDetailReads.get(wire)?.get(key);
    const stale =
      options.freshWithinMs !== undefined &&
      (freshAt === undefined || startedAt - freshAt >= options.freshWithinMs);
    if (!owed && !stale) return read(false);
    if (!reads) refreshingReads.set(wire, (reads = new Map()));
    const done = Deferred.makeUnsafe<void>();
    reads.set(key, done);
    const settled = reads;
    return read(true).pipe(
      Effect.onExit((exit) =>
        Effect.sync(() => {
          settled.delete(key);
          // An invalidation whose refresh did not reach an answer stays owed to the next read.
          if (Exit.isFailure(exit)) {
            if (owed) restoreRefresh(wire, key);
          } else if (options.detail === true) {
            // Aged from the read's start, as GOAT 1 ages checks seeded from a slow detail read.
            recordFreshDetail(wire, key, startedAt);
          }
          Deferred.doneUnsafe(done, Effect.void);
        }),
      ),
    );
  });
}

export function getGoat2PullRequestSummary(
  wire: Goat2Wire,
  input: PullRequestRef & { readonly threadId?: string },
): Effect.Effect<PullRequestSummary, PullRequestOperationError | PullRequestUnavailableError> {
  return resolveProjectCwd(wire, input, "summary").pipe(
    Effect.flatMap((cwd) =>
      withRefresh(wire, input, (refresh) =>
        wire.command({
          type: "pull_request_get",
          cwd,
          ...(input.threadId ? { threadId: input.threadId } : {}),
          pullRequest: toWirePullRequestRef(input),
          includeDetail: false,
          ...(refresh ? { refresh: true } : {}),
        }),
      )
        .pipe(
          Effect.flatMap((value) => {
            const summary = value?.pullRequest ?? value?.pullRequestDetail?.summary;
            if (!summary) {
              return Effect.fail(
                new PullRequestOperationError({
                  operation: "summary",
                  detail: "Host did not return pull request summary",
                  reason: "not-found",
                }),
              );
            }
            return Effect.sync(() => toV1PullRequestSummary(input, summary));
          }),
          Effect.mapError((error) => mapPullRequestError("summary", error)),
        ),
    ),
  );
}

export function getGoat2PullRequestDetail(
  wire: Goat2Wire,
  input: PullRequestRef & { readonly threadId?: string },
): Effect.Effect<PullRequestDetail, PullRequestOperationError | PullRequestUnavailableError | import("./wire.ts").Goat2HostStatusTimeoutError | import("./wire.ts").Goat2WireClosedError | import("./wire.ts").Goat2WireError> {
  return readGoat2PullRequestDetail(wire, input, {});
}

function readGoat2PullRequestDetail(
  wire: Goat2Wire,
  input: PullRequestRef & { readonly threadId?: string },
  options: { readonly freshWithinMs?: number },
): Effect.Effect<PullRequestDetail, PullRequestOperationError | PullRequestUnavailableError | import("./wire.ts").Goat2HostStatusTimeoutError | import("./wire.ts").Goat2WireClosedError | import("./wire.ts").Goat2WireError> {
  return resolveProjectCwd(wire, input, "detail").pipe(
    Effect.flatMap((cwd) =>
      withRefresh(wire, input, (refresh) =>
        wire.command({
          type: "pull_request_get",
          cwd,
          ...(input.threadId ? { threadId: input.threadId } : {}),
          pullRequest: toWirePullRequestRef(input),
          includeDetail: true,
          ...(refresh ? { refresh: true } : {}),
        }),
        { detail: true, ...options },
      )
        .pipe(
          Effect.flatMap((value) => {
            const detail =
              value?.pullRequestDetail ??
              (value?.pullRequest ? { summary: value.pullRequest } : undefined);
            if (!detail) {
              return Effect.fail(
                new PullRequestOperationError({
                  operation: "detail",
                  detail: "Host did not return pull request detail",
                  reason: "not-found",
                }),
              );
            }
            const adapted = toV1PullRequestDetail(input, cwd, detail);
            return wire.awaitPullRequestMethod("pull_request_capabilities").pipe(
              Effect.flatMap((supported) => supported ? getGoat2PullRequestPermissions(wire, input, adapted) : Effect.succeed(adapted)),
            );
          }),
          Effect.mapError((error) => error instanceof Goat2HostStatusTimeoutError || error instanceof Goat2WireClosedError || error instanceof Goat2WireError ? error : mapPullRequestError("detail", error)),
        ),
    ),
  );
}

export function getGoat2PullRequestPreview(
  wire: Goat2Wire,
  input: PullRequestRef & { readonly threadId?: string },
): Effect.Effect<PullRequestPreview, PullRequestOperationError | PullRequestUnavailableError> {
  return getGoat2PullRequestSummary(wire, input).pipe(
    Effect.map((summary) =>
      Schema.decodeUnknownSync(PullRequestPreview)({
        projectId: summary.projectId,
        repository: summary.repository,
        number: summary.number,
        title: summary.title,
        url: summary.url,
        author: summary.author ?? null,
        state: summary.state,
        isDraft: summary.isDraft ?? false,
        createdAt: summary.updatedAt,
        updatedAt: summary.updatedAt,
      }),
    ),
  );
}

export function getGoat2PullRequestChecks(
  wire: Goat2Wire,
  input: PullRequestRef & { readonly threadId?: string },
) {
  // The checks poll is how a running CI shows progress, so it must not re-read the host's cached detail.
  return readGoat2PullRequestDetail(wire, input, { freshWithinMs: CHECKS_FRESH_MS }).pipe(
    Effect.map((detail) =>
      Schema.decodeUnknownSync(PullRequestChecks)({
        state: detail.state,
        checks: detail.checks,
      }),
    ),
  );
}

export function getGoat2ThreadPullRequest(
  wire: Goat2Wire,
  input: { readonly threadId: string; readonly refresh?: boolean },
): Effect.Effect<ThreadPullRequestStatus | null, PullRequestOperationError | PullRequestUnavailableError> {
  return wire
    .command({
      type: "thread_pull_request",
      threadId: input.threadId,
      ...(input.refresh !== undefined ? { refresh: input.refresh } : {}),
    })
    .pipe(
      Effect.map((value) => value?.threadPullRequest ?? null),
      Effect.catchIf(isNoRepositoryWireError, () => Effect.succeed(null)),
      Effect.mapError((error) => mapPullRequestError("thread_pull_request", error)),
    );
}

export function subscribeGoat2PullRequest(
  wire: Goat2Wire,
  input: { readonly cwd: string; readonly pullRequest: PullRequestRef; readonly threadId?: string },
): Stream.Stream<Goat2PullRequestDetail, PullRequestOperationError | PullRequestUnavailableError> {
  return wire
    .subscribe({
      type: "subscribe_pull_request",
      cwd: input.cwd,
      pullRequest: toWirePullRequestRef(input.pullRequest),
      ...(input.threadId !== undefined ? { threadId: input.threadId } : {}),
    })
    .pipe(
      Stream.filter(
        (frame): frame is Extract<typeof frame, { type: "pull_request_changed" }> =>
          frame.type === "pull_request_changed",
      ),
      Stream.map((frame) => frame.detail),
      Stream.mapError((error) => mapPullRequestError("subscribe", error)),
    );
}

/** Ends when the wire closes. */
function untilWireClosed(wire: Goat2Wire): Stream.Stream<never, never> {
  return Stream.fromEffectDrain(Effect.ignore(wire.closed));
}

/** A host without the refresh feed: one revision, held until the wire closes. */
function singleRefresh(wire: Goat2Wire): Stream.Stream<number, never> {
  return Stream.concat(Stream.succeed(0), untilWireClosed(wire));
}

/**
 * The host's refresh epochs (subscribe_pull_request_refreshes): its current one, then each bump.
 * A bump makes every later read ask the host for fresh data, as GOAT 1 drops its reads before it
 * publishes a refresh (PullRequestService refreshAfterTurn, invalidatedByMutation).
 */
function hostRefreshes(wire: Goat2Wire): Stream.Stream<number, never> {
  return Stream.suspend(() => {
    let latest: number | undefined;
    return wire.subscribe({ type: "subscribe_pull_request_refreshes" }).pipe(
      Stream.filter(
        (frame): frame is Extract<HostFrame, { type: "pull_request_refreshes" }> =>
          frame.type === "pull_request_refreshes",
      ),
      Stream.map((frame) => frame.epoch),
      Stream.filter((epoch) => epoch !== latest),
      Stream.tap((epoch) =>
        Effect.sync(() => {
          if (latest !== undefined) oweRefreshForEveryRead(wire);
          latest = epoch;
        }),
      ),
      // A refused feed (a host without a forge answers not_available) keeps the single revision.
      Stream.catch((error) =>
        error instanceof Goat2WireClosedError
          ? Stream.empty
          : latest === undefined
            ? singleRefresh(wire)
            : untilWireClosed(wire),
      ),
    );
  });
}

export function subscribeGoat2PullRequestRefreshes(wire: Goat2Wire): Stream.Stream<number, never> {
  // host_status.threadPrTracking advertises the feed; the host serves it only with a forge, which
  // pull_request_get in pullRequestMethods shows. An unanswered status keeps the single revision.
  return Stream.unwrap(
    wire.awaitPullRequestMethod("pull_request_get").pipe(
      Effect.map((servesPullRequests) => servesPullRequests && wire.threadPrTracking() === true),
      Effect.orElseSucceed(() => false),
      Effect.map((live) => (live ? hostRefreshes(wire) : singleRefresh(wire))),
    ),
  );
}

function mapForgeProvider(provider: ForgeProviderStatus) {
  const authStatus =
    provider.auth.status === "authenticated" || provider.auth.status === "unauthenticated"
      ? provider.auth.status
      : "unknown";
  return {
    kind: SourceControlProviderKind.make(
      /^[a-z][a-z0-9-]*$/.test(provider.kind) ? provider.kind : "github",
    ),
    label: provider.label,
    ...(provider.executable !== undefined ? { executable: provider.executable } : {}),
    status: provider.status === "available" ? ("available" as const) : ("missing" as const),
    version: provider.version ? Option.some(provider.version) : Option.none(),
    installHint: provider.installHint,
    detail: provider.detail ? Option.some(provider.detail) : Option.none(),
    auth: {
      status: authStatus,
      account: provider.auth.account ? Option.some(provider.auth.account) : Option.none(),
      host: provider.auth.host ? Option.some(provider.auth.host) : Option.none(),
      detail: provider.auth.detail ? Option.some(provider.auth.detail) : Option.none(),
    },
  };
}

export function discoverGoat2SourceControl(
  wire: Goat2Wire,
): Effect.Effect<SourceControlDiscoveryResult, never> {
  return wire.command({ type: "forge_providers" }).pipe(
    Effect.map((value) =>
      Schema.decodeUnknownSync(SourceControlDiscoveryResult)({
        versionControlSystems: [],
        sourceControlProviders: (value?.forgeProviders ?? []).map(mapForgeProvider),
      }),
    ),
    Effect.catch(() =>
      Effect.succeed(
        Schema.decodeUnknownSync(SourceControlDiscoveryResult)({
          versionControlSystems: [],
          sourceControlProviders: [],
        }),
      ),
    ),
  );
}

function toDiffScope(scope: ReviewDiffPreviewInput["scope"]): DiffScope {
  if (scope === "branch-range") return "branch";
  if (scope === "staged") return "staged";
  if (scope === "unstaged") return "unstaged";
  return "working_tree";
}

interface IssuedReviewDiffRange {
  readonly from: string;
  readonly to: string;
}

const issuedReviewDiffRanges = new WeakMap<Goat2Wire, Map<string, IssuedReviewDiffRange>>();
const MAX_ISSUED_REVIEW_DIFF_RANGES = 64;

function issuedRangeKey(threadId: string, scope: DiffScope, baseRef: string | null | undefined): string {
  return JSON.stringify([threadId, scope, baseRef ?? null]);
}

function rememberIssuedReviewDiffRange(
  wire: Goat2Wire,
  key: string,
  from: string | undefined,
  to: string | undefined,
): void {
  if (!from || !to) return;
  let map = issuedReviewDiffRanges.get(wire);
  if (!map) {
    map = new Map();
    issuedReviewDiffRanges.set(wire, map);
  }
  map.delete(key);
  map.set(key, { from, to });
  while (map.size > MAX_ISSUED_REVIEW_DIFF_RANGES) {
    const oldest = map.keys().next().value;
    if (oldest === undefined) break;
    map.delete(oldest);
  }
}

function getIssuedReviewDiffRange(wire: Goat2Wire, key: string): IssuedReviewDiffRange | undefined {
  return issuedReviewDiffRanges.get(wire)?.get(key);
}

function hashText(input: string): string {
  let hash = 2166136261;
  for (let i = 0; i < input.length; i++) {
    hash ^= input.charCodeAt(i);
    hash = Math.imul(hash, 16777619);
  }
  return (hash >>> 0).toString(16).padStart(8, "0");
}

function mapDiffListToSource(
  kind: "working-tree" | "branch-range" | "staged" | "unstaged",
  diff: DiffList,
  patch: string,
  patchesDeferred: boolean,
) {
  return {
    id: kind,
    kind,
    title: kind === "branch-range" ? "Branch changes" : "Working tree",
    baseRef: diff.baseRef ?? null,
    headRef: diff.headRef ?? null,
    diff: patch,
    diffHash: hashText(patch || `${diff.from ?? ""}:${diff.to ?? ""}:${diff.files.length}`),
    truncated: false,
    ...(patchesDeferred ? { patchesDeferred: true } : {}),
    files: diff.files.map((file) => ({
      path: file.path,
      previousPath: file.previousPath,
      ...(file.changeType !== undefined ? { changeType: file.changeType } : {}),
      additions: file.additions,
      deletions: file.deletions,
    })),
  };
}

export function getGoat2ReviewDiffPreview(
  wire: Goat2Wire,
  input: ReviewDiffPreviewInput & { readonly threadId?: string },
): Effect.Effect<ReviewDiffPreviewResult, ReviewDiffPreviewError> {
  const threadId = input.threadId ?? findGoat2ThreadIdByCwd(wire, input.cwd);
  if (threadId === undefined) {
    return Effect.succeed(
      Schema.decodeUnknownSync(ReviewDiffPreviewResult)({
        cwd: input.cwd,
        generatedAt: DateTime.nowUnsafe(),
        sources: [],
      }),
    );
  }
  const sourceKind = input.scope ?? "working-tree";
  const scope = toDiffScope(sourceKind);
  const target = wireThread(threadId, wire);
  const effectiveBaseRef = input.baseRef !== undefined && scope === "branch" ? input.baseRef : undefined;
  return Effect.gen(function* () {
    const diffFrame = yield* wire.read({
      type: "vcs_diff",
      ...target,
      scope,
      ...(effectiveBaseRef !== undefined ? { baseRef: effectiveBaseRef } : {}),
      ...(input.ignoreWhitespace !== undefined ? { ignoreWhitespace: input.ignoreWhitespace } : {}),
    });
    if (diffFrame.type !== "vcs_diff") {
      return Schema.decodeUnknownSync(ReviewDiffPreviewResult)({
        cwd: input.cwd,
        generatedAt: DateTime.nowUnsafe(),
        sources: [],
      });
    }
    const { diff } = diffFrame;
    rememberIssuedReviewDiffRange(
      wire,
      issuedRangeKey(threadId, scope, effectiveBaseRef),
      diff.from,
      diff.to,
    );
    const requestedPaths = input.file
      ? [input.file.path]
      : diff.files.map((file) => file.path);
    let patch = "";
    const shouldFetchPatch =
      input.metadataOnly !== true &&
      requestedPaths.length > 0 &&
      typeof diff.from === "string" &&
      typeof diff.to === "string";
    if (shouldFetchPatch && diff.from && diff.to) {
      const patchFrame = yield* wire.read({
        type: "vcs_patch",
        ...target,
        from: diff.from,
        to: diff.to,
        paths: requestedPaths,
        ...(input.ignoreWhitespace !== undefined ? { ignoreWhitespace: input.ignoreWhitespace } : {}),
      });
      if (patchFrame.type === "vcs_patch") patch = patchFrame.patch.patch;
    }
    return Schema.decodeUnknownSync(ReviewDiffPreviewResult)({
      cwd: input.cwd,
      generatedAt: DateTime.nowUnsafe(),
      sources: [mapDiffListToSource(sourceKind, diff, patch, input.metadataOnly === true)],
    });
  }).pipe(
    Effect.mapError(
      (error) =>
        new GitCommandError({
          operation: "review_diff_preview",
          command: "vcs_diff",
          cwd: input.cwd,
          detail: wireDetail(error, "Failed to read diff preview"),
          cause: error,
        }),
    ),
  );
}

export function getGoat2ReviewDiffFileContents(
  wire: Goat2Wire,
  input: ReviewDiffFileContentsInput,
): Effect.Effect<ReviewDiffFileContentsResult, ReviewDiffPreviewError> {
  const threadId = findGoat2ThreadIdByCwd(wire, input.cwd);
  if (threadId === undefined) {
    return Effect.fail(
      new GitCommandError({
        operation: "review_diff_file_contents",
        command: "vcs_diff_file_contents",
        cwd: input.cwd,
        detail: `No thread found for workspace "${input.cwd}".`,
      }),
    );
  }
  const scope = toDiffScope(input.sourceKind);
  const target = wireThread(threadId, wire);
  const effectiveBaseRef = scope === "branch" && input.baseRef ? input.baseRef : undefined;
  const cacheKey = issuedRangeKey(threadId, scope, effectiveBaseRef);

  const issueRange = (): Effect.Effect<IssuedReviewDiffRange, unknown> =>
    Effect.gen(function* () {
      const diffFrame = yield* wire.read({
        type: "vcs_diff",
        ...target,
        scope,
        ...(effectiveBaseRef !== undefined ? { baseRef: effectiveBaseRef } : {}),
      });
      if (diffFrame.type !== "vcs_diff" || !diffFrame.diff.from || !diffFrame.diff.to) {
        return yield* Effect.fail(
          new Error(
            diffFrame.type === "vcs_diff" && diffFrame.diff.message
              ? diffFrame.diff.message
              : "Diff range is unavailable for this comparison.",
          ),
        );
      }
      rememberIssuedReviewDiffRange(wire, cacheKey, diffFrame.diff.from, diffFrame.diff.to);
      return { from: diffFrame.diff.from, to: diffFrame.diff.to };
    });

  const readContents = (range: IssuedReviewDiffRange) =>
    Effect.gen(function* () {
      const frame = yield* wire.read({
        type: "vcs_diff_file_contents",
        ...target,
        from: range.from,
        to: range.to,
        oldPath: input.oldPath,
        newPath: input.newPath,
        changeType: input.changeType,
      });
      if (frame.type !== "vcs_diff_file_contents") {
        return yield* Effect.fail(new Error("The host answered with the wrong frame."));
      }
      return Schema.decodeUnknownSync(ReviewDiffFileContentsResult)({
        oldContents: frame.contents.oldContents,
        newContents: frame.contents.newContents,
      });
    });

  return Effect.gen(function* () {
    const cached = getIssuedReviewDiffRange(wire, cacheKey);
    if (cached) {
      const attempt = yield* readContents(cached).pipe(Effect.result);
      if (attempt._tag === "Success") return attempt.success;
      const err = attempt.failure;
      const shouldReissue =
        err instanceof Goat2ReadError &&
        err.code === "bad_frame" &&
        err.message.includes("ask vcs_diff first");
      if (!shouldReissue) {
        return yield* Effect.fail(err);
      }
    }
    const fresh = yield* issueRange();
    return yield* readContents(fresh);
  }).pipe(
    Effect.mapError(
      (error) =>
        new GitCommandError({
          operation: "review_diff_file_contents",
          command: "vcs_diff_file_contents",
          cwd: input.cwd,
          detail: wireDetail(error, "Failed to read diff file contents"),
          cause: error,
        }),
    ),
  );
}

const MAX_GOAT2_PULL_REQUEST_LIST_LIMIT = 50;

function clampPullRequestListLimit(limit: number | undefined): number {
  if (typeof limit !== "number" || !Number.isFinite(limit)) {
    return MAX_GOAT2_PULL_REQUEST_LIST_LIMIT;
  }
  return Math.min(MAX_GOAT2_PULL_REQUEST_LIST_LIMIT, Math.max(1, Math.trunc(limit)));
}

function toWirePullRequestListState(state: string): Goat2PullRequestListState {
  if (state === "open" || state === "closed" || state === "merged" || state === "all") {
    return state;
  }
  return "all";
}

function toWirePullRequestInvolvement(
  involvement: string | undefined,
): Goat2PullRequestInvolvement {
  if (involvement === "all" || involvement === "authored" || involvement === "reviewing") {
    return involvement;
  }
  return "all";
}

function decodeWireCursor(raw: string | undefined): Goat2PullRequestListCursor | undefined {
  if (typeof raw !== "string" || raw.trim().length === 0) return undefined;
  try {
    const parsed = JSON.parse(raw) as unknown;
    if (parsed && typeof parsed === "object" && !Array.isArray(parsed)) {
      return parsed as Goat2PullRequestListCursor;
    }
  } catch {
    // Ignore non-JSON v1 cursors rather than failing the listing.
  }
  return undefined;
}

function toV1PullRequestActor(
  author: Goat2PullRequestSummary["author"],
): { readonly login: string; readonly name: string | null; readonly avatarUrl: string | null } | null {
  if (!author) return null;
  const login = author.login.trim();
  if (login.length === 0) return null;
  return {
    login,
    name: author.name?.trim() || null,
    avatarUrl: author.avatarUrl?.trim() || null,
  };
}

function toV1PullRequestListEntry(
  projectId: string,
  cwd: string,
  summary: Goat2PullRequestSummary,
): PullRequestListEntry {
  const updatedAt = summary.updatedAt ?? summary.syncedAt;
  const projectTitle = cwd.replace(/[\\/]+$/, "").split(/[\\/]/).pop() || cwd;
  const reviewDecision = mapReviewDecision(summary.reviewDecision);
  const checksState = mapChecksState(summary.checksState);
  return {
    provider: inferProviderKind(summary.host),
    host: summary.host,
    projectId: ProjectId.make(projectId),
    projectTitle,
    repository: summary.repository,
    number: summary.number,
    title: summary.title,
    url: summary.url,
    author: toV1PullRequestActor(summary.author),
    headBranch: summary.headBranch,
    baseBranch: summary.baseBranch,
    state: mapPullRequestState(summary.state),
    isDraft: summary.isDraft,
    mergeability: mapMergeability(summary.mergeability),
    ...(summary.rebaseRequired !== undefined ? { rebaseRequired: summary.rebaseRequired } : {}),
    additions: summary.additions ?? 0,
    deletions: summary.deletions ?? 0,
    createdAt: updatedAt,
    updatedAt,
    viewerReviewRequested: false,
    labels: [],
    ...(reviewDecision !== undefined ? { reviewDecision } : {}),
    ...(checksState !== undefined ? { checksState } : {}),
  } as PullRequestListEntry;
}

function resolveTargetProjectRoots(
  wire: Goat2Wire,
  input: {
    readonly projectId?: string | undefined;
    readonly projectIds?: ReadonlyArray<string> | undefined;
  },
): {
  readonly targets: ReadonlyArray<{ readonly projectId: string; readonly workspaceRoot: string }>;
  readonly missing: ReadonlyArray<string>;
} {
  const requestedIds =
    input.projectId !== undefined
      ? [input.projectId]
      : input.projectIds !== undefined && input.projectIds.length > 0
        ? input.projectIds
        : null;
  if (requestedIds === null) {
    return { targets: listGoat2ProjectRoots(wire), missing: [] };
  }
  const seen = new Set<string>();
  const targets: Array<{ readonly projectId: string; readonly workspaceRoot: string }> = [];
  const missing: Array<string> = [];
  for (const projectId of requestedIds) {
    if (seen.has(projectId)) continue;
    seen.add(projectId);
    const workspaceRoot = getGoat2ProjectRoot(wire, projectId);
    if (workspaceRoot !== undefined) {
      targets.push({ projectId, workspaceRoot });
    } else {
      missing.push(projectId);
    }
  }
  return { targets, missing };
}

export function listGoat2PullRequests(
  wire: Goat2Wire,
  input: PullRequestListInput & { readonly threadId?: string },
): Effect.Effect<PullRequestListResult, PullRequestOperationError | PullRequestUnavailableError> {
  return Effect.gen(function* () {
    const resolved = resolveTargetProjectRoots(wire, input);
    const remoteCwd = input.threadId ? getGoat2ThreadCwd(wire, input.threadId) : undefined;
    if (input.threadId && (!remoteCwd || !input.projectId)) return yield* new PullRequestOperationError({ operation: "list", detail: "Thread workspace or project is unavailable" });
    const { targets, missing } = input.threadId && input.projectId && remoteCwd
      ? { targets: [{ projectId: input.projectId, workspaceRoot: remoteCwd }], missing: [] }
      : resolved;
    const limit = clampPullRequestListLimit(input.limit);
    const state = toWirePullRequestListState(input.state);
    const involvement = toWirePullRequestInvolvement(input.involvement);
    const query = input.query?.trim() || undefined;
    const hostFilter = input.host?.trim() || undefined;

    const entries: Array<PullRequestListEntry> = [];
    const errors: Array<PullRequestListProjectError> = missing.map(
      (projectId) =>
        ({
          projectId: ProjectId.make(projectId),
          projectTitle: projectId,
          message: `Workspace root for project "${projectId}" is unknown`,
        }) as PullRequestListProjectError,
    );
    const providersByHost = new Map<string, { kind: SourceControlProviderKind; projectIds: Set<string> }>();
    const nextCursors: Record<string, string> = {};
    const lookupFailures: Array<{ readonly failure: unknown; readonly message: string }> = [];
    let succeededTargets = 0;
    let truncated = false;

    for (const target of targets) {
      const cursor = decodeWireCursor(input.cursors?.[target.projectId]);
      const result = yield* wire
        .command({
          type: "pull_request_list",
          cwd: target.workspaceRoot,
          // Older hosts reject the new field. The v1 RPC has no refresh intent, so request a
          // fresh list on capable hosts for every list call, including pull-to-refresh.
          ...(wire.supportsPullRequestMethod("pull_request_list") ? { refresh: true } : {}),
          ...(input.threadId ? { threadId: input.threadId } : {}),
          ...(hostFilter !== undefined ? { host: hostFilter } : {}),
          ...(query !== undefined ? { query } : {}),
          state,
          involvement,
          limit,
          ...(cursor !== undefined ? { cursor } : {}),
        })
        .pipe(Effect.result);

      if (result._tag === "Failure") {
        // A project folder with no supported git remote is not a lookup failure.
        if (isNoRepositoryWireError(result.failure)) continue;
        const projectTitle =
          target.workspaceRoot.replace(/[\\/]+$/, "").split(/[\\/]/).pop() || target.projectId;
        const message = wireDetail(result.failure, "Failed to list pull requests");
        lookupFailures.push({ failure: result.failure, message });
        errors.push({
          projectId: ProjectId.make(target.projectId),
          projectTitle,
          message,
        } as PullRequestListProjectError);
        continue;
      }

      const list = result.success?.pullRequestList;
      if (!list) {
        const projectTitle =
          target.workspaceRoot.replace(/[\\/]+$/, "").split(/[\\/]/).pop() || target.projectId;
        const message = "Host did not return a pull request list.";
        lookupFailures.push({ failure: new Error(message), message });
        errors.push({
          projectId: ProjectId.make(target.projectId),
          projectTitle,
          message,
        } as PullRequestListProjectError);
        continue;
      }
      succeededTargets += 1;
      if (list.truncated || list.continues) truncated = true;
      if (list.nextCursor !== undefined) {
        nextCursors[target.projectId] = JSON.stringify(list.nextCursor);
      }
      const providerKey = list.host;
      let providerEntry = providersByHost.get(providerKey);
      if (!providerEntry) {
        providerEntry = { kind: inferProviderKind(list.host), projectIds: new Set() };
        providersByHost.set(providerKey, providerEntry);
      }
      providerEntry.projectIds.add(target.projectId);
      for (const item of list.items) {
        entries.push(toV1PullRequestListEntry(target.projectId, target.workspaceRoot, item));
      }
    }

    const providers: Array<PullRequestProviderSummary> = Array.from(
      providersByHost.entries(),
      ([host, info]) =>
        ({
          host,
          kind: info.kind,
          searchesOnHost: true,
          projectCount: info.projectIds.size,
          projectIds: Array.from(info.projectIds, (id) => ProjectId.make(id)),
          configured: true,
          detail: null,
        }) as PullRequestProviderSummary,
    );

    const listResult = Schema.decodeUnknownSync(PullRequestListResult)({
      viewers: {},
      providers,
      entries,
      errors,
      truncated,
      nextCursors,
    });

    if (succeededTargets === 0 && errors.length > 0) {
      const uniqueMessages = new Set(errors.map((entry) => entry.message));
      if (lookupFailures.length > 0 && uniqueMessages.size === 1) {
        return yield* Effect.fail(mapPullRequestError("list", lookupFailures[0]!.failure, listResult));
      }
      return yield* Effect.fail(
        new PullRequestOperationError({
          operation: "list",
          detail: errors
            .map((entry) =>
              entry.projectTitle ? `${entry.projectTitle}: ${entry.message}` : entry.message,
            )
            .join("; "),
          listResult,
        }),
      );
    }

    return listResult;
  }).pipe(Effect.mapError((error) => mapPullRequestError("list", error)));
}

export function getGoat2PullRequestFilterOptions(
  wire: Goat2Wire,
  input: PullRequestFilterOptionsInput,
): Effect.Effect<
  PullRequestFilterOptions,
  PullRequestOperationError | PullRequestUnavailableError
> {
  return listGoat2PullRequests(wire, {
    state: "all",
    involvement: "all",
    ...(input.projectId !== undefined ? { projectId: input.projectId } : {}),
    ...(input.projectIds !== undefined ? { projectIds: input.projectIds } : {}),
    ...(input.host !== undefined ? { host: input.host } : {}),
    ...(input.query !== undefined ? { query: input.query } : {}),
    limit: MAX_GOAT2_PULL_REQUEST_LIST_LIMIT,
  }).pipe(
    Effect.map((list) => {
      const authorsByLogin = new Map<string, PullRequestActor>();
      const seenRefs = new Set<string>();
      const references: Array<PullRequestReferenceCandidate> = [];

      for (const entry of list.entries) {
        if (input.repository !== undefined && entry.repository !== input.repository) {
          continue;
        }
        if (entry.author && !authorsByLogin.has(entry.author.login)) {
          authorsByLogin.set(entry.author.login, entry.author);
        }
        const reference = `#${entry.number}`;
        const refKey = `${entry.repository}:${reference}`;
        if (!seenRefs.has(refKey)) {
          seenRefs.add(refKey);
          references.push({
            reference,
            kind: "change-request",
            number: entry.number,
            title: entry.title,
            state: entry.state,
          } as PullRequestReferenceCandidate);
        }
      }

      return Schema.decodeUnknownSync(PullRequestFilterOptions)({
        labels: [],
        authors: Array.from(authorsByLogin.values()),
        references,
        truncated: list.truncated,
      });
    }),
  );
}

export const GOAT2_THREAD_PULL_REQUEST_METHOD = "goat2.threadPullRequest" as const;

export const registerGoat2PrMethods = () => ({
  [WS_METHODS.pullRequestsInvalidate]: (wire: Goat2Wire, input: unknown) =>
    Effect.sync(() => {
      const decoded = Schema.decodeUnknownSync(PullRequestInvalidateInput)(input);
      if (decoded.filesViewedOnly) return;
      if (!decoded.reference) {
        oweRefreshForEveryRead(wire);
        return;
      }
      let state = refreshStates.get(wire);
      if (!state) {
        state = { all: false, keys: new Set() };
        refreshStates.set(wire, state);
      }
      const key = refreshKey(decoded.reference);
      if (state.all) state.keys.delete(key);
      else if (state.keys.size >= MAX_REFRESH_KEYS) refreshStates.set(wire, { all: true, keys: new Set() });
      else state.keys.add(key);
    }),
  [WS_METHODS.pullRequestsList]: (wire: Goat2Wire, input: unknown) =>
    listGoat2PullRequests(wire, (input ?? { state: "all" }) as PullRequestListInput),
  [WS_METHODS.pullRequestsFilterOptions]: (wire: Goat2Wire, input: unknown) =>
    getGoat2PullRequestFilterOptions(wire, input as PullRequestFilterOptionsInput),
  [WS_METHODS.pullRequestsSummary]: (wire: Goat2Wire, input: unknown) =>
    getGoat2PullRequestSummary(wire, input as PullRequestRef),
  [WS_METHODS.pullRequestsDetail]: (wire: Goat2Wire, input: unknown) =>
    getGoat2PullRequestDetail(wire, input as PullRequestRef),
  [WS_METHODS.pullRequestsPreview]: (wire: Goat2Wire, input: unknown) =>
    getGoat2PullRequestPreview(wire, input as PullRequestRef),
  [WS_METHODS.pullRequestsChecks]: (wire: Goat2Wire, input: unknown) =>
    getGoat2PullRequestChecks(wire, input as PullRequestRef),
  [WS_METHODS.pullRequestsSubscribeRefreshes]: (wire: Goat2Wire) =>
    subscribeGoat2PullRequestRefreshes(wire),
  [WS_METHODS.serverDiscoverSourceControl]: (wire: Goat2Wire) =>
    discoverGoat2SourceControl(wire),
  [WS_METHODS.reviewGetDiffPreview]: (wire: Goat2Wire, input: unknown) =>
    getGoat2ReviewDiffPreview(wire, input as ReviewDiffPreviewInput),
  [WS_METHODS.reviewGetDiffFileContents]: (wire: Goat2Wire, input: unknown) =>
    getGoat2ReviewDiffFileContents(wire, input as ReviewDiffFileContentsInput),
  [GOAT2_THREAD_PULL_REQUEST_METHOD]: (wire: Goat2Wire, input: unknown) =>
    getGoat2ThreadPullRequest(wire, input as { readonly threadId: string; readonly refresh?: boolean }),
});

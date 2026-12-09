import { diagnoseToken } from "./github-token-diagnostics.ts";
import { readRepositoryParent } from "./github-repository-parent.ts";
import { capabilityMetadata } from "./provider-writes.ts";
import { makeWatchBatchClient, readWatchFingerprintBatch, type WatchKey } from "./github-watch-batch.ts";
import { createHash } from "node:crypto";
import * as Effect from "effect/Effect";
import * as Redacted from "effect/Redacted";
import { SourceControlProviderKind } from "@goat/contracts";

import { SourceControlHost } from "../../../../packages/v1/source-control-core/src/server/SourceControlHost.ts";
import * as SourceControlRateLimit from "../../../../packages/v1/source-control-core/src/server/SourceControlRateLimit.ts";
import * as Layer from "effect/Layer";
import { HttpClient, HttpClientRequest } from "effect/http";
import { withOwnServices } from "../../../../packages/v1/source-control-core/src/server/driver.ts";
import * as GitHubPullRequestApi from "../../../../packages/v1/source-control-github/src/server/GitHubPullRequestApi.ts";
import * as GitHubPullRequestProvider from "../../../../packages/v1/source-control-github/src/server/GitHubPullRequestProvider.ts";
import * as GitHubRest from "../../../../packages/v1/source-control-github/src/server/GitHubRest.ts";
import { GitHubScopeCapture, noReplayGitHubHttpLayer } from "./github-http.ts";
import * as GitHubQuota from "../../../../packages/v1/source-control-github/src/server/GitHubQuota.ts";
import type { GitHubQuotaState } from "../../../../packages/v1/source-control-github/src/server/GitHubQuota.ts";
import { GitHubRequestPolicy, PinnedGitHubCredential, gitHubApiUrls, type GitHubRefusal } from "../../../../packages/v1/source-control-github/src/server/GitHubRequestPolicy.ts";
import { normalizeDestination } from "../host/index.ts";
import { ForgeError, type CredentialSnapshot, type Pause, type PullRequestActivity, type PullRequestDetail, type PullRequestKey } from "../protocol.ts";
import { toDetail, toSummary } from "./mapping.ts";
import { safeHttpUrl } from "../safeHttpUrl.ts";
import { excludeSeenAtBoundary, listCursorAt } from "../list-cursor.ts";
import { requestCredential } from "./runtime.ts";
import { issueCommentLinks, issueSearchTerm, parseGitHubIssue, parseIssueComments, parseIssueSearch, validIssueCreatedSince, validIssueAccountId } from "./github-issue.ts";
import { makeIssueWriteGraphql, parseIssueCapabilities, parseIssueCandidates } from "./github-issue-capabilities.ts";
import { IssueWritePreconditionError, writeGitHubIssue, type IssueWrite } from "./github-issue-writes.ts";
import { failClosedPermissions, pullRequestHoldReason, WritePreconditionError, PartialRerunUnknown, isMutationMethod } from "../pr-writes.ts";
import { ConditionalRestCache } from "./github-conditional-cache.ts";
import type { ProviderAdapter } from "./types.ts";
import { prReaders } from "./pr-reads.ts";
import { actionJobId, fetchLogLocation, readCheckLog } from "./github-check-log.ts";
import { readWorkflowJobs, readWorkflowRuns } from "./github-workflow-runs.ts";
import { dispatchWorkflow, listDispatchWorkflows } from "./github-workflow-dispatch.ts";
import { readDeployments, reviewDeployment } from "./github-deployments.ts";
import { cancelWorkflowRun } from "./github-cancel-run.ts";
import { failedCheckRunIds, rerunFailedChecks } from "./github-rerun.ts";
import { listAssigneeCandidates, makeAssigneeGraphql, readAssigneePermission, readAssignees, setAssignees } from "./github-assignees.ts";
import { makeSearchClient, SearchCoverageCache, searchFailure, searchPullRequestsAcross } from "./github-search.ts";
import { allCheckRunIds, rerunAllChecks } from "./github-rerun-all.ts";
import { queueMutationFor, parseMergeQueueResponse, queueMutationSucceeded } from "./github-merge-queue.ts";
import { makeMergeQueueClient } from "./github-merge-queue-graphql.ts";
import { makeCommentWriteClient } from "./github-comment-graphql.ts";
import { makeRequiredContextsClient, parsePolicyPage } from "./github-required-contexts.ts";
import { readRequiredPolicy, type RequiredPolicy } from "./github-ruleset-policy.ts";
import { commentDeleteScope, deleteGitHubComment } from "./github-comment-writes.ts";
import { dismissGitHubReview, reviewDismissScope } from "./github-review-writes.ts";
import { isSubjectOfPullRequest } from "../../../../packages/v1/source-control-github/src/server/gitHubReviewThreadScope.ts";
import { listMilestoneCandidates, readMilestone, readMilestonePermission, setMilestone } from "./github-milestone.ts";
import type { ProviderRuntime } from "./runtime.ts";
import type { ProviderChangeRequestActivity } from "../../../../packages/v1/source-control-core/src/server/PullRequestProvider.ts";
import type { PullRequestThreadCommentsResult } from "../../../../packages/v1/contracts/src/pullRequest.ts";
import { GraphQLClient, GraphQLGroup } from "effect/graphql";
import * as GitHubGraphQlClient from "../../../../packages/v1/source-control-github/src/server/gitHubGraphQlClient.ts";
import { PullRequestFilesViewed } from "../../../../packages/v1/source-control-github/src/server/pullRequestReads.graphql.ts";
import { toFileViewedState } from "../../../../packages/v1/source-control-github/src/server/gitHubFileViewedState.ts";
import { FILES_VIEWED_MAX_PAGES } from "../../../../packages/v1/source-control-github/src/server/gitHubPullRequestLimits.ts";

const CLOSING_ISSUES_TIMEOUT_MS = 5_000;
/** The host gives a detail read 30 s (crates/goat2-host-forge/src/forge/helper.rs); core plus optional reads stay within 20 s. */
const DETAIL_READ_BUDGET_MS = 20_000;

/** Time left for the optional closing-issues read after the core detail read took elapsedMs; 0 skips it. */
export function closingIssuesBudgetMs(elapsedMs: number): number {
  const left = DETAIL_READ_BUDGET_MS - Math.max(0, elapsedMs);
  return left < 250 ? 0 : Math.min(CLOSING_ISSUES_TIMEOUT_MS, left);
}

function isIssueUrl(value: string, host: string): boolean {
  try { const url = new URL(value), expected = new URL(`https://${host}`); return url.protocol === "https:" && url.host.toLowerCase() === expected.host.toLowerCase() && !url.username && !url.password && !expected.username && !expected.password && expected.pathname === "/" && !expected.search && !expected.hash; }
  catch { return false; }
}
const MAX_ISSUE_TITLE_CHARS = 256;
type ClosingIssues = NonNullable<PullRequestDetail["closingIssues"]>;

/** Reject malformed optional data before it reaches the closed detail protocol. */
export function boundedClosingIssues(value: ClosingIssues | undefined, host: string): ClosingIssues | undefined {
  if (!value || !Number.isInteger(value.totalCount) || value.totalCount < 0 || value.totalCount > 0xffff_ffff ||
      value.issues.length > 10 || value.totalCount < value.issues.length) return undefined;
  const issues: ClosingIssues["issues"][number][] = [];
  for (const issue of value.issues) {
    const parts = issue.repository.split("/");
    if (!Number.isInteger(issue.number) || issue.number < 1 || issue.number > 0xffff_ffff ||
        (issue.state !== "open" && issue.state !== "closed") ||
        !issue.url || issue.url !== issue.url.trim() || issue.url.length > 4096 || !isIssueUrl(issue.url, host) ||
        parts.length !== 2 || parts.some((part) => !part || part.length > 100 || part === "." || part === ".." || !/^[A-Za-z0-9_.-]+$/u.test(part))) return undefined;
    const title = Array.from(issue.title);
    issues.push({ ...issue, title: title.length > MAX_ISSUE_TITLE_CHARS ? title.slice(0, MAX_ISSUE_TITLE_CHARS - 1).join("") + "…" : issue.title });
  }
  return { totalCount: value.totalCount, issues };
}

export function parseCheckRunPage(body: string): PullRequestActivity["checkRuns"] {
  let data: unknown;
  try { data = JSON.parse(body); } catch { throw new ForgeError("transport"); }
  if (!data || typeof data !== "object" || !Array.isArray((data as { check_runs?: unknown }).check_runs)) throw new ForgeError("transport");
  return (data as { check_runs: unknown[] }).check_runs.map((raw) => {
    if (!raw || typeof raw !== "object" || Array.isArray(raw)) throw new ForgeError("transport");
    const row = raw as Record<string, unknown>;
    const nullable = (value: unknown): value is string | null => value === null || typeof value === "string";
    if (typeof row.node_id !== "string" || !row.node_id.trim() || typeof row.name !== "string" || !row.name.trim() ||
        typeof row.status !== "string" || !row.status.trim() || !nullable(row.conclusion) || !nullable(row.started_at) ||
        !nullable(row.completed_at) || !nullable(row.html_url) ||
        !(row.app == null || (typeof row.app === "object" && !Array.isArray(row.app)))) throw new ForgeError("transport");
    const app = row.app as { slug?: unknown; name?: unknown } | null | undefined;
    const author = typeof app?.slug === "string" ? app.slug : typeof app?.name === "string" ? app.name : null;
    return { id: row.node_id.trim(), name: row.name.trim(), author, status: row.status.trim(),
      conclusion: row.conclusion, startedAt: row.started_at, completedAt: row.completed_at, url: safeHttpUrl(row.html_url) };
  });
}

/** Complete the visible review-thread tails before the host advances its shared watermark. */
export async function completeReviewThreadTails(
  activity: ProviderChangeRequestActivity,
  fetchPage: (threadId: string, cursor: string) => Promise<PullRequestThreadCommentsResult>,
  issueAndReviewsComplete = false,
): Promise<ProviderChangeRequestActivity> {
  if (activity.reviewThreadsTruncated !== false) return activity;
  const remarks = [...activity.comments];
  for (const thread of activity.reviewThreads) {
    let cursor = thread.nextCommentsCursor ?? null;
    if (cursor === null) continue;
    const cursors = new Set<string>();
    const tail = new Map<string, (typeof thread.comments)[number]>();
    let hidden = 0;
    while (cursor !== null) {
      if (cursors.has(cursor) || cursors.size >= 100) throw new ForgeError("payload_too_large");
      cursors.add(cursor);
      const page = await fetchPage(thread.id, cursor);
      for (const comment of page.comments) tail.set(comment.id, comment);
      hidden += page.hiddenCount ?? 0;
      cursor = page.nextCursor;
    }
    if (thread.comments.length + tail.size + hidden < (thread.commentCount ?? 0)) throw new ForgeError("transport");
    for (const comment of tail.values()) remarks.push({ ...comment, kind: "review-comment", path: thread.path, reviewState: null });
  }
  // The provider combines thread-tail and issue/review truncation into one flag. Only a separate
  // read of that part can prove the combined result complete after these tails are fetched.
  return { ...activity, comments: [...new Map(remarks.map((comment) => [comment.id, comment])).values()],
    commentsTruncated: activity.commentsTruncated && !issueAndReviewsComplete };
}

// Include the actual secret value as well as every admitted identity component. The digest,
// never the raw credential, is used by the v1 batch, validator, quota and pause scopes.
function bind(snapshot: CredentialSnapshot, requestedHost: string) {
  const host = normalizeDestination(requestedHost);
  let origin: URL;
  try { origin = new URL(snapshot.origin); } catch { throw new ForgeError("bad_request"); }
  if (snapshot.provider !== "github" || !host || origin.protocol !== "https:" ||
      normalizeDestination(snapshot.origin) !== host || !snapshot.value.trim()) throw new ForgeError("bad_request");
  const fingerprint = createHash("sha256").update(JSON.stringify([
    snapshot.provider, origin.origin, snapshot.account, snapshot.sourceFingerprint,
    snapshot.credentialId ?? null, snapshot.generation ?? null, snapshot.value,
  ])).digest("hex");
  return { host, token: Redacted.make(snapshot.value), credentialFingerprint: fingerprint };
}

// GitHub answers identify the requested PR by their canonical URL and number. Do not
// attach a requested host/repository to an answer for a different PR.
function verifyUrl(key: PullRequestKey, url: string): void {
  try {
    const parsed = new URL(url);
    const parts = parsed.pathname.split("/").filter(Boolean).map(decodeURIComponent);
    const expected = key.repository.split("/");
    const [owner, repo, kind, number] = parts;
    const [expectedOwner, expectedRepo] = expected;
    if (parsed.protocol === "https:" && !parsed.username && !parsed.password &&
        parsed.host.toLowerCase() === normalizeDestination(key.host) && expected.length === 2 &&
        parts.length === 4 && owner !== undefined && repo !== undefined &&
        expectedOwner !== undefined && expectedRepo !== undefined &&
        owner.toLowerCase() === expectedOwner.toLowerCase() &&
        repo.toLowerCase() === expectedRepo.toLowerCase() && kind === "pull" &&
        number === String(key.number)) return;
  } catch { /* fixed error below */ }
  throw new ForgeError("transport");
}

function fixedFailure(error: { readonly reason?: string; readonly retryAt?: number }): ForgeError {
  switch (error.reason) {
    case "not-found": return new ForgeError("not_found");
    case "missing-tool":
    case "unauthenticated":
    case "forbidden": return new ForgeError("unavailable");
    case "rate-limited": return new ForgeError("rate_limited", error.retryAt);
    default: return new ForgeError("transport");
  }
}

function workflowRestFailure(error: { readonly reason?: string; readonly retryAt?: number }): ForgeError {
  const tag = (error as { readonly _tag?: string })._tag;
  if (tag === "GitHubApiNotFoundError") return new ForgeError("not_found");
  if (tag === "GitHubApiRateLimitError" || tag === "SourceControlRateLimitPausedError") return new ForgeError("rate_limited", error.retryAt);
  if (tag === "GitHubApiAuthenticationError" || tag === "GitHubNotSignedInError") return new ForgeError("unavailable");
  return fixedFailure(error);
}

/** The host can persist these value-free, credential-scoped observations in the recovery packet. */
export interface GitHubAdapter extends ProviderAdapter {
  refusalReport(snapshot: CredentialSnapshot, signal: AbortSignal): Promise<ReadonlyArray<GitHubRefusal>>;
  pauseUpdates(snapshot: CredentialSnapshot, signal: AbortSignal): Promise<ReadonlyArray<Pause>>;
  restorePauses(snapshot: CredentialSnapshot, pauses: ReadonlyArray<Pause>, signal: AbortSignal): Promise<void>;
  quotaState(snapshot: CredentialSnapshot, signal: AbortSignal): Promise<{
    readonly primary: ReadonlyArray<GitHubQuotaState>;
    readonly backoffRetryAt: number | null;
    readonly bucketBackoffs: ReadonlyArray<{ resource: "core" | "graphql" | "search" | "code_search"; until: number }>;
  }>;
}

const OPTIONAL_ASSIGNEE_DEADLINE_MS = 5_000;
/** GitHub's rate_limit endpoint is free; still, ask it at most once a minute per credential. */
const QUOTA_PROBE_INTERVAL_MS = 60_000;

export const makeGitHubAdapter = async (runtime: ProviderRuntime, _generation?: AbortSignal, options?: { optionalAssigneeDeadlineMs?: number }): Promise<GitHubAdapter> => {
  // Build the same v1 services once, including its raw reader so we can distinguish incomplete
  // issue/review pages from review-thread tails without bypassing the pinned quota scope.
  const services = GitHubPullRequestApi.layer.pipe(
    Layer.provideMerge(GitHubRest.layerWithDependencies),
    Layer.provideMerge(noReplayGitHubHttpLayer),
  );
  const instance = await runtime.build(withOwnServices(Effect.all({
    pullRequests: GitHubPullRequestProvider.make,
    quota: GitHubQuota.GitHubQuota,
    policy: GitHubRequestPolicy,
    raw: GitHubPullRequestApi.GitHubPullRequestApi,
    rest: GitHubRest.GitHubRest,
    assigneeGraphql: makeAssigneeGraphql,
    issueWriteGraphql: makeIssueWriteGraphql,
    watchBatch: makeWatchBatchClient,
    commentClient: makeCommentWriteClient,
    mergeQueue: makeMergeQueueClient,
    requiredContexts: makeRequiredContextsClient,
    viewed: GraphQLClient.make(GraphQLGroup.make(PullRequestFilesViewed).middleware(GitHubGraphQlClient.GitHubGraphQlAuth)).pipe(Effect.provide(GitHubGraphQlClient.layer)),
    search: makeSearchClient,
    http: HttpClient.HttpClient,
  }), services));
  const pr = instance.pullRequests;
  const conditionalCache = new ConditionalRestCache();
  if (!pr || !pr.getChangeRequestSummary) throw new ForgeError("unavailable");
  const summary = pr.getChangeRequestSummary;

  /** When each credential last asked GitHub for its balance (by credential fingerprint). */
  const probedAt = new Map<string, number>();
  /**
   * Asks GitHub's free rate_limit endpoint for this credential's current core and GraphQL balance
   * (it spends no quota) and replaces what the helper kept, so a reserve restored after a restart,
   * or one GitHub has since refilled, ends at once. At most once a minute per credential.
   */
  async function probeQuota(snapshot: CredentialSnapshot, requestedHost: string, signal: AbortSignal): Promise<boolean> {
    const pinned = bind(snapshot, requestedHost);
    const now = Date.now();
    if ((probedAt.get(pinned.credentialFingerprint) ?? 0) + QUOTA_PROBE_INTERVAL_MS > now) return false;
    if (probedAt.size >= 256) probedAt.clear();
    probedAt.set(pinned.credentialFingerprint, now);
    const effect = Effect.gen(function* () {
      const request = HttpClientRequest.get(gitHubApiUrls(pinned.host).rest + "/rate_limit").pipe(HttpClientRequest.setHeaders({
        accept: "application/vnd.github+json", "x-github-api-version": "2022-11-28", "user-agent": "goat",
        authorization: "Bearer " + Redacted.value(pinned.token),
      }));
      const response = yield* instance.http.execute(request).pipe(Effect.timeout("10 seconds"));
      if (response.status !== 200) return false;
      const body = (yield* response.json) as { resources?: Record<string, { limit?: unknown; remaining?: unknown; reset?: unknown }> };
      let refreshed = false;
      for (const resource of ["core", "graphql"] as const) {
        const entry = body?.resources?.[resource];
        const limit = entry?.limit, remaining = entry?.remaining, reset = entry?.reset;
        if (typeof limit !== "number" || typeof remaining !== "number" || typeof reset !== "number" ||
            !Number.isSafeInteger(limit) || !Number.isSafeInteger(remaining) || !Number.isSafeInteger(reset) || limit <= 0 || remaining < 0 || remaining > limit) continue;
        yield* instance.quota.refresh(pinned.host, resource, { limit, remaining, resetAtMs: reset * 1_000 });
        refreshed = true;
      }
      return refreshed;
    }).pipe(Effect.provideService(SourceControlRateLimit.CredentialScope, pinned.credentialFingerprint));
    try { return await runtime.run(effect, { signal, credential: requestCredential(snapshot) }); }
    catch { if (signal.aborted) throw new ForgeError("cancelled"); return false; }
  }

  async function restoredReserve(snapshot: CredentialSnapshot, signal: AbortSignal): Promise<boolean> {
    try { return (await quotaState(snapshot, signal)).primary.some((entry) => entry.restored === true && entry.resetAtMs > Date.now()); }
    catch { return false; }
  }

  async function read<A, E>(effect: Effect.Effect<A, E>, key: Pick<PullRequestKey, "host">, snapshot: CredentialSnapshot, signal: AbortSignal,
    mapFailure: (error: { readonly reason?: string; readonly retryAt?: number }) => ForgeError = fixedFailure, noWriteReplay = false): Promise<A> {
    try { return await readOnce(effect, key, snapshot, signal, mapFailure, noWriteReplay); }
    catch (error) {
      // A read refused by a reserve restored from the host (not one GitHub reported) may be refused
      // by stale state: ask GitHub, and read once more if it answered. A write is never repeated,
      // and a limit GitHub itself reported stands until its reset.
      if (noWriteReplay || !(error instanceof ForgeError) || error.code !== "rate_limited" ||
          !(await restoredReserve(snapshot, signal)) || !(await probeQuota(snapshot, key.host, signal))) throw error;
      return readOnce(effect, key, snapshot, signal, mapFailure, noWriteReplay);
    }
  }

  async function readOnce<A, E>(effect: Effect.Effect<A, E>, key: Pick<PullRequestKey, "host">, snapshot: CredentialSnapshot, signal: AbortSignal,
    mapFailure: (error: { readonly reason?: string; readonly retryAt?: number }) => ForgeError, noWriteReplay: boolean): Promise<A> {
    const pinned = bind(snapshot, key.host);
    try {
      return await runtime.run(effect.pipe(
        Effect.provideService(PinnedGitHubCredential, pinned),
        Effect.provideService(SourceControlRateLimit.CredentialScope, pinned.credentialFingerprint),
        Effect.mapError((error) => error instanceof WritePreconditionError || error instanceof IssueWritePreconditionError ? error : mapFailure(error as { reason?: string; retryAt?: number })),
      ), { signal, credential: requestCredential(snapshot), noWriteReplay });
    } catch (error) {
      if (signal.aborted) throw new ForgeError("cancelled");
      if (error instanceof WritePreconditionError || error instanceof IssueWritePreconditionError) throw error;
      if (error instanceof ForgeError) throw error;
      throw new ForgeError("transport");
    }
  }

  async function withOptionalAssigneeRead<A, B>(baseline: () => Promise<A>, effect: Effect.Effect<B, unknown>, key: PullRequestKey, credential: CredentialSnapshot, signal: AbortSignal): Promise<[A, B | undefined]> {
    const child = new AbortController();
    const cancel = () => child.abort();
    signal.addEventListener("abort", cancel, { once: true });
    if (signal.aborted) cancel();
    const deadline = setTimeout(cancel, options?.optionalAssigneeDeadlineMs ?? OPTIONAL_ASSIGNEE_DEADLINE_MS);
    const optional = read(effect, key, credential, child.signal).catch((error: unknown) => {
      if (signal.aborted) throw new ForgeError("cancelled");
      if (error instanceof ForgeError && error.code === "bad_request") throw error;
      if (error instanceof ForgeError && error.code === "cancelled" && !child.signal.aborted) throw error;
      return undefined;
    });
    try {
      return await Promise.all([baseline(), optional]);
    } finally {
      clearTimeout(deadline);
      signal.removeEventListener("abort", cancel);
      child.abort();
      // A failed baseline must not leave the optional HTTP request running.
      await optional.catch(() => undefined);
    }
  }

  const reads = prReaders(pr, read);
  const conditionalRead = (key: PullRequestKey, credential: CredentialSnapshot, signal: AbortSignal, path: string, operation: string, mapFailure = fixedFailure) => {
    const pinned = bind(credential, key.host);
    return conditionalCache.read({ ...key, host: pinned.host, fingerprint: pinned.credentialFingerprint, account: credential.account, path },
      (etag) => read(instance.rest.rest({ host: key.host, operation, path, ...(etag === undefined ? {} : { ifNoneMatch: etag }) }), key, credential, signal, mapFailure, true));
  };
  async function mergeQueueState(key: PullRequestKey, credential: CredentialSnapshot, signal: AbortSignal) {
    const [owner, name, ...extra] = key.repository.split("/");
    if (!owner || !name || extra.length) throw new WritePreconditionError();
    const result = await read(instance.mergeQueue.MergeQueueState({ owner, name, number: key.number }).pipe(GitHubGraphQlClient.call({ host: key.host, operation: "mergeQueueState" })), key, credential, signal);
    const state = parseMergeQueueResponse(result);
    if (!state) throw new ForgeError("transport");
    return state;
  }
  const searchCoverage = new SearchCoverageCache();

  async function quotaState(snapshot: CredentialSnapshot, signal: AbortSignal) {
    const host = normalizeDestination(snapshot.origin);
    if (!host) throw new ForgeError("bad_request");
    const pinned = bind(snapshot, host);
    const effect = Effect.gen(function* () {
      const limits = yield* SourceControlRateLimit.SourceControlRateLimit;
      const primary = yield* instance.quota.snapshot(host);
      const backoffRetryAt = yield* limits.check({ provider: SourceControlProviderKind.make("github"), host }).pipe(
        Effect.as(null as number | null),
        Effect.catchTag("SourceControlRateLimitPausedError", (error) => Effect.succeed(error.retryAt)),
      );
      const bucketBackoffs: Array<{ resource: "core" | "graphql" | "search" | "code_search"; until: number }> = [];
      for (const resource of ["core", "graphql", "search", "code_search"] as const) {
        const until = yield* limits.check({ provider: SourceControlProviderKind.make("github"), host, resource }).pipe(Effect.as(null as number | null), Effect.catchTag("SourceControlRateLimitPausedError", (error) => Effect.succeed(error.retryAt)));
        if (until !== null) bucketBackoffs.push({ resource, until });
      }
      return { primary, backoffRetryAt, bucketBackoffs };
    }).pipe(Effect.provideService(SourceControlRateLimit.CredentialScope, pinned.credentialFingerprint));
    try { return await runtime.run(effect, { signal, credential: requestCredential(snapshot) }); }
    catch { throw new ForgeError(signal.aborted ? "cancelled" : "transport"); }
  }
  return {
    async writePullRequest(method, key, input, credential, signal) {
      const mutating = isMutationMethod(method);
      const cacheKey = { ...key, host: normalizeDestination(key.host) ?? key.host };
      if (mutating) { conditionalCache.invalidate(cacheKey); instance.raw.invalidateRestReads(cacheKey); }
      try {
      const args = { ...key, ...input };
      if (method === "issue.capabilities") {
        const value = await read(instance.issueWriteGraphql(key, "permissions"), key, credential, signal);
        try { return parseIssueCapabilities(value); } catch { throw new ForgeError("transport"); }
      }
      if (method === "issue.candidates") {
        const value = await read(instance.issueWriteGraphql(key, "candidates", typeof input.query === "string" ? input.query : undefined), key, credential, signal);
        try { return parseIssueCandidates(value); } catch { throw new ForgeError("transport"); }
      }
      if (method === "issue.create" || method === "issue.comment" || method === "issue.update" || method === "issue.state") {
        const action = { ...input, kind: method.slice(6), ...(method === "issue.create" ? {} : { number: key.number }) } as IssueWrite;
        const permission = (request: IssueWrite) => instance.issueWriteGraphql(key, "permissions").pipe(Effect.flatMap((value) => Effect.try(() => {
          const caps = parseIssueCapabilities(value);
          const allowed = request.kind === "state" ? (request.state === "open" ? caps.reopen : caps.close) : caps[request.kind];
          return allowed && (!("labels" in request) && !("assignees" in request) || caps.metadata);
        })));
        return read(writeGitHubIssue(instance.rest.rest, key, action, permission), key, credential, signal, fixedFailure, true);
      }
      if (method === "pr.capabilities") {
        const [[{ viewerPermissions, detail, identity }, canAssign], canMilestone] = await withOptionalAssigneeRead(() => withOptionalAssigneeRead(async () => {
          const viewerPermissions = await read(pr.getViewerPermissions({ ...key, includeUpdateBranch: true }), key, credential, signal);
          const detail = await read(pr.getChangeRequest(key), key, credential, signal);
          verifyUrl(key, detail.url);
          const identity = pr.getRoutingIdentity ? await read(pr.getRoutingIdentity(key), key, credential, signal) : undefined;
          return { viewerPermissions, detail, identity };
        }, readAssigneePermission(instance.assigneeGraphql, key), key, credential, signal), readMilestonePermission(instance.assigneeGraphql, key), key, credential, signal);
        // v1's gitHubViewerPermissions grants ready/draft exactly when viewerAccess.canUpdate.
        // Re-running or cancelling jobs needs write access, the same grant as approving workflow runs.
        const actions = viewerPermissions.actions.includes("approve-workflows")
          ? [...viewerPermissions.actions, "rerun-failed-checks" as const, "cancel-workflow-run" as const, "dismiss-review" as const, "rerun-all-checks" as const, "enqueue-merge-queue" as const, "dequeue-merge-queue" as const, "approve-deployment" as const, "reject-deployment" as const, ...(detail.headRepositoryNameWithOwner?.toLowerCase() === key.repository.toLowerCase() ? ["dispatch-workflow" as const] : [])] : viewerPermissions.actions;
        // The provider reads at most 100 labels; refuse enqueue if more labels may be hidden.
        const allowedActions = detail.labelsComplete === true && await pullRequestHoldReason(detail) === null ? actions : actions.filter((action) => action !== "enqueue-merge-queue");
        return { capabilities: { ...pr.capabilities, assignees: true, milestone: true, deleteComment: true, workflowRuns: true, actions: [...pr.capabilities.actions, "rerun-failed-checks" as const, "cancel-workflow-run" as const, "dismiss-review" as const, "rerun-all-checks" as const, "enqueue-merge-queue" as const, "dequeue-merge-queue" as const, "dispatch-workflow" as const, "approve-deployment" as const, "reject-deployment" as const] },
          viewerPermissions: { ...failClosedPermissions({ ...viewerPermissions,
          editChangeRequest: viewerPermissions.actions.includes("ready"),
          maintainerEdits: detail.viewerPermissions.maintainerEdits === true }), assignees: canAssign === true, milestone: canMilestone === true, actions: allowedActions }, ...capabilityMetadata(detail, identity) };
      }
      if (method === "pr.routing_identity") {
        if (!pr.getRoutingIdentity) throw new ForgeError("unavailable");
        return read(pr.getRoutingIdentity(key), key, credential, signal);
      }
      if (method === "pr.merge_hold") {
        const detail = await read(pr.getChangeRequest(key), key, credential, signal);
        verifyUrl(key, detail.url);
        // A full first page can hide a hold label on the next page; fail closed.
        if (detail.labelsComplete !== true) throw new ForgeError("unavailable");
        return { reason: await pullRequestHoldReason(detail) };
      }
      const invoke = <A>(effect: Effect.Effect<A, unknown>) => read(effect, key, credential, signal, fixedFailure, true);
      // Re-run the failed jobs behind this pull request's failed checks, on the head the caller saw (required;
      // pr-writes.ts). A moved head or nothing left to re-run refuses instead of claiming success.
      const rerunChecks = async (input: { headSha?: unknown }) => {
        const detail = await read(pr.getChangeRequest(key), key, credential, signal);
        verifyUrl(key, detail.url);
        // Refusals before any re-run request are preconditions, not unknown outcomes (server.ts).
        if (typeof input.headSha !== "string" || detail.headSha !== input.headSha) throw new WritePreconditionError();
        const headRepository = detail.headRepositoryNameWithOwner ?? null;
        if (!detail.headBranch || !headRepository) throw new WritePreconditionError();
        const candidates = failedCheckRunIds(detail.checks, key.host, key.repository);
        if (candidates.ids.length === 0) throw new WritePreconditionError();
        const outcome = await invoke(rerunFailedChecks(instance.rest.rest, { host: key.host, repository: key.repository,
          headSha: input.headSha, runIds: candidates.ids, target: { number: key.number, headBranch: detail.headBranch, headRepository } }));
        if (outcome.rerun === 0 && outcome.failed === 0) throw new WritePreconditionError();
        // Some runs restarted and some did not (or were left out): report it rather than claim either.
        if (outcome.rerun > 0 && (outcome.failed > 0 || candidates.truncated)) throw new ForgeError("result_unknown");
        if (outcome.failed > 0) throw new ForgeError(outcome.refused ? "forbidden" : "transport");
        return {};
      };
      switch (method) {
        case "pr.watch_fingerprints": {
          const items = input.items as Array<{ repository: string; number: number }>;
          const keys: WatchKey[] = items.map((item) => ({ host: key.host, repository: item.repository, number: item.number }));
          // A quota refusal or GitHub rate limit answers rate_limited with its retry time, so the host
          // stops the whole watch sweep instead of falling back to full reads.
          return { fingerprints: await read(readWatchFingerprintBatch((request) => instance.watchBatch(key.host, request), keys), key, credential, signal, workflowRestFailure) };
        }
        case "pr.assignee_candidates": return read(listAssigneeCandidates(instance.assigneeGraphql, args as Parameters<typeof listAssigneeCandidates>[1]), key, credential, signal);
        case "pr.set_assignees": return invoke(setAssignees(instance.assigneeGraphql, instance.rest.rest, { ...key, assignees: input.assignees as string[], assigned: input.assigned as boolean }));
        case "pr.milestone_candidates": return read(listMilestoneCandidates(instance.rest.rest, { ...key, ...(typeof input.query === "string" ? { query: input.query } : {}) }), key, credential, signal);
        case "pr.set_milestone": return invoke(setMilestone(instance.assigneeGraphql, instance.rest.rest, { ...key, milestone: input.milestone as number | null }));
        case "pr.run_action": {
          if (input.action === "approve-deployment" || input.action === "reject-deployment") {
            const detail = await read(pr.getChangeRequest(key), key, credential, signal);
            verifyUrl(key, detail.url);
            if (typeof input.headSha !== "string" || detail.headSha !== input.headSha || typeof input.runId !== "number" || !Array.isArray(input.environmentIds) || !detail.headBranch || !detail.headRepositoryNameWithOwner) throw new WritePreconditionError();
            const accepted = await invoke(reviewDeployment(instance.rest.rest, { host: key.host, repository: key.repository, headSha: input.headSha, runId: input.runId, environmentIds: input.environmentIds as number[], state: input.action === "approve-deployment" ? "approved" : "rejected", comment: typeof input.message === "string" ? input.message : "", target: { number: key.number, headBranch: detail.headBranch, headRepository: detail.headRepositoryNameWithOwner } }, () => pr.getChangeRequest(key).pipe(Effect.map((current) => {
              try { verifyUrl(key, current.url); } catch { return false; }
              return current.headSha === input.headSha && current.headBranch === detail.headBranch && current.headRepositoryNameWithOwner?.toLowerCase() === detail.headRepositoryNameWithOwner?.toLowerCase();
            }))));
            if (!accepted) throw new WritePreconditionError();
            return {};
          }
          if ((args as { action?: unknown }).action === "enqueue-merge-queue" || (args as { action?: unknown }).action === "dequeue-merge-queue") {
            const { action, headSha } = input;
            if (typeof headSha !== "string") throw new WritePreconditionError();
            const state = await mergeQueueState(key, credential, signal);
            const mutation = queueMutationFor(state, { action: action === "enqueue-merge-queue" ? "enqueue" : "dequeue", headSha });
            const target = { host: key.host, operation: "mergeQueueMutation" };
            const result = mutation.action === "enqueue"
              ? await invoke(instance.mergeQueue.EnqueuePullRequest({ id: mutation.pullRequestId, head: mutation.expectedHeadOid }).pipe(GitHubGraphQlClient.call(target)))
              : await invoke(instance.mergeQueue.DequeuePullRequest({ id: mutation.pullRequestId }).pipe(GitHubGraphQlClient.call(target)));
            if (!queueMutationSucceeded(result, mutation.action === "enqueue" ? "enqueuePullRequest" : "dequeuePullRequest")) throw new ForgeError("result_unknown");
            return {};
          }
          if ((args as { action?: unknown }).action === "rerun-all-checks") {
            const { headSha } = args as { headSha?: unknown };
            const detail = await read(pr.getChangeRequest(key), key, credential, signal);
            verifyUrl(key, detail.url);
            if (typeof headSha !== "string" || detail.headSha !== headSha || !detail.headBranch || !detail.headRepositoryNameWithOwner) throw new WritePreconditionError();
            const candidates = allCheckRunIds(detail.checks, key.host, key.repository);
            if (!candidates.ids.length) throw new WritePreconditionError();
            const outcome = await invoke(rerunAllChecks(instance.rest.rest, { host: key.host, repository: key.repository, headSha, runIds: candidates.ids, target: { number: key.number, headBranch: detail.headBranch, headRepository: detail.headRepositoryNameWithOwner } }));
            if (outcome.unknown) throw new PartialRerunUnknown(outcome.rerun);
            if (outcome.rerun === 0 && outcome.failed === 0) throw new WritePreconditionError();
            if (outcome.rerun > 0 && (outcome.failed > 0 || outcome.skipped > 0 || candidates.truncated)) throw new PartialRerunUnknown(outcome.rerun);
            if (outcome.failed > 0) throw new ForgeError(outcome.refused ? "forbidden" : "transport");
            return {};
          }
          if ((args as { action?: unknown }).action === "cancel-workflow-run") {
            const { headSha, runId } = args as { headSha?: unknown; runId?: unknown };
            const detail = await read(pr.getChangeRequest(key), key, credential, signal);
            verifyUrl(key, detail.url);
            if (typeof headSha !== "string" || detail.headSha !== headSha || typeof runId !== "number" || !detail.headBranch || !detail.headRepositoryNameWithOwner) throw new WritePreconditionError();
            const cancelled = await invoke(cancelWorkflowRun(instance.rest.rest, { host: key.host, repository: key.repository, headSha, runId, target: { number: key.number, headBranch: detail.headBranch, headRepository: detail.headRepositoryNameWithOwner } }));
            if (!cancelled) throw new WritePreconditionError();
            return {};
          }
          if (input.action === "dispatch-workflow") {
            const detail = await read(pr.getChangeRequest(key), key, credential, signal);
            verifyUrl(key, detail.url);
            if (typeof input.headSha !== "string" || detail.headSha !== input.headSha || typeof input.workflowId !== "number" || !input.workflowInputs || typeof input.workflowInputs !== "object" || !detail.headBranch || !detail.headRepositoryNameWithOwner) throw new WritePreconditionError();
            const done = await dispatchWorkflow({ host: key.host, repository: key.repository, headSha: input.headSha, headBranch: detail.headBranch, headRepository: detail.headRepositoryNameWithOwner, workflowId: input.workflowId, inputs: input.workflowInputs as Record<string, unknown>, rest: (method, path, body) => read(instance.rest.rest({ host: key.host, operation: "dispatchWorkflow", method, path, ...(body === undefined ? {} : { body }), maxResponseBytes: 262144 }), key, credential, signal, workflowRestFailure, true) });
            if (!done) throw new WritePreconditionError();
            return {};
          }
          if ((args as { action?: unknown }).action === "rerun-failed-checks") return rerunChecks(args as { headSha?: unknown });
          if (input.action === "dismiss-review") {
            const [owner, name, ...extra] = key.repository.split("/");
            if (!owner || !name || extra.length || typeof input.reviewId !== "string" || typeof input.message !== "string") throw new WritePreconditionError();
            const id = input.reviewId, message = input.message;
            const target = { host: key.host, operation: "dismissReview" };
            await dismissGitHubReview(id, message, async () => {
              const subject = await read(instance.commentClient.PullRequestSubject({ owner, name, number: key.number, subjectId: id }).pipe(GitHubGraphQlClient.call(target)), key, credential, signal);
              if (!isSubjectOfPullRequest(subject)) return false;
              const scope = await read(instance.commentClient.ReviewDismissScope({ owner, name, number: key.number, id }).pipe(GitHubGraphQlClient.call(target)), key, credential, signal);
              return reviewDismissScope(scope);
            }, async () => {
              const result = await invoke(instance.commentClient.DismissReview({ id, message }).pipe(GitHubGraphQlClient.call(target)));
              if (result.dismissPullRequestReview === null) throw new ForgeError("result_unknown");
            });
            return {};
          }
          const result = await invoke(pr.runAction(args as Parameters<typeof pr.runAction>[0]));
          if (result === undefined) return {};
          verifyUrl(key, result.url);
          return { summary: toSummary(key, result, new Date().toISOString()) };
        }
        case "pr.update": {
          if (typeof input.baseRefName === "string") {
            const parts = key.repository.split("/");
            if (parts.length !== 2 || parts.some((part) => !part || part === "." || part === "..")) throw new WritePreconditionError();
            const result = await invoke(instance.rest.rest({ host: key.host, operation: "changePullRequestBase", method: "PATCH", path: `repos/${parts.map(encodeURIComponent).join("/")}/pulls/${key.number}`, body: { base: input.baseRefName } }));
            try {
              const returned: unknown = JSON.parse(result.body);
              if (result.truncated || result.invalidUtf8 || !returned || typeof returned !== "object" || (returned as { number?: unknown }).number !== key.number || (returned as { base?: { ref?: unknown } }).base?.ref !== input.baseRefName) throw new Error("invalid response");
            } catch { throw new ForgeError("result_unknown"); }
          } else { if (!pr.updateChangeRequest) throw new ForgeError("unavailable"); await invoke(pr.updateChangeRequest(args as Parameters<NonNullable<typeof pr.updateChangeRequest>>[0])); }
          break;
        }
        case "pr.comment": await invoke(pr.comment(args as Parameters<typeof pr.comment>[0])); break;
        case "pr.update_comment": {
          if (input.kind === "delete-issue-comment" || input.kind === "delete-review-comment") {
            const [owner, name, ...extra] = key.repository.split("/");
            if (!owner || !name || extra.length || typeof input.commentId !== "string") throw new WritePreconditionError();
            const id = input.commentId;
            const kind = input.kind === "delete-issue-comment" ? "issue-comment" : "review-comment";
            const target = { host: key.host, operation: "deleteComment" };
            await deleteGitHubComment({ id, kind }, async () => {
              const subject = await read(instance.commentClient.PullRequestSubject({ owner, name, number: key.number, subjectId: id }).pipe(GitHubGraphQlClient.call(target)), key, credential, signal);
              if (!isSubjectOfPullRequest(subject)) return { belongs: false, authored: false };
              const scope = await read(instance.commentClient.CommentDeleteScope({ owner, name, number: key.number, id }).pipe(GitHubGraphQlClient.call(target)), key, credential, signal);
              return commentDeleteScope(scope, kind);
            }, async (commentKind) => {
              const result = await invoke((commentKind === "issue-comment" ? instance.commentClient.DeleteIssueComment({ id }) : instance.commentClient.DeleteReviewComment({ id })).pipe(GitHubGraphQlClient.call(target)));
              if (Object.values(result).some((value) => value === null)) throw new ForgeError("result_unknown");
            });
          } else {
            if (!pr.updateComment) throw new ForgeError("unavailable");
            await invoke(pr.updateComment(args as Parameters<NonNullable<typeof pr.updateComment>>[0]));
          }
          break;
        }
        case "pr.submit_review": await invoke(pr.submitReview(args as Parameters<typeof pr.submitReview>[0])); break;
        case "pr.reply_thread": await invoke(pr.replyToThread(args as Parameters<typeof pr.replyToThread>[0])); break;
        case "pr.set_thread_resolution": await invoke(pr.setThreadResolution(args as Parameters<typeof pr.setThreadResolution>[0])); break;
        case "pr.set_reaction": await invoke(pr.setReaction(args as Parameters<typeof pr.setReaction>[0])); break;
        case "pr.set_file_viewed": {
          if (!pr.getFilesViewed || !pr.setFilesViewed || typeof input.path !== "string" || typeof input.viewed !== "boolean") throw new WritePreconditionError();
          let files;
          try { files = await read(pr.getFilesViewed(key), key, credential, signal); } catch { throw new WritePreconditionError(); }
          if (!files.files.some((file) => file.path === input.path)) throw new WritePreconditionError();
          await invoke(pr.setFilesViewed({ ...key, files: [{ path: input.path, viewed: input.viewed }] }));
          break;
        }
        case "pr.reviewer_candidates": return await invoke(pr.listReviewerCandidates(args as Parameters<typeof pr.listReviewerCandidates>[0]));
        case "pr.request_reviewers": await invoke(pr.setReviewerRequest(args as Parameters<typeof pr.setReviewerRequest>[0])); break;
        case "pr.base_candidates": {
          const parts = key.repository.split("/");
          if (parts.length !== 2 || parts.some((part) => !part || part === "." || part === "..")) throw new ForgeError("bad_request");
          const reply = await read(instance.rest.rest({ host: key.host, operation: "pullRequestBaseBranches", path: `repos/${parts.map(encodeURIComponent).join("/")}/branches?per_page=100` }), key, credential, signal);
          let rows: unknown; try { rows = JSON.parse(reply.body); } catch { throw new ForgeError("transport"); }
          if (reply.truncated || reply.invalidUtf8 || !Array.isArray(rows) || rows.length > 100 || !rows.every((row) => row && typeof row.name === "string" && row.name.trim() === row.name && row.name.length > 0 && row.name.length <= 255 && !/[\x00-\x20\x7f]/u.test(row.name))) throw new ForgeError("transport");
          return { candidates: rows.map((row) => row.name as string), truncated: rows.length === 100 };
        }
        case "pr.label_candidates": if (!pr.listLabelCandidates) throw new ForgeError("unavailable"); return await invoke(pr.listLabelCandidates(args as Parameters<NonNullable<typeof pr.listLabelCandidates>>[0]));
        case "pr.set_labels": if (!pr.setLabels) throw new ForgeError("unavailable"); await invoke(pr.setLabels(args as Parameters<NonNullable<typeof pr.setLabels>>[0])); break;
      }
      return {};
      } finally { if (mutating) { conditionalCache.invalidate(cacheKey); instance.raw.invalidateRestReads(cacheKey); } }
    },
    async getPullRequestDeployments(key, credential, signal) {
      const detail = await read(pr.getChangeRequest(key), key, credential, signal);
      verifyUrl(key, detail.url);
      if (!detail.headSha) throw new ForgeError("unavailable");
      const target = detail.headBranch && detail.headRepositoryNameWithOwner ? { number: key.number, headBranch: detail.headBranch, headRepository: detail.headRepositoryNameWithOwner } : null;
      return read(readDeployments(instance.rest.rest, { host: key.host, repository: key.repository, headSha: detail.headSha, target }), key, credential, signal);
    },
    async getPullRequestWorkflowRuns(key, credential, signal) {
      const detail = await read(pr.getChangeRequest(key), key, credential, signal);
      verifyUrl(key, detail.url);
      if (!detail.headSha || !/^[0-9a-f]{40,64}$/iu.test(detail.headSha)) throw new ForgeError("transport");
      const input = { repository: key.repository, host: key.host, headSha: detail.headSha,
        rest: (path: string) => conditionalRead(key, credential, signal, path, "readWorkflowRuns") };
      if (key.includeWorkflows) {
        if (detail.headRepositoryNameWithOwner?.toLowerCase() !== key.repository.toLowerCase()) return { runs: [], jobs: [], workflows: [], truncated: false };
        const listing = await listDispatchWorkflows({ repository: key.repository, headSha: detail.headSha, rest: (method, path) => read(instance.rest.rest({ host: key.host, operation: "listDispatchWorkflows", method, path, maxResponseBytes: 262144 }), key, credential, signal, workflowRestFailure, true) });
        return { runs: [], jobs: [], ...listing };
      }
      return key.runId === undefined ? { ...await readWorkflowRuns(input), jobs: [] } : { runs: [], ...await readWorkflowJobs({ ...input, runId: key.runId }) };
    },
    async getPullRequestCheckLog(key, credential, signal) {
      if (actionJobId(key.checkUrl, key.host, key.repository) === null) return { log: null, detail: "not a GitHub Actions job" };
      const detail = await read(pr.getChangeRequest(key), key, credential, signal);
      verifyUrl(key, detail.url);
      if (!detail.headSha) throw new ForgeError("transport");
      return readCheckLog({ host: key.host, repository: key.repository, checkUrl: key.checkUrl, headSha: detail.headSha, signal,
        rest: async (path) => {
          const metadata = path.includes("/check-runs/");
          const mapRestFailure = (error: { readonly reason?: string; readonly retryAt?: number }) => {
            const tag = (error as { _tag?: string })._tag;
            if (tag === "GitHubApiRateLimitError" || tag === "SourceControlRateLimitPausedError") return new ForgeError("rate_limited", error.retryAt);
            return fixedFailure(error);
          };
          const result = await read(instance.rest.rest({ host: key.host, operation: "readCheckJob", method: "GET", path, ...(metadata ? { maxResponseBytes: 1024 * 1024 } : {}) }), key, credential, signal, mapRestFailure, metadata);
          if (metadata && result.truncated) throw new ForgeError("transport");
          return result;
        },
        location: async (path) => {
          const pinned = await read(instance.rest.credential(key.host), key, credential, signal);
          const response = await fetchLogLocation(gitHubApiUrls(key.host).rest, path, Redacted.value(pinned.token), signal);
          if (response.status === 401) throw new ForgeError("unauthenticated");
          if (response.status === 403) throw new ForgeError("forbidden");
          return response;
        },
        storage: (url, init) => fetch(url, init),
      });
    },
    kind: "github",
    async getPullRequestViewedFiles(key, credential, signal) {
      const [owner, name, ...extra] = key.repository.split("/");
      if (!owner || !name || extra.length) throw new ForgeError("bad_request");
      const files: Array<{ path: string; state: "viewed" | "unviewed" | "dismissed" }> = [];
      const cursors = new Set<string>();
      let after: string | undefined;
      for (let page = 0; page < FILES_VIEWED_MAX_PAGES; page++) {
        const result = await read(instance.viewed.PullRequestFilesViewed({ owner, name, number: key.number, ...(after ? { after } : {}) }).pipe(GitHubGraphQlClient.call({ host: key.host, operation: "getPullRequestFilesViewed" })), key, credential, signal);
        const connection = result.repository?.pullRequest?.files;
        if (!connection || !connection.pageInfo || !connection.nodes) throw new ForgeError("transport");
        for (const node of connection.nodes) {
          if (!node || !node.path) throw new ForgeError("transport");
          files.push({ path: node.path, state: toFileViewedState(node.viewerViewedState) });
        }
        if (!connection.pageInfo.hasNextPage) return { files, truncated: false };
        const cursor = connection.pageInfo.endCursor;
        if (!cursor || !cursor.trim() || cursors.has(cursor)) throw new ForgeError("transport");
        cursors.add(cursor); after = cursor;
      }
      return { files, truncated: true };
    },
    async getRepositoryParent(key, credential, signal) {
      return readRepositoryParent({ ...key, rest: (path) => read(instance.rest.rest({ host: key.host, operation: "repositoryParent", path }), key, credential, signal) });
    },
    getCheckoutInfo: reads.checkout,
      getPullRequestTimeline: reads.timeline as NonNullable<ProviderAdapter["getPullRequestTimeline"]>,
    getPullRequestDiff: reads.diff as NonNullable<ProviderAdapter["getPullRequestDiff"]>,
    getPullRequestDiffFileContents: reads.contents as NonNullable<ProviderAdapter["getPullRequestDiffFileContents"]>,
    quotaState,
    async refusalReport(snapshot, signal) {
      const host = normalizeDestination(snapshot.origin);
      if (!host) throw new ForgeError("bad_request");
      const pinned = bind(snapshot, host);
      const effect = instance.policy.refusals(host).pipe(Effect.provideService(SourceControlRateLimit.CredentialScope, pinned.credentialFingerprint));
      try { return await runtime.run(effect, { signal, credential: requestCredential(snapshot) }); }
      catch { throw new ForgeError(signal.aborted ? "cancelled" : "transport"); }
    },
    async spendReport(snapshot, signal) {
      const host = normalizeDestination(snapshot.origin);
      if (!host) throw new ForgeError("bad_request");
      const pinned = bind(snapshot, host);
      const effect = instance.policy.spend(host).pipe(Effect.provideService(SourceControlRateLimit.CredentialScope, pinned.credentialFingerprint));
      try { return { windows: await runtime.run(effect, { signal, credential: requestCredential(snapshot) }) }; }
      catch { throw new ForgeError(signal.aborted ? "cancelled" : "transport"); }
    },
    async quotaReport(snapshot, signal) {
      const state = await quotaState(snapshot, signal);
      return state.primary.flatMap((entry) => entry.resource === "core" || entry.resource === "graphql" || entry.resource === "search" || entry.resource === "code_search"
        ? [{ resource: entry.resource, limit: entry.limit, remaining: entry.remaining, resetAtMs: entry.resetAtMs, restored: entry.restored === true }]
        : []);
    },
    async pauseUpdates(snapshot, signal) {
      const state = await quotaState(snapshot, signal);
      const now = Date.now();
      const primary = state.primary.filter((entry) => entry.remaining < entry.limit * 0.1 && entry.resetAtMs > now && Number.isSafeInteger(entry.resetAtMs));
      const pauses: Pause[] = [];
      for (const entry of primary) {
        if (entry.resource === "core" || entry.resource === "graphql" || entry.resource === "search" || entry.resource === "code_search") pauses.push({ mechanism: `reserve-${entry.resource}`, until: entry.resetAtMs });
      }
      for (const entry of state.bucketBackoffs) pauses.push({ mechanism: `primary-${entry.resource}`, until: entry.until });
      if (state.backoffRetryAt !== null && Number.isSafeInteger(state.backoffRetryAt) && state.backoffRetryAt > now) pauses.push({ mechanism: "rate-limit-backoff", until: state.backoffRetryAt });
      return pauses;
    },
    async restorePauses(snapshot, pauses, signal) {
      const host = normalizeDestination(snapshot.origin);
      if (!host) throw new ForgeError("bad_request");
      const pinned = bind(snapshot, host);
      const effect = Effect.gen(function* () {
        const limits = yield* SourceControlRateLimit.SourceControlRateLimit;
        for (const pause of pauses) {
          if (pause.until <= Date.now()) continue;
          if (pause.mechanism === "primary-quota-reserve") yield* instance.quota.restore(host, pause.until);
          else if (pause.mechanism === "rate-limit-backoff") yield* limits.restore({ provider: SourceControlProviderKind.make("github"), host, retryAt: pause.until });
          else if (pause.mechanism.startsWith("reserve-")) yield* instance.quota.restore(host, pause.until, pause.mechanism.slice("reserve-".length));
          else yield* limits.restore({ provider: SourceControlProviderKind.make("github"), host, resource: pause.mechanism.slice("primary-".length), retryAt: pause.until });
        }
      }).pipe(Effect.provideService(SourceControlRateLimit.CredentialScope, pinned.credentialFingerprint));
      try { await runtime.run(effect, { signal, credential: requestCredential(snapshot) }); }
      catch { throw new ForgeError(signal.aborted ? "cancelled" : "transport"); }
    },
    async status(request, signal) {
      // Only the version is probed through the bounded process port. In particular, no
      // gh auth token/status or environment credential is consulted for this snapshot.
      const probe = Effect.gen(function* () {
        const host = yield* SourceControlHost;
        return yield* host.process.run({
          operation: "GitHub.discovery.version", command: "gh", args: ["--version"],
          cwd: request.cwd ?? process.cwd(), timeoutMs: 5_000, maxOutputBytes: 8_000,
          env: { GH_PROMPT_DISABLED: "1" },
        }).pipe(Effect.map((result) => ({ available: true, text: result.stdout })), Effect.orElseSucceed(() => ({ available: false, text: "" })));
      });
      let cli: { available: boolean; text: string };
      try { cli = await runtime.run(probe, { signal }); }
      catch { if (signal.aborted) throw new ForgeError("cancelled"); throw new ForgeError("transport"); }
      const match = /^gh version (\d+(?:\.\d+){1,3}(?:[-+][a-zA-Z0-9.-]+)?)(?:\s|$)/.exec(cli.text);
      let auth: "authenticated" | "unauthenticated" | "unknown" = "unknown";
      let account: string | null = null;
      let host: string | null = null;
      let tokenDiagnostics: ReturnType<typeof diagnoseToken> | undefined;
      if (request.credential) {
        const snapshot = request.credential;
        const destination = normalizeDestination(snapshot.origin);
        if (!destination) throw new ForgeError("bad_request");
        host = destination;
        const key = { cwd: request.cwd ?? process.cwd(), host: destination, repository: "status/status", number: 1 };
        try {
          let scopes: string | null = null;
          const viewer = pr.getViewer({ cwd: key.cwd, host: destination }).pipe(Effect.provideService(GitHubScopeCapture, {
            url: `${gitHubApiUrls(destination).rest}/user`,
            capture: (value) => { scopes = value; },
          }));
          account = await read(viewer, key, snapshot, signal,
            (error) => error.reason === "rate-limited" ? new ForgeError("rate_limited", error.retryAt) : new ForgeError(error.reason === "unauthenticated" ? "unavailable" : "transport"));
          auth = "authenticated";
          tokenDiagnostics = diagnoseToken(snapshot.value, scopes);
        } catch (error) {
          if (error instanceof ForgeError && error.code === "cancelled") throw error;
          if (error instanceof ForgeError && (error.code === "bad_request" || error.code === "rate_limited")) throw error;
          if (error instanceof ForgeError && error.code === "unavailable") auth = "unauthenticated";
        }
      }
      return {
        kind: "github", label: "GitHub", executable: "gh",
        status: cli.available || auth === "authenticated" ? "available" : "missing",
        version: match?.[1] ?? null,
        installHint: "Install GitHub CLI from https://cli.github.com/.", detail: null,
        auth: { status: auth, account, host, detail: null },
        ...(tokenDiagnostics ? { tokenDiagnostics } : {}),
      };
    },
    async getIssue(key, credential, signal) {
      const parts = key.repository.split("/");
      if (parts.length !== 2 || parts.some((part) => !/^[A-Za-z0-9_.-]+$/u.test(part) || part === "." || part === "..")) throw new ForgeError("bad_request");
      const mapFailure = (error: { readonly reason?: string; readonly retryAt?: number }) => {
        const tag = (error as { readonly _tag?: string })._tag;
        if (tag === "GitHubApiNotFoundError") return new ForgeError("not_found");
        if (tag === "GitHubApiRateLimitError" || tag === "SourceControlRateLimitPausedError") return new ForgeError("rate_limited", error.retryAt);
        if (tag === "GitHubApiAuthenticationError" || tag === "GitHubNotSignedInError") return new ForgeError("unauthenticated");
        return fixedFailure(error);
      };
      const result = await read(instance.rest.rest({ host: key.host, operation: "getIssue", path: `repos/${parts.map(encodeURIComponent).join("/")}/issues/${key.number}`, maxResponseBytes: 16777216 }), key, credential, signal, mapFailure, true);
      if (result.status !== 200 || result.truncated || result.invalidUtf8) throw new ForgeError("transport");
      let value: unknown; try { value = JSON.parse(result.body); } catch { throw new ForgeError("transport"); }
      if (value !== null && typeof value === "object" && !Array.isArray(value) && Object.hasOwn(value, "pull_request") && (value as { pull_request?: unknown }).pull_request !== null && typeof (value as { pull_request?: unknown }).pull_request === "object" && !Array.isArray((value as { pull_request?: unknown }).pull_request) && (value as { number?: unknown }).number === key.number) throw new ForgeError("not_found");
      return parseGitHubIssue(value, key);
    },
    async getIssueComments(key, credential, signal) {
      const parts = key.repository.split("/");
      if (parts.length !== 2 || parts.some((part) => !/^[A-Za-z0-9_.-]+$/u.test(part) || part === "." || part === "..") || !Number.isSafeInteger(key.page) || key.page < 0 || key.page > 15000) throw new ForgeError("bad_request");
      const route = `repos/${parts.map(encodeURIComponent).join("/")}/issues/${key.number}/comments`;
      const endpoint = `${gitHubApiUrls(key.host).rest}/${route}`;
      let page = key.page || 1;
      for (let reads = 0; reads < 4; reads++) {
        const reply = await read(instance.rest.rest({ host: key.host, operation: "getIssueComments", path: `${route}?per_page=20&page=${page}`, maxResponseBytes: 16777216 }), key, credential, signal, fixedFailure, true);
        if (reply.status !== 200 || reply.truncated || reply.invalidUtf8) throw new ForgeError("transport");
        let value: unknown; try { value = JSON.parse(reply.body); } catch { throw new ForgeError("transport"); }
        const parsed = parseIssueComments(value, { ...key, page });
        if (key.page !== 0) return parsed;
        const links = issueCommentLinks(reply.headers.link, endpoint);
        const target = links.last && links.last > page ? links.last : links.next;
        if (target === null) return parsed;
        if (target <= page) throw new ForgeError("transport");
        page = target;
      }
      throw new ForgeError("transport");
    },
    async searchIssues(key, credential, signal) {
      const parts = key.repository.split("/");
      if (parts.length !== 2 || parts.some((part) => !/^[A-Za-z0-9_.-]+$/u.test(part) || part === "." || part === "..") || !["open", "closed"].includes(key.state) || !Number.isSafeInteger(key.page) || key.page < 1 || key.page > 34 || key.offset !== undefined && (!Number.isSafeInteger(key.offset) || key.offset < 0 || key.offset > 29) || key.query.length > 256 || /\p{Cc}/u.test(key.query) || key.labels.length > 10 || key.labels.some((label) => !label || label.length > 100 || /\p{Cc}/u.test(label))) throw new ForgeError("bad_request");
      if (key.createdSince !== undefined ? (!validIssueCreatedSince(key.createdSince) || !validIssueAccountId(key.expectedAccountId) || key.state !== "open" || key.page !== 1 || key.offset !== undefined || key.query !== "" || key.labels.length !== 0 || key.assignedToMe) : key.expectedAccountId !== undefined) throw new ForgeError("bad_request");
      if (key.createdSince) {
        const permissions = await read(instance.issueWriteGraphql(key, "permissions"), key, credential, signal);
        let accountId: string; try { accountId = parseIssueCapabilities(permissions).accountId; } catch { throw new ForgeError("transport"); }
        if (accountId !== key.expectedAccountId) throw new ForgeError("forbidden");
      }
      const q = key.createdSince ? [`repo:${key.repository}`, "is:issue", "author:@me", `created:>=${key.createdSince}`].join(" ") : [`repo:${key.repository}`, "is:issue", `is:${key.state}`, ...(key.assignedToMe ? ["assignee:@me"] : []), ...key.labels.map((label) => `label:${issueSearchTerm(label)}`), ...key.query.split(/\s+/u).filter(Boolean).map(issueSearchTerm)].join(" ");
      const params = new URLSearchParams({ q, per_page: "30", page: String(key.page) });
      if (key.createdSince) { params.set("sort", "created"); params.set("order", "desc"); }
      const reply = await read(instance.rest.rest({ host: key.host, operation: "searchIssues", path: `search/issues?${params}`, maxResponseBytes: 16777216 }), key, credential, signal, fixedFailure, true);
      if (reply.status !== 200 || reply.truncated || reply.invalidUtf8) throw new ForgeError("transport");
      let value: unknown; try { value = JSON.parse(reply.body); } catch { throw new ForgeError("transport"); }
      return parseIssueSearch(value, key);
    },
    async getPullRequest(key, credential, signal) {
      const result = await read(summary(key), key, credential, signal);
      verifyUrl(key, result.url);
      return toSummary(key, result, new Date().toISOString());
    },
    async listPullRequests(key, credential, signal) {
      const fail = (error: { readonly reason?: string; readonly retryAt?: number }) =>
        error.reason === "unauthenticated" ? new ForgeError("unauthenticated") :
        error.reason === "forbidden" ? new ForgeError("forbidden") : fixedFailure(error);
      const viewer = await read(pr.getViewer({ cwd: key.cwd, host: key.host }), key, credential, signal, fail);
      const page = await read(pr.listChangeRequests({ cwd: key.cwd, host: key.host, repository: key.repository,
        // The vendored provider interface predates these two GitHub-only wire values; its
        // GitHub implementation accepts them and always uses repository-scoped search.
        state: key.state, involvement: key.involvement as Parameters<typeof pr.listChangeRequests>[0]["involvement"], viewer, limit: key.limit,
        ...(key.query === undefined ? {} : { query: key.query }),
        ...((key.author === undefined && key.draft === undefined && key.review === undefined && key.checks === undefined && key.labels === undefined) ? {} : { filters: {
          ...(key.author === undefined ? {} : { author: key.author }),
          ...(key.draft === undefined ? {} : { draft: key.draft ? "only" as const : "hide" as const }),
          ...(key.review === undefined ? {} : { review: key.review }),
          // The vendored provider interface predates pending as a list filter.
          ...(key.checks === undefined ? {} : { checks: key.checks as "passing" | "failing" }),
          ...(key.labels === undefined ? {} : { labels: key.labels.map((label) => [label]) }),
        } }),
        ...(key.cursor === undefined ? {} : { cursor: key.cursor }) }), key, credential, signal, fail);
      const syncedAt = new Date().toISOString();
      const fetched = page.items.map((row) => {
        const identity = { cwd: key.cwd, host: key.host, repository: key.repository, number: row.number };
        verifyUrl(identity, row.url);
        return toSummary(identity, row, syncedAt);
      });
      const items = excludeSeenAtBoundary(key.cursor, fetched);
      const serverFilteredFields = (["review", "checks", "labels"] as const).filter((field) => key[field] !== undefined);
      return { scopeId: key.scopeId, host: key.host, repository: key.repository, items,
        truncated: page.truncated, continues: page.continues,
        ...(serverFilteredFields.length ? { serverFilteredFields } : {}),
        ...(page.continues && page.truncated && fetched.length ? { nextCursor: listCursorAt(key, fetched, page.cursorAdvance ?? items.length, page.resumeAfter) } : {}) };
    },
    searchPullRequests(key, credential, signal) {
      return searchPullRequestsAcross({
        client: instance.search, coverage: searchCoverage,
        run: (effect, snapshot, abort) => read(effect, key, snapshot, abort, searchFailure),
        viewer: (input) => instance.raw.getRoutingIdentity(input).pipe(Effect.map((identity) => identity.viewer)),
      }, key, credential, signal);
    },
    async getPullRequestDetail(key, credential, signal) {
      const [[detail, assignees], milestone] = await withOptionalAssigneeRead(() => withOptionalAssigneeRead(async () => {
        const started = Date.now();
        const result = await read(pr.getChangeRequest(key), key, credential, signal);
        verifyUrl(key, result.url);
        const detail = { ...toDetail(key, result, new Date().toISOString()),
          ...(result.maintainerCanModify === undefined ? {} : { maintainerCanModify: result.maintainerCanModify }),
          ...(result.viewerPermissions.maintainerEdits === undefined ? {} : { canEditMaintainerEdits: result.viewerPermissions.maintainerEdits }) };
        let queueDetail: Pick<PullRequestDetail, "mergeQueue"> = {};
        const queueBudget = closingIssuesBudgetMs(Date.now() - started);
        if (queueBudget > 0) {
          try {
            const state = await mergeQueueState(key, credential, AbortSignal.any([signal, AbortSignal.timeout(queueBudget)]));
            if (state.headSha === result.headSha) queueDetail = { mergeQueue: { enabled: state.queueEnabled, autoMergeAllowed: state.autoMergeAllowed, entryState: state.entryState } };
          } catch { if (signal.aborted) throw new ForgeError("cancelled"); }
        }
        let requiredPolicy: RequiredPolicy = { state: "unknown", contexts: [], checkApps: [] };
        const policyBudget = closingIssuesBudgetMs(Date.now() - started);
        if (policyBudget > 0) {
          const [owner, name, ...rest] = key.repository.split("/");
          if (owner && name && rest.length === 0) {
            try {
              const policySignal = AbortSignal.any([signal, AbortSignal.timeout(policyBudget)]);
              requiredPolicy = await readRequiredPolicy(async (after) => {
                const page = await read(instance.requiredContexts.RequiredCheckContexts({ owner, name, number: key.number, after }).pipe(GitHubGraphQlClient.call({ host: key.host, operation: "requiredCheckContexts" })), key, credential, policySignal, fixedFailure, true);
                return parsePolicyPage(page, result.headSha ?? undefined);
              }, result.baseBranch);
              if (signal.aborted) throw new ForgeError("cancelled");
            } catch { if (signal.aborted) throw new ForgeError("cancelled"); }
          }
        }
        const withPolicy = { ...detail, ...queueDetail, requiredPolicy };
        // The optional read shares the host's deadline and never delays core detail past it.
        const budget = closingIssuesBudgetMs(Date.now() - started);
        if (budget === 0) return withPolicy;
        try {
          const optionalSignal = AbortSignal.any([signal, AbortSignal.timeout(budget)]);
          const closingIssues = boundedClosingIssues(await read(instance.raw.getPullRequestClosingIssues(key), key, credential, optionalSignal, fixedFailure, true), key.host);
          return closingIssues === undefined ? withPolicy : { ...withPolicy, closingIssues };
        } catch {
          if (signal.aborted) throw new ForgeError("cancelled");
          return withPolicy;
        }
      }, readAssignees(instance.assigneeGraphql, key), key, credential, signal), readMilestone(instance.rest.rest, key), key, credential, signal);
      return { ...detail, ...(assignees === undefined ? {} : { assignees }), ...(milestone === undefined ? {} : { milestone }) };
    },
    async getPullRequestActivity(key, credential, signal) {
      const [initialActivity, viewer, detail] = await Promise.all([
        read(pr.getChangeRequestActivity(key), key, credential, signal),
        read(pr.getViewer(key), key, credential, signal),
        read(pr.getChangeRequest(key), key, credential, signal),
      ]);
      verifyUrl(key, detail.url);
      if (!detail.headSha || !/^[0-9a-f]{40,64}$/i.test(detail.headSha)) throw new ForgeError("transport");
      const repository = key.repository.split("/");
      if (repository.length !== 2 || repository.some((part) => !part || part === "." || part === "..")) throw new ForgeError("bad_request");
      const prefix = `repos/${repository.map(encodeURIComponent).join("/")}/commits/${encodeURIComponent(detail.headSha)}/check-runs`;
      const checkRuns: Array<PullRequestActivity["checkRuns"][number]> = [];
      for (let page = 1; page <= 100; page++) {
        const response = await conditionalRead(key, credential, signal, `${prefix}?per_page=100&page=${page}`, "pullRequestWatchCheckRuns",
          (error) => {
            const tag = (error as { readonly _tag?: string })._tag;
            if (tag === "GitHubApiRateLimitError" || tag === "SourceControlRateLimitPausedError") return new ForgeError("rate_limited", error.retryAt);
            if (tag === "GitHubApiAuthenticationError" || tag === "GitHubNotSignedInError") return new ForgeError("unavailable");
            if (tag === "GitHubApiNotFoundError") return new ForgeError("not_found");
            return fixedFailure(error);
          });
        if (response.truncated || response.invalidUtf8) throw new ForgeError("transport");
        const rows = parseCheckRunPage(response.body);
        checkRuns.push(...rows);
        if (rows.length < 100) break;
        if (page === 100) throw new ForgeError("payload_too_large");
      }
      // As in v1 PullRequestWatchReactor.readRemarks, incomplete tails cannot move a watermark.
      const threadComments = pr.getReviewThreadComments;
      const raw = initialActivity.commentsTruncated && initialActivity.reviewThreadsTruncated === false
        ? await read(instance.raw.getPullRequestActivity(key), key, credential, signal, (error) => {
          const tag = (error as { readonly _tag?: string })._tag;
          if (tag === "GitHubApiRateLimitError" || tag === "SourceControlRateLimitPausedError") return new ForgeError("rate_limited", error.retryAt);
          if (tag === "GitHubApiAuthenticationError" || tag === "GitHubNotSignedInError") return new ForgeError("unavailable");
          if (tag === "GitHubApiNotFoundError") return new ForgeError("not_found");
          return fixedFailure(error);
        })
        : null;
      // Keep remarks observed by the second read too, in case activity changed between reads.
      const combined = raw === null ? initialActivity : { ...initialActivity, comments: [...initialActivity.comments, ...raw.comments] };
      const activity = threadComments ? await completeReviewThreadTails(combined,
        (threadId, cursor) => read(threadComments({ ...key, threadId, cursor }), key, credential, signal), raw !== null && !raw.truncated) : combined;
      return {
        comments: activity.comments.map((comment) => ({
          id: comment.id, kind: comment.kind, author: comment.author === null ? null : {
            login: comment.author.login, name: comment.author.name, avatarUrl: comment.author.avatarUrl,
            ...(comment.author.isBot === undefined ? {} : { isBot: comment.author.isBot }),
          }, body: comment.body,
          createdAt: comment.createdAt, editedAt: comment.editedAt ?? null,
          url: safeHttpUrl(comment.url), path: comment.path, reviewState: comment.reviewState,
        })),
        commentsTruncated: activity.commentsTruncated,
        reviewThreadsTruncated: activity.reviewThreadsTruncated ?? true,
        viewer,
        checkRuns,
      };
    },
  };
};

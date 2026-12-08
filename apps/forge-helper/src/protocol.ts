import type { PullRequestActor, PullRequestSummary, PullRequestListCursor, PullRequestListResult, PullRequestListState, PullRequestInvolvement } from "@goat2/contracts-rs";
import { AsyncLocalStorage } from "node:async_hooks";
import type { PullRequestActivity as Timeline, PullRequestDiffResult, PullRequestDiffFileContentsResult } from "@goat2/contracts-rs";
import type { DiffKey, ContentsKey, CheckLogKey } from "./pr-reads.ts";
import type { WorkflowRunsKey, WorkflowRunsResult } from "./pr-reads.ts";

export const PROTOCOL_VERSION = 1;
/** Maximum UTF-8 bytes in a JSONL frame, excluding the LF. */
export const MAX_FRAME_LENGTH = 1_048_576;
export const MAX_PENDING = 64;
export const MAX_WRITER_FRAMES = 64;
export const MAX_WRITER_BYTES = 64 * MAX_FRAME_LENGTH;

// Each server has its own fence. Async context associates every CLI read with the
// operation that caused it, including canceled work that is still settling.
interface CredentialScope {
  readonly fence: HelperCredentialFence;
  readonly values: Map<string, Set<string>>;
  readonly releases: Array<() => void>;
  active: boolean;
}
interface CliTokenRead {
  remember(value: string): void;
  release(): void;
}
const activeCredentialFence = new AsyncLocalStorage<CredentialScope>();
// Besides at most MAX_PENDING current host values, retain at most this many
// CLI value holds and reserved reads across the helper.
const MAX_CLI_LEASES = MAX_PENDING * 4;
export class HelperCredentialFence {
  private readonly inFlight = new Map<string, number>();
  private readonly cli = new Map<string, string>();
  private readonly cliReferences = new Map<string, Map<string, number>>();
  private readonly reservedHosts = new Map<string, number>();
  private cliLeases = 0;
  private closed = false;
  run<T>(operation: () => T, releases: Array<() => void>): T {
    const scope: CredentialScope = { fence: this, values: new Map(), releases, active: true };
    releases.push(() => { scope.active = false; scope.values.clear(); });
    return activeCredentialFence.run(scope, operation);
  }
  retain(value: string): () => void {
    if (!value) return () => {};
    this.inFlight.set(value, (this.inFlight.get(value) ?? 0) + 1);
    return () => {
      const count = this.inFlight.get(value);
      if (count === 1) this.inFlight.delete(value);
      else if (count !== undefined) this.inFlight.set(value, count - 1);
    };
  }
  private retainCliValue(host: string, value: string): () => void {
    let values = this.cliReferences.get(host);
    if (!values) { values = new Map(); this.cliReferences.set(host, values); }
    values.set(value, (values.get(value) ?? 0) + 1);
    const releaseValue = this.retain(value);
    return () => {
      releaseValue();
      const count = values.get(value);
      if (count === 1) values.delete(value);
      else if (count !== undefined) values.set(value, count - 1);
      if (values.size === 0 && this.cliReferences.get(host) === values) this.cliReferences.delete(host);
    };
  }
  // A glab-cli identity relies on a previously read token before its first reread.
  // Keep every still-known value for this host: older identities may overlap a rotation.
  retainCliForRequest(host: string): () => void {
    const values = new Set(this.cliReferences.get(host)?.keys());
    const current = this.cli.get(host);
    if (current !== undefined) values.add(current);
    if (this.cliLeases + values.size > MAX_CLI_LEASES) throw new ForgeError("busy");
    this.cliLeases += values.size;
    const releases = [...values].map((value) => this.retainCliValue(host, value));
    return () => { for (const release of releases) release(); this.cliLeases -= releases.length; };
  }
  reserveCliRead(scope: CredentialScope, host: string): CliTokenRead {
    if (this.closed || !scope.active) throw new ForgeError("unavailable");
    const reservedNewHosts = [...this.reservedHosts.keys()].filter((key) => !this.cli.has(key)).length;
    if (this.cliLeases >= MAX_CLI_LEASES ||
        (!this.cli.has(host) && !this.reservedHosts.has(host) && this.cli.size + reservedNewHosts >= MAX_PENDING)) {
      throw new ForgeError("busy");
    }
    // Reserve before spawning glab: a refused read must never produce an unfenced token.
    this.cliLeases++;
    this.reservedHosts.set(host, (this.reservedHosts.get(host) ?? 0) + 1);
    let pending = true;
    const releaseHost = () => {
      const count = this.reservedHosts.get(host);
      if (count === 1) this.reservedHosts.delete(host);
      else if (count !== undefined) this.reservedHosts.set(host, count - 1);
    };
    const release = () => {
      if (!pending) return;
      pending = false;
      this.cliLeases--;
      releaseHost();
    };
    return {
      remember: (value) => {
        if (!pending || this.closed) throw new ForgeError("unavailable");
        // The newest value remains fenced even after the reader settles. An older
        // value remains fenced separately while any operation still owns it.
        this.cli.set(host, value);
        const owned = scope.values.get(host);
        if (scope.active && !owned?.has(value)) {
          if (owned) owned.add(value);
          else scope.values.set(host, new Set([value]));
          const releaseValue = this.retainCliValue(host, value);
          scope.releases.push(() => { releaseValue(); this.cliLeases--; });
          pending = false;
          releaseHost();
        } else release();
      },
      release,
    };
  }
  contains(value: unknown): boolean {
    const secrets = [...this.inFlight.keys(), ...this.cli.values()];
    if (secrets.length === 0) return false;
    const stack: unknown[] = [value], seen = new Set<object>();
    while (stack.length > 0) {
      const current = stack.pop();
      if (typeof current === "string" && secrets.some((secret) => current.includes(secret))) return true;
      if (typeof current !== "object" || current === null || seen.has(current)) continue;
      seen.add(current);
      for (const [key, item] of Object.entries(current)) { stack.push(key, item); }
    }
    return false;
  }
  clear(): void { this.closed = true; this.inFlight.clear(); this.cli.clear(); this.cliReferences.clear(); this.reservedHosts.clear(); }
}

// When the adapter is used without a server (e.g. direct adapter tests), no fence is needed.
export function reserveGitLabCliTokenRead(host: string): CliTokenRead {
  const scope = activeCredentialFence.getStore();
  return scope ? scope.fence.reserveCliRead(scope, host) : { remember: () => {}, release: () => {} };
}
// Trusted injected drivers can report an already-synthetic read in server tests. The
// real glab adapter always reserves before starting its child process.
export function rememberGitLabCliToken(host: string, value: string): void {
  const read = reserveGitLabCliTokenRead(host);
  try { read.remember(value); } finally { read.release(); }
}

export interface PullRequestKey {
  readonly cwd: string;
  readonly host: string;
  readonly repository: string;
  readonly number: number;
}

export interface PullRequestListKey {
  readonly cwd: string;
  readonly host: string;
  readonly repository: string;
  readonly scopeId: string;
  readonly query?: string;
  readonly author?: string;
  readonly draft?: boolean;
  readonly review?: "approved" | "changes-requested" | "review-required" | "none";
  readonly checks?: "passing" | "failing" | "pending";
  readonly labels?: ReadonlyArray<string>;
  readonly state: PullRequestListState;
  readonly involvement: PullRequestInvolvement;
  readonly limit: number;
  readonly cursor?: PullRequestListCursor;
}

/** One admitted identity and its exact value. The value is non-enumerable at runtime. */
export interface CredentialSnapshot {
  readonly provider: string;
  readonly origin: string;
  readonly account: string | null;
  readonly sourceFingerprint: string;
  readonly credentialId?: string;
  readonly generation?: number;
  readonly secretKind?: "accessToken" | "apiToken";
  readonly source?: "glab-cli";
  readonly value: string;
}

export interface GitLabCliIdentity {
  readonly provider: "gitlab";
  readonly origin: string;
  readonly account: string;
  readonly sourceFingerprint: string;
}

export interface ForgeRequestContext {
  readonly credential?: CredentialSnapshot;
}

export interface ForgeProviderRequest extends ForgeRequestContext {
  readonly cwd?: string;
}

/** Adapted from v1 SourceControlProviderDiscoveryItem; null means not reported. */
export interface ForgeProviderStatus {
  readonly kind: string;
  readonly label: string;
  readonly executable?: string;
  readonly status: "available" | "missing";
  readonly version: string | null;
  readonly installHint: string;
  readonly detail: string | null;
  readonly tokenDiagnostics?: { readonly kind: "classic" | "fine-grained" | "github-app" | "unknown"; readonly missingScopes?: ReadonlyArray<"repo" | "read:org" | "workflow"> };
  readonly auth: {
    readonly status: "authenticated" | "unauthenticated" | "unknown";
    readonly account: string | null;
    readonly host: string | null;
    readonly detail: string | null;
    readonly accounts?: ReadonlyArray<{
      readonly host: string;
      readonly account: string;
      readonly active: boolean;
      readonly authenticated: boolean;
      readonly error?: string;
      readonly environmentVariable?: string;
    }>;
  };
}

export interface PullRequestCheck {
  readonly name: string;
  readonly status: "pending" | "action-required" | "success" | "failure" | "skipped" | "neutral" | "cancelled";
  readonly description: string | null;
  readonly url: string | null;
  readonly required?: boolean;
  readonly placeholder?: boolean;
}

export interface PullRequestDetail {
  readonly mergeQueue?: { readonly enabled: boolean; readonly autoMergeAllowed: boolean; readonly entryState: string | null };
  readonly summary: PullRequestSummary;
  readonly maintainerCanModify?: boolean;
  readonly canEditMaintainerEdits?: boolean;
  readonly mergeStateStatus?: string;
  readonly behindBy?: number;
  readonly closingIssues?: { readonly totalCount: number; readonly issues: ReadonlyArray<{ readonly number: number; readonly title: string; readonly state: "open" | "closed"; readonly url: string; readonly repository: string }> };
  readonly mergeQueueRemoval?: { readonly id: string; readonly removedAt: string; readonly reason: string | null };
  readonly body?: string;
  readonly headSha?: string;
  readonly reviewers?: ReadonlyArray<PullRequestActor>;
  readonly assignees?: ReadonlyArray<PullRequestActor>;
  readonly milestone?: { readonly current: { readonly number: number; readonly title: string; readonly description: string | null; readonly dueOn: string | null } | null };
  readonly checks?: ReadonlyArray<PullRequestCheck>;
  readonly mergeCapabilities?: {
    readonly merge: boolean;
    readonly squash: boolean;
    readonly rebase: boolean;
    readonly "fast-forward"?: boolean;
  };
  readonly requiredContexts?: ReadonlyArray<string>;
  readonly requiredPolicy?: { readonly state: "complete" | "incomplete" | "unknown"; readonly contexts: ReadonlyArray<{ readonly name: string; readonly appId: number | null }>; readonly checkApps: ReadonlyArray<{ readonly name: string; readonly url: string | null; readonly appId: number }> };
}

export interface PullRequestActivity {
  readonly comments: ReadonlyArray<{
    readonly id: string;
    readonly kind: "issue-comment" | "review-comment" | "review";
    readonly author: PullRequestActor | null;
    readonly body: string;
    readonly createdAt: string;
    readonly editedAt: string | null;
    readonly url: string | null;
    readonly path: string | null;
    readonly reviewState: string | null;
  }>;
  readonly commentsTruncated: boolean;
  readonly reviewThreadsTruncated: boolean;
  readonly viewer: string;
  readonly checkRuns: ReadonlyArray<{
    readonly id: string;
    readonly name: string;
    readonly author: string | null;
    readonly status: string;
    readonly conclusion: string | null;
    readonly startedAt: string | null;
    readonly completedAt: string | null;
    readonly url: string | null;
  }>;
}

export type PauseMechanism = "primary-quota-reserve" | "rate-limit-backoff" | `primary-${"core" | "graphql" | "search" | "code_search"}` | `reserve-${"core" | "graphql" | "search" | "code_search"}`;
export type RefusalReport = import("../../../packages/v1/source-control-github/src/server/GitHubRequestPolicy.ts").GitHubRefusal;
/** `quota.spend`: the admitted credential's GitHub spend in the previous and current clock hour. */
export interface SpendReport { readonly windows: ReadonlyArray<import("../../../packages/v1/source-control-github/src/server/GitHubRequestPolicy.ts").GitHubSpendWindow> }
export interface Pause { readonly mechanism: PauseMechanism; readonly until: number }
/** Value-free quota of one GitHub bucket for the admitted credential (host diagnostics). */
export interface QuotaReport { readonly resource: "core" | "graphql" | "search" | "code_search"; readonly limit: number; readonly remaining: number; readonly resetAtMs: number; readonly restored: boolean }
export const MAX_PAUSES = 64;

export type RepositoryKey = Omit<PullRequestKey, "number">;
export type RepositoryParent = { repository: string; parent: string | null };

export interface ForgeDriver {
  getIssue?(key: PullRequestKey, signal: AbortSignal, context: ForgeRequestContext): Promise<import("./drivers/github-issue.ts").IssueDetail>;
  getIssueComments?(key: PullRequestKey & { page: number }, signal: AbortSignal, context: ForgeRequestContext): Promise<import("./drivers/github-issue.ts").IssueCommentPage>;
  searchIssues?(key: import("./drivers/github-issue.ts").IssueSearchKey, signal: AbortSignal, context: ForgeRequestContext): Promise<import("./drivers/github-issue.ts").IssueSearchPage>;
  getRepositoryParent?(key: RepositoryKey, signal: AbortSignal, context: ForgeRequestContext): Promise<RepositoryParent>;
  getPullRequestViewedFiles?(key: PullRequestKey, signal: AbortSignal, context: ForgeRequestContext): Promise<import("./pr-reads.ts").ViewedFiles>;
  getCheckoutInfo?(key: PullRequestKey, signal: AbortSignal, context: ForgeRequestContext): Promise<import("./checkout-info.ts").CheckoutInfo>;
  writePullRequest?(method: import("./pr-writes.ts").WriteMethod, key: PullRequestKey, input: Record<string, unknown>, signal: AbortSignal, context: ForgeRequestContext): Promise<unknown>;
  getPullRequestCheckLog?(key: CheckLogKey, signal: AbortSignal, context: ForgeRequestContext): Promise<{ log: string | null; detail: string | null }>;
  getPullRequestWorkflowRuns?(key: WorkflowRunsKey, signal: AbortSignal, context: ForgeRequestContext): Promise<WorkflowRunsResult>;
  getPullRequestDeployments?(key: PullRequestKey, signal: AbortSignal, context: ForgeRequestContext): Promise<import("./pr-reads.ts").DeploymentResult>;
  getPullRequestTimeline?(key: PullRequestKey, signal: AbortSignal, context: ForgeRequestContext): Promise<Timeline>;
  getPullRequestDiff?(key: DiffKey, signal: AbortSignal, context: ForgeRequestContext): Promise<PullRequestDiffResult>;
  getPullRequestDiffFileContents?(key: ContentsKey, signal: AbortSignal, context: ForgeRequestContext): Promise<PullRequestDiffFileContentsResult>;
  pauseUpdates?(credential: CredentialSnapshot, signal: AbortSignal): Promise<ReadonlyArray<Pause>>;
  quotaReport?(credential: CredentialSnapshot, signal: AbortSignal): Promise<ReadonlyArray<QuotaReport>>;
  refusalReport?(credential: CredentialSnapshot, signal: AbortSignal): Promise<ReadonlyArray<RefusalReport>>;
  spendReport?(credential: CredentialSnapshot, signal: AbortSignal): Promise<SpendReport>;
  restorePauses?(credential: CredentialSnapshot, pauses: ReadonlyArray<Pause>, signal: AbortSignal): Promise<void>;
  resolveGitLabCliCredential?(input: { cwd: string; origin: string; account: string | null }, signal: AbortSignal): Promise<GitLabCliIdentity>;
  dispose?(): Promise<void>;
  // The context is per call, never captured in a driver or shared global state.
  getPullRequest(key: PullRequestKey, signal: AbortSignal, context: ForgeRequestContext): Promise<PullRequestSummary>;
  listPullRequests?(key: PullRequestListKey, signal: AbortSignal, context: ForgeRequestContext): Promise<PullRequestListResult>;
  searchPullRequests?(key: import("./search-request.ts").PullRequestSearchKey, signal: AbortSignal, context: ForgeRequestContext): Promise<import("@goat2/contracts-rs").PullRequestSearchResult>;
  // Optional for existing injected WP1 drivers; absent operations return unavailable.
  getPullRequestDetail?(key: PullRequestKey, signal: AbortSignal, context: ForgeRequestContext): Promise<PullRequestDetail>;
  getPullRequestActivity?(key: PullRequestKey, signal: AbortSignal, context: ForgeRequestContext): Promise<PullRequestActivity>;
  getProviderStatus?(context: ForgeProviderRequest, signal: AbortSignal): Promise<ReadonlyArray<ForgeProviderStatus>>;
}

export type ErrorCode = "bad_request" | "unavailable" | "not_found" | "transport" | "cancelled" | "busy" |
  "payload_too_large" | "origin_viewer_unavailable" | "rate_limited" | "unauthenticated" | "forbidden" | "checkout_unsupported" | "result_unknown" | "write_precondition";

const MESSAGES: Record<ErrorCode, string> = {
  bad_request: "Invalid request",
  unavailable: "Forge driver unavailable",
  unauthenticated: "Authentication required",
  forbidden: "Forge access forbidden",
  not_found: "Pull request not found",
  transport: "Forge request failed",
  cancelled: "Forge request cancelled",
  result_unknown: "The write may have been applied",
  write_precondition: "Pull request write precondition failed",
  busy: "Forge helper busy",
  rate_limited: "Forge rate limit reached",
  payload_too_large: "This GitLab list is too large to load at once; narrow it with filters",
  origin_viewer_unavailable: "Cursor Origin pull request lists are unavailable until the account can be verified.",
  checkout_unsupported: "This forge does not publish a supported pull request head ref for checkout.",
};

export class ForgeError extends Error {
  readonly code: ErrorCode;
  readonly retryAt?: number;
  readonly acceptedRuns?: number;
  constructor(code: ErrorCode, retryAt?: number, acceptedRuns?: number) {
    super(MESSAGES[code]);
    this.name = "ForgeError";
    this.code = code;
    if (code === "rate_limited" && typeof retryAt === "number" && Number.isSafeInteger(retryAt) && retryAt > 0) this.retryAt = retryAt;
    if (code === "result_unknown" && typeof acceptedRuns === "number" && Number.isSafeInteger(acceptedRuns) && acceptedRuns >= 0 && acceptedRuns <= 50) this.acceptedRuns = acceptedRuns;
  }
}

export function errorFrame(code: ErrorCode, retryAt?: number, acceptedRuns?: number): { code: ErrorCode; message: string; retryAt?: number; acceptedRuns?: number } {
  return { code, message: MESSAGES[code], ...(code === "rate_limited" && typeof retryAt === "number" && Number.isSafeInteger(retryAt) && retryAt > 0 ? { retryAt } : {}), ...(code === "result_unknown" && typeof acceptedRuns === "number" && Number.isSafeInteger(acceptedRuns) && acceptedRuns >= 0 && acceptedRuns <= 50 ? { acceptedRuns } : {}) };
}

export function isObject(value: unknown): value is Record<string, unknown> {
  return typeof value === "object" && value !== null && !Array.isArray(value);
}

export function hasOnlyKeys(value: Record<string, unknown>, keys: readonly string[]): boolean {
  return Object.keys(value).every((key) => keys.includes(key));
}

export function isId(value: unknown): value is number {
  return typeof value === "number" && Number.isSafeInteger(value) && value >= 0;
}

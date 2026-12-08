import type { PullRequestSummary } from "@goat2/contracts-rs";

import type {
  CredentialSnapshot, ForgeProviderStatus, PullRequestActivity, PullRequestDetail, PullRequestKey, PullRequestListKey, Pause,
} from "../protocol.ts";
import type { PullRequestListResult } from "@goat2/contracts-rs";
import type { ProviderRuntime } from "./runtime.ts";
import type { DiffKey, ContentsKey, CheckLogKey } from "../pr-reads.ts";
import type { WorkflowRunsKey, WorkflowRunsResult } from "../pr-reads.ts";
import type { PullRequestActivity as Timeline, PullRequestDiffResult, PullRequestDiffFileContentsResult } from "@goat2/contracts-rs";
import type { CheckoutInfo } from "../checkout-info.ts";

export interface ProviderStatusRequest {
  readonly cwd?: string;
  readonly credential?: CredentialSnapshot;
}

/**
 * One pinned v1 provider behind the helper's private wire. Every read receives the admitted
 * snapshot for that call and must use exactly that value: no ambient environment token, CLI
 * account or provider-local credential cache may replace it, and a 401 never retries with
 * another credential. Failures throw ForgeError with a fixed code; anything else becomes
 * "transport" with no provider text. A provider that has not passed its activation proof
 * throws ForgeError("unavailable") from every read.
 */
export interface ProviderAdapter {
  getIssue?(key: PullRequestKey, credential: CredentialSnapshot, signal: AbortSignal): Promise<import("./github-issue.ts").IssueDetail>;
  getIssueComments?(key: PullRequestKey & { page: number }, credential: CredentialSnapshot, signal: AbortSignal): Promise<import("./github-issue.ts").IssueCommentPage>;
  searchIssues?(key: import("./github-issue.ts").IssueSearchKey, credential: CredentialSnapshot, signal: AbortSignal): Promise<import("./github-issue.ts").IssueSearchPage>;
  getRepositoryParent?(key: import("../protocol.ts").RepositoryKey, credential: CredentialSnapshot, signal: AbortSignal): Promise<import("../protocol.ts").RepositoryParent>;
  getPullRequestViewedFiles?(key: PullRequestKey, credential: CredentialSnapshot, signal: AbortSignal): Promise<import("../pr-reads.ts").ViewedFiles>;
  getCheckoutInfo?(key: PullRequestKey, credential: CredentialSnapshot, signal: AbortSignal): Promise<CheckoutInfo>;
  writePullRequest?(method: import("../pr-writes.ts").WriteMethod, key: PullRequestKey, input: Record<string, unknown>, credential: CredentialSnapshot, signal: AbortSignal): Promise<unknown>;
  getPullRequestCheckLog?(key: CheckLogKey, credential: CredentialSnapshot, signal: AbortSignal): Promise<{ log: string | null; detail: string | null }>;
  getPullRequestWorkflowRuns?(key: WorkflowRunsKey, credential: CredentialSnapshot, signal: AbortSignal): Promise<WorkflowRunsResult>;
  getPullRequestDeployments?(key: PullRequestKey, credential: CredentialSnapshot, signal: AbortSignal): Promise<import("../pr-reads.ts").DeploymentResult>;
  getPullRequestTimeline?(key: PullRequestKey, credential: CredentialSnapshot, signal: AbortSignal): Promise<Timeline>;
  getPullRequestDiff?(key: DiffKey, credential: CredentialSnapshot, signal: AbortSignal): Promise<PullRequestDiffResult>;
  getPullRequestDiffFileContents?(key: ContentsKey, credential: CredentialSnapshot, signal: AbortSignal): Promise<PullRequestDiffFileContentsResult>;
  /** v1 SourceControlProviderKind, for example "github". */
  readonly kind: string;
  pauseUpdates?(credential: CredentialSnapshot, signal: AbortSignal): Promise<ReadonlyArray<Pause>>;
  refusalReport?(credential: CredentialSnapshot, signal: AbortSignal): Promise<ReadonlyArray<import("../protocol.ts").RefusalReport>>;
  quotaReport?(credential: CredentialSnapshot, signal: AbortSignal): Promise<ReadonlyArray<import("../protocol.ts").QuotaReport>>;
  spendReport?(credential: CredentialSnapshot, signal: AbortSignal): Promise<import("../protocol.ts").SpendReport>;
  restorePauses?(credential: CredentialSnapshot, pauses: ReadonlyArray<Pause>, signal: AbortSignal): Promise<void>;
  status(request: ProviderStatusRequest, signal: AbortSignal): Promise<ForgeProviderStatus>;
  getPullRequest(key: PullRequestKey, credential: CredentialSnapshot, signal: AbortSignal): Promise<PullRequestSummary>;
  listPullRequests?(key: PullRequestListKey, credential: CredentialSnapshot, signal: AbortSignal): Promise<PullRequestListResult>;
  searchPullRequests?(key: import("../search-request.ts").PullRequestSearchKey, credential: CredentialSnapshot, signal: AbortSignal): Promise<import("@goat2/contracts-rs").PullRequestSearchResult>;
  getPullRequestDetail(key: PullRequestKey, credential: CredentialSnapshot, signal: AbortSignal): Promise<PullRequestDetail>;
  getPullRequestActivity?(key: PullRequestKey, credential: CredentialSnapshot, signal: AbortSignal): Promise<PullRequestActivity>;
}

/** Called once per helper generation; build the v1 driver through runtime.build. */
export type ProviderAdapterFactory = (runtime: ProviderRuntime, generation?: AbortSignal) => Promise<ProviderAdapter>;

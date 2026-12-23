// The v1 contract fields (ThreadPullRequestKey, ThreadPullRequestLink) these helpers read; the v1 shim
// (packages/shared/src/composerPullRequestMatches.ts) checks the contract types still fit them.
export interface PullRequestKeyFields {
  readonly host: string;
  readonly repository: string;
  readonly number: number;
}

export interface ComposerPullRequestLinkFields extends PullRequestKeyFields {
  readonly url: string;
  readonly source: string;
  readonly linkedAt: string;
  readonly snapshot: {
    readonly title: string;
    readonly headBranch: string;
    readonly baseBranch: string;
    readonly state: string;
    readonly isDraft: boolean;
    readonly updatedAt: string | null;
  } | null;
}

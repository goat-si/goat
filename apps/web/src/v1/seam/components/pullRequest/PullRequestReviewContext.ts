import { createContext } from "react";
import type { PullRequestDiffRevision, PullRequestReviewCommentDraft, PullRequestReviewVerdict } from "@goat2/contracts-rs";
import type { PendingReviewComment, WorkingReviewDraft } from "../../../components/pullRequest/pullRequestReviewStore";

export type PullRequestReviewControls = {
  readonly revision: PullRequestDiffRevision | null;
  readonly canInline: boolean;
  readonly canRange: boolean;
  readonly pending: boolean;
  readonly blocked: boolean;
  readonly verdicts: ReadonlyArray<PullRequestReviewVerdict>;
  readonly comments: ReadonlyArray<PendingReviewComment>;
  readonly stale: ReadonlyArray<PendingReviewComment>;
  readonly working: WorkingReviewDraft | null;
  readonly staleWorking: ReadonlyArray<WorkingReviewDraft>;
  readonly staleSummaries: ReadonlyArray<{ revision: PullRequestDiffRevision; body: string }>;
  readonly draftsAllowed: boolean;
  readonly summary: string;
  readonly requestChangesSummaryRequired: boolean;
  readonly error: string | null;
  readonly add: (draft: PullRequestReviewCommentDraft) => void;
  readonly edit: (draft: PendingReviewComment, body: string) => void;
  readonly remove: (draft: PendingReviewComment) => void;
  readonly setSummary: (body: string) => void;
  readonly setWorking: (revision: PullRequestDiffRevision, draft: WorkingReviewDraft | null) => void;
  readonly discardSummary: (revision: PullRequestDiffRevision) => void;
  readonly submit: (verdict: PullRequestReviewVerdict) => Promise<boolean>;
};
export const PullRequestReviewContext = createContext<PullRequestReviewControls | null>(null);

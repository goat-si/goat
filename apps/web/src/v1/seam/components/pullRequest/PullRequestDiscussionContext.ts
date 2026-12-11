import { createContext } from "react";
import type { PullRequestComment, PullRequestReactionContent } from "@goat2/contracts";

export type PullRequestDiscussionControls = {
  pending: boolean;
  blocked: boolean;
  canEdit: (comment: PullRequestComment) => boolean;
  canDelete: (comment: PullRequestComment) => boolean;
  canDismissReview: boolean;
  canReact: (comment: PullRequestComment | null) => boolean;
  canReply: boolean;
  canResolve: (canResolve: boolean | undefined) => boolean;
  draft: (key: string, fallback: string) => string;
  setDraft: (key: string, value: string | null) => void;
  onAddToChat?: ((comment: PullRequestComment, replies: ReadonlyArray<PullRequestComment>) => void) | undefined;
  edit: (comment: PullRequestComment, body: string) => Promise<boolean>;
  deleteComment: (comment: PullRequestComment) => Promise<boolean>;
  dismissReview: (id: string, reason: string) => Promise<boolean>;
  react: (subjectId: string | undefined, content: PullRequestReactionContent, reacted: boolean) => Promise<boolean>;
  reply: (threadId: string, body: string) => Promise<boolean>;
  resolve: (threadId: string, resolved: boolean) => Promise<boolean>;
};
export const PullRequestDiscussionContext = createContext<PullRequestDiscussionControls | null>(null);

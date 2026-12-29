// Legacy asset URLs may omit the thread ID or workspace root.
// Resolve them and conversation links against the current timeline's thread and subagents.
import { createContext, useContext } from "react";
import type { ThreadBranchProjection } from "@goat2/client";
import type { OrchestrationV2ProjectedTurnItem, QuotedMessageView } from "@goat2/contracts";
import type { ConversationSubagentCandidate } from "./conversationLinks.ts";
import type { RewindBranchDialogRequest } from "./branchActions.ts";

export interface RewindEditParams {
  readonly newText: string;
  readonly restoreCheckpointTurn?: number | undefined;
  readonly expectedPlanHash?: string | undefined;
}

/** What a rewind or file restore answered: a plan the working tree no longer matches says `stale` and is previewed again. */
export type RewindEditOutcome = { readonly stale?: boolean; readonly sent?: boolean } | void;

export interface TimelineBranchContextValue {
  readonly branches: ThreadBranchProjection;
  readonly switching: boolean;
  /** Maps a projected row `runId` (which may be fork-qualified) back to a current-thread raw runId, or null if inherited. */
  readonly resolveLocalRunId: (projectedRunId: string) => string | null;
  readonly onSwitchBranch: (targetRunId: string) => void;
  readonly onOpenRewind: (target: { readonly runId: string; readonly messageId: string; readonly messageText: string; readonly legacyQuote?: QuotedMessageView | undefined; readonly inputId?: string | undefined }) => void;
  readonly editing: RewindBranchDialogRequest | null;
  readonly editBusy: boolean;
  readonly onCancelEdit: () => void;
  /** Rewinds to the edited message and sends the new text, restoring files to the previewed plan when asked. */
  readonly onConfirmEdit: (params: RewindEditParams) => Promise<RewindEditOutcome>;
  /** Restores files to the edited message's checkpoint and keeps the conversation; without a plan hash it asks first. */
  readonly onRestoreFilesOnly: (planHash?: string) => Promise<RewindEditOutcome>;
}

export interface TimelineMessageForkContextValue {
  /** User message ids (and item ids) with a visible run before them to fork from. */
  readonly forkable: ReadonlySet<string>;
  readonly busy: boolean;
  /** Forks the conversation before the message into a new thread whose draft is the message's prompt. */
  readonly onFork: (messageId: string, anchor: { readonly x: number; readonly y: number }) => void;
}

export interface TimelineConversationLinkContextValue {
  readonly subagents: ReadonlyArray<ConversationSubagentCandidate>;
  readonly onOpenThread: (threadId: string) => void;
  readonly onOpenAgentsPanel?: ((selectedAgentKey?: string) => void) | undefined;
}

export const TimelineThreadContext = createContext<string | null>(null);
export const TimelineWorkspaceContext = createContext<string | null>(null);
export const TimelineConversationLinkContext = createContext<TimelineConversationLinkContextValue | null>(null);
/** Map from projected `sourceItemId` to its decoded turn item (for `useV2ItemSupport` checkpoint/item lookup). */
export const TimelineProjectedItemsContext = createContext<ReadonlyMap<string, OrchestrationV2ProjectedTurnItem> | null>(null);
export const TimelineIsGitRepoContext = createContext<boolean | null>(null);
export const TimelineCheckpointPendingContext = createContext<"hidden" | "checking" | "error" | null>(null);
/** In-thread conversation rewind & branch switching (< 1/2 >); null when unavailable or remote. */
export const TimelineBranchContext = createContext<TimelineBranchContextValue | null>(null);
/** Fork from a user message; null where the timeline cannot fork (guest, bot, stopped). */
export const TimelineMessageForkContext = createContext<TimelineMessageForkContextValue | null>(null);
/** Bot chat omits turn recall details but keeps the Memory card in the bot's Library. */
export const TurnMemoryHiddenContext = createContext(false);

export function useTimelineThreadId(): string | null {
  return useContext(TimelineThreadContext);
}

export function useTimelineWorkspaceRoot(): string | null {
  return useContext(TimelineWorkspaceContext);
}

export function useTimelineConversationLink(): TimelineConversationLinkContextValue | null {
  return useContext(TimelineConversationLinkContext);
}

export function useTimelineProjectedItems(): ReadonlyMap<string, OrchestrationV2ProjectedTurnItem> | null {
  return useContext(TimelineProjectedItemsContext);
}

export function useTimelineIsGitRepo(): boolean | null {
  return useContext(TimelineIsGitRepoContext);
}

export function useTimelineBranch(): TimelineBranchContextValue | null {
  return useContext(TimelineBranchContext);
}

// GOAT 2 seam (P3-R / Wave 2C / G25-5): timeline thread, workspace, and conversation-link context.
// v1's asset URLs name an attachment or workspace file without always carrying the thread id or workspace root;
// V1ThreadTimeline provides them here so asset URL seams, diff/file seams, and MarkdownThreadLink's
// `conversation://<uuid>` resolver can resolve targets against the current thread's cards and subagents.
import { createContext, useContext } from "react";
import type { ThreadBranchProjection } from "@goat2/client";
import type { OrchestrationV2ProjectedTurnItem } from "@goat2/contracts";
import type { ConversationSubagentCandidate } from "./conversationLinks.ts";

export interface TimelineBranchContextValue {
  readonly branches: ThreadBranchProjection;
  readonly switching: boolean;
  /** Maps a projected row `runId` (which may be fork-qualified) back to a current-thread raw runId, or null if inherited. */
  readonly resolveLocalRunId: (projectedRunId: string) => string | null;
  readonly onSwitchBranch: (targetRunId: string) => void;
  readonly onOpenRewind: (target: { readonly runId: string; readonly messageText: string }) => void;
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
/** Non-git workspaces hide checkpoint rollback and offer "Copy to composer" on user messages. */
export const TimelineCopyToComposerContext = createContext<((text: string) => void) | null>(null);
/** Optional known git-repository status for the active timeline workspace. */
export const TimelineIsGitRepoContext = createContext<boolean | null>(null);
export const TimelineCheckpointPendingContext = createContext<"hidden" | "checking" | "error" | null>(null);
/** In-thread conversation rewind & branch switching (< 1/2 >); null when unavailable or remote. */
export const TimelineBranchContext = createContext<TimelineBranchContextValue | null>(null);
/**
 * True where the timeline shows no turn memory: the bot chat (V1ThreadTimeline variant "bot", owner 2026-12-06: the
 * "Recalled N memories" bar is not shown in the web bot chat; the bot's Library keeps its Memory card). Coding threads
 * leave it false. Read by TurnMemoryDetails.tsx.
 */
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

export function useTimelineCopyToComposer(): ((text: string) => void) | null {
  return useContext(TimelineCopyToComposerContext);
}

export function useTimelineIsGitRepo(): boolean | null {
  return useContext(TimelineIsGitRepoContext);
}

export function useTimelineBranch(): TimelineBranchContextValue | null {
  return useContext(TimelineBranchContext);
}

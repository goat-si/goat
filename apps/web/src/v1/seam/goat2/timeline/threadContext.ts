// GOAT 2 seam (P3-R / Wave 2C / G25-5): timeline thread, workspace, and conversation-link context.
// v1's asset URLs name an attachment or workspace file without always carrying the thread id or workspace root;
// V1ThreadTimeline provides them here so asset URL seams, diff/file seams, and MarkdownThreadLink's
// `conversation://<uuid>` resolver can resolve targets against the current thread's cards and subagents.
import { createContext, useContext } from "react";
import type { OrchestrationV2ProjectedTurnItem } from "@goat/contracts";
import type { ConversationSubagentCandidate } from "./conversationLinks.ts";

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

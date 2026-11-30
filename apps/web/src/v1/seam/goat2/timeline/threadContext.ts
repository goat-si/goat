// GOAT 2 seam (P3-R / Wave 2C): timeline thread and workspace context. v1's asset URLs name an attachment or workspace
// file without always carrying the thread id or workspace root; V1ThreadTimeline provides both here so asset URL seams
// (assets/longLivedAssetUrls.ts, assets/assetUrls.ts, ChatMarkdownMedia.tsx) and diff/file seams can resolve them.
import { createContext, useContext } from "react";

export const TimelineThreadContext = createContext<string | null>(null);
export const TimelineWorkspaceContext = createContext<string | null>(null);

export function useTimelineThreadId(): string | null {
  return useContext(TimelineThreadContext);
}

export function useTimelineWorkspaceRoot(): string | null {
  return useContext(TimelineWorkspaceContext);
}

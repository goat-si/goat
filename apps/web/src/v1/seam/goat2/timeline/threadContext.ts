// GOAT 2 seam (P3-R): the thread a timeline row belongs to. v1's asset URLs name an attachment only (its server knew
// the thread from the attachment); GOAT 2's create_asset_url needs the thread, so V1ThreadTimeline provides it here and
// the asset URL seams (seam assets/longLivedAssetUrls.ts, assets/assetUrls.ts useAssetUrlRefresh) read it.
import { createContext, useContext } from "react";

export const TimelineThreadContext = createContext<string | null>(null);

export function useTimelineThreadId(): string | null {
  return useContext(TimelineThreadContext);
}

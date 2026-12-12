import type { PreviewCard } from "./PreviewSessionStack.tsx";

/** The tab id host live-view/frame methods must address for a browser card: host lookup is exact, so a desktop-owned tab needs its scoped runtime id rather than the bare UI id. */
export function browserLiveTabId(card: Pick<PreviewCard, "tabId" | "runtimeTabId">): string | undefined {
  return card.runtimeTabId ?? card.tabId;
}

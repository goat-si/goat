import { useState } from "react";
import type { HostClient } from "../host/client.ts";
import { browserLiveTabId } from "./browserLiveTabId.ts";
import { useLiveViewControl } from "./livePictureSource.ts";
import type { PreviewCard } from "./PreviewSessionStack.tsx";
import { runtimeTabIdForCard } from "./surfaceStopControls.ts";

/** What the host's live-view control calls name for an app or a browser tab. */
export function liveTargetOf(card: PreviewCard | null) {
  if (!card?.threadId || (card.kind !== "desktop" && card.kind !== "browser")) return null;
  const tabId = card.kind === "browser" ? browserLiveTabId(card) : undefined;
  return {
    threadId: card.threadId,
    surface: card.kind,
    ...(tabId ? { tabId } : {}),
    ...(card.machine ? { machine: card.machine } : {}),
  };
}

/**
 * Keeps the card of the browser tab this stage took control of for as long as the host reports that control. The host
 * ends it only when the person gives it back, while the card of an ended call goes away, or comes back under another id.
 */
export function useStageLease(client: HostClient | null) {
  const [taken, keepTakenCard] = useState<PreviewCard | null>(null);
  const held = useLiveViewControl(client, liveTargetOf(taken))?.controller === "you" ? taken : null;
  const withTakenCard = (cards: PreviewCard[]): PreviewCard[] => {
    if (!held) return cards;
    const tab = runtimeTabIdForCard(held);
    const index = cards.findIndex((card) => card.id === held.id || (card.kind === "browser" && tab !== null && runtimeTabIdForCard(card) === tab));
    const current = cards[index];
    if (!current) return [...cards, { ...held, status: "stopped" }];
    // The host knows the control by the tab id it was taken with.
    const { tabId: _tabId, runtimeTabId: _runtimeTabId, ...rest } = current;
    const { id, tabId, runtimeTabId } = held;
    return cards.with(index, { ...rest, id, ...(tabId ? { tabId } : {}), ...(runtimeTabId ? { runtimeTabId } : {}) });
  };
  return { keepTakenCard, withTakenCard };
}

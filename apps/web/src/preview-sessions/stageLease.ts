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
 * Keeps the card of the browser tab this stage took control of for as long as the host reports that control. The card of
 * an ended call stops, goes away, or comes back under another id. The picture must not notice: the host drops the control
 * when the picture's stream ends, and the picture takes no input for a stopped card.
 */
export function useStageLease(client: HostClient | null) {
  const [taken, keepTakenCard] = useState<PreviewCard | null>(null);
  const control = useLiveViewControl(client, liveTargetOf(taken));
  const held = control?.controller === "you" ? taken : null;
  const withTakenCard = (cards: PreviewCard[]): PreviewCard[] => {
    if (!held) return cards;
    const tab = runtimeTabIdForCard(control?.tabId ? { tabId: control.tabId, ...held } : held);
    const index = cards.findIndex((card) => card.id === held.id || (card.kind === "browser" && tab !== null && runtimeTabIdForCard(card) === tab));
    const current = cards[index];
    if (!current) return [...cards, { ...held, status: "paused" }];
    // The host knows the control by the tab id it was taken with.
    return cards.with(index, { ...held, target: current.target, status: current.status === "stopped" ? "paused" : current.status });
  };
  const pictureCard = (card: PreviewCard): PreviewCard => (card.id === held?.id ? held : card);
  return { keepTakenCard, withTakenCard, pictureCard };
}

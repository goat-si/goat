// Include active Slack replies alongside workers and use machine-scoped keys to open the right remote thread.
import { workerThreads } from "../host/cardSelectors.ts";
import { useHostSelector } from "../host/HostProvider.tsx";
import { threadKey } from "../host/threadIdentity.ts";
import type { ThreadCard } from "../host/wire.ts";
import { useLocalNodeId } from "../fleet/fleetSnapshot.ts";
import { isSlackConversation } from "./botActivity.ts";

export interface BotActiveWorkItem {
  /** The worker's store key (what onOpenTask takes), never the bare card id. */
  readonly key: string;
  /** The worker's title; empty when the card has none (the pill says "Untitled task"). */
  readonly title: string;
  readonly slack: boolean;
}

const EMPTY: readonly BotActiveWorkItem[] = [];

export function botActiveWorkItems(workers: readonly ThreadCard[]): readonly BotActiveWorkItem[] {
  const out: BotActiveWorkItem[] = [];
  for (const card of workers) {
    if (card.status !== "running" || card.archivedAt || card.fenced) continue;
    out.push({ key: threadKey(card.id, card.machine), title: card.title.trim(), slack: isSlackConversation(card) });
  }
  return out.length === 0 ? EMPTY : out;
}

function sameItems(a: readonly BotActiveWorkItem[], b: readonly BotActiveWorkItem[]): boolean {
  if (a === b) return true;
  if (a.length !== b.length) return false;
  return a.every((item, i) => item.key === b[i]?.key && item.title === b[i]?.title && item.slack === b[i]?.slack);
}

/** The bot's running workers; re-renders only when that list (keys or titles) changes. */
export function useBotActiveWork(botThreadKey: string | null): readonly BotActiveWorkItem[] {
  const localNodeId = useLocalNodeId(botThreadKey !== null);
  return useHostSelector((s) => (botThreadKey === null ? EMPTY : botActiveWorkItems(workerThreads(s.state, botThreadKey, localNodeId))), sameItems);
}


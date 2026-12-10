// Active Work (Bot Chat): the workers the bot started that are running now, as the bot's Tasks list orders them
// (workerThreads: running newest first), keyed by store key (threadKey, machine-scoped for a remote worker) so one tap
// opens that worker in the right panel. A Slack conversation the bot is answering counts too, marked as Slack, so the pill
// shows all the bot's background work in one place. From the cards alone: no new data and no timers.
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
  /** A Slack conversation the bot is answering (the pill marks it with Slack's logo). */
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


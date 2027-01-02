import { isKnownTurnItem } from "@goat2/contracts-rs";
import type { LogLine, ThreadCard } from "@goat2/contracts-rs";
import { isBotNoReplyPlaceholder, visibleBotCard } from "./botNotifyDedup.ts";
import { collectAcceptedClientRequestIds } from "./outbox.ts";
import type { CacheSnapshot } from "./clientSharedTypes.ts";
import { emptyState, emptyThread, type HostState } from "./hostStore.ts";
import { threadKey } from "./threadIdentity.ts";

/** Recover only stale bot previews from the same cache entry, before any network frames arrive. */
function cachedBotCard(card: ThreadCard, lines?: readonly LogLine[]): ThreadCard {
  const shown = visibleBotCard(card);
  if (shown === card || !lines) return shown;
  for (let i = lines.length - 1; i >= 0; i--) {
    const line = lines[i];
    if (!line) continue;
    let text: string;
    if (line.type === "user.notified" && (line.kind === "result" || line.kind === "ack")) {
      text = line.text;
    } else if (line.type === "item.completed" && isKnownTurnItem(line.item) && line.item.type === "assistant_message" &&
      !line.item.streaming && line.item.phase !== "commentary" && line.item.phase !== "partial_answer") {
      text = line.item.text;
    } else continue;
    if (text.trim() && !isBotNoReplyPlaceholder(text)) {
      return { ...shown, latestAnswerExcerpt: text, lastActivityAt: line.at };
    }
  }
  return shown;
}

export interface HydratedCache {
  readonly state: HostState;
  /** Every client request id the cached lines show accepted (dropped threads too): the outbox forgets those. */
  readonly acceptedIds: ReadonlySet<string>;
  /** The kept cached threads, oldest card time first: they are closed threads until a view shows them. */
  readonly closedThreads: string[];
}

/**
 * A remote card cached under its bare id (a cache written before machine-scoped keys) is re-keyed, so it can never stand
 * in for a local thread with the same id. Each cached transcript becomes a thread view whose cursor is its card's epoch
 * and last line; only the `kept` newest by card time stay.
 */
export function hydrateCachedState(cached: CacheSnapshot | null, kept: number): HydratedCache {
  const state = emptyState();
  const acceptedIds = new Set<string>();
  if (!cached) return { state, acceptedIds, closedThreads: [] };
  state.cards = Object.fromEntries(Object.entries(cached.cards).map(([key, card]) => [card.machine && key === card.id ? threadKey(card.id, card.machine) : key, cachedBotCard(card, cached.lines?.[key])]));
  state.bots = cached.bots;
  if (cached.cardCursor !== undefined) state.cardCursor = cached.cardCursor;
  if (cached.cardEventLogId !== undefined) state.cardEventLogId = cached.cardEventLogId;
  for (const [threadId, lines] of Object.entries(cached.lines ?? {})) {
    const card = cached.cards[threadId];
    const last = lines.at(-1);
    const replayRule = cached.replayRules?.[threadId];
    const foldedTurns = cached.foldedTurns?.[threadId];
    const eventLogId = cached.threadEventLogIds?.[threadId];
    for (const id of collectAcceptedClientRequestIds(lines)) acceptedIds.add(id);
    state.threads[threadId] = { ...emptyThread(threadId, null), lines, hasOlder: (lines[0]?.seq ?? 1) > 1,
      cursor: card && last ? { epoch: card.epoch, seq: last.seq } : null,
      ...(eventLogId ? { eventLogId } : {}),
      ...(replayRule === undefined ? {} : { replayRule }),
      ...(foldedTurns && foldedTurns.length > 0 ? { foldedTurns } : {}) };
  }
  const byAge = Object.keys(state.threads).sort((a, b) => (cached.cards[a]?.updatedAt ?? "").localeCompare(cached.cards[b]?.updatedAt ?? ""));
  for (const id of byAge.slice(0, Math.max(0, byAge.length - kept))) delete state.threads[id];
  return { state, acceptedIds, closedThreads: byAge.slice(-kept) };
}


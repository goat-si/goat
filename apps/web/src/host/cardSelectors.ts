// WeakMap-indexed selectors over HostState.cards / bots (keeps repeated reads O(1) at 30-machine / 1,000+ thread scale).
import type { BotProfile, ThreadCard } from "./wire.ts";
import type { HostState } from "./store.ts";
import { cardRevision } from "./cardRevisions.ts";
import { collectKnownRemoteNodeIds, resolveLauncherOwnerKey, threadKey } from "./threadIdentity.ts";

/** The thread's workspace preparation failed: no run exists and waiting input starts none until retry. */
export const preparationFailed = (card: Pick<ThreadCard, "workspace"> | null | undefined): boolean => card?.workspace?.preparation === "failed";

/** The summary only host actor.rs start_failed_hold writes (pinned by failedMarks.test.tsx against the Rust source). */
export const FAILED_START_SUMMARY = "The engine could not start. Retry or drop?";

/**
 * A run whose engine could not start (host actor.rs start_failed_hold): the host opens a resend hold next to that run's
 * failed run.finished, so the card says needs_you. It is a failed run (GOAT 1 marks it failed, threadListPriority.ts:35-63),
 * never a question: the sidebar, Lineage and the needs-you count read it as failed, while the thread keeps its Retry /
 * Drop banner. An unconfirmed send (resend after an unknown outcome, O-2) or any other open ask stays a needs-you item.
 * Only the summary tells the two apart on a card: an unconfirmed steer's resend can sit next to a run that later failed.
 */
export function isFailedStartHold(
  card: {
    readonly needsYou?: { readonly kind: string; readonly summary?: string } | null | undefined;
    readonly latestRunOutcome?: string | null | undefined;
    readonly activeRunId?: string | null | undefined;
    readonly openAsks?: number | null | undefined;
    readonly openResends?: number | null | undefined;
  } | null | undefined,
): boolean {
  return (
    card?.needsYou?.kind === "resend" &&
    card.needsYou.summary === FAILED_START_SUMMARY &&
    card.latestRunOutcome === "failed" &&
    !card.activeRunId &&
    (card.openAsks ?? 0) === 0 &&
    (card.openResends ?? 1) <= 1
  );
}

export type BotTaskBucket = "needs_you" | "failed" | "running" | "done";

const BOT_TASK_BUCKET_RANK: Readonly<Record<BotTaskBucket, number>> = {
  needs_you: 0,
  failed: 1,
  running: 2,
  done: 3,
};

/** Classify a worker card into its Bot Home Tasks priority bucket. */
export function botTaskBucket(card: Pick<ThreadCard, "status" | "workspace"> & Partial<Pick<ThreadCard, "needsYou" | "latestRunOutcome" | "activeRunId" | "openAsks" | "openResends">>): BotTaskBucket {
  if (isFailedStartHold(card)) return "failed";
  if (card.status === "needs_you") return "needs_you";
  if (card.status === "failed" || preparationFailed(card)) return "failed";
  if (card.status === "running" || card.status === "queued") return "running";
  return "done";
}

/** Sort comparator for Bot Home Tasks: needs_you -> failed -> running -> done, newest first within each group. */
export function compareBotTasks(a: ThreadCard, b: ThreadCard): number {
  const rankDiff = BOT_TASK_BUCKET_RANK[botTaskBucket(a)] - BOT_TASK_BUCKET_RANK[botTaskBucket(b)];
  if (rankDiff !== 0) return rankDiff;
  const timeDiff = b.updatedAt.localeCompare(a.updatedAt);
  if (timeDiff !== 0) return timeDiff;
  return a.id.localeCompare(b.id);
}

/** Return a new flat array of worker cards sorted by Bot Home Tasks priority. */
export function sortBotTasks(cards: ReadonlyArray<ThreadCard>): ThreadCard[] {
  if (cards.length <= 1) return [...cards];
  return [...cards].sort(compareBotTasks);
}

export type BotState = "needs-you" | "working" | "idle";
export interface BotRowData {
  botId: string;
  threadId: string | null;
  name: string;
  purpose: string;
  face: BotProfile["face"] | null;
  role: "main" | "member";
  state: BotState;
  line: string;
  updatedAt: string | null;
  card: ThreadCard | null;
}

interface CardIndex {
  readonly workersByParent: Map<string, ThreadCard[]>;
  readonly sortedWorkersByParent: Map<string, ThreadCard[]>;
}

interface BotIndex {
  readonly cardsByBot: Map<string, ThreadCard>;
  readonly botKeys: Set<string>;
  readonly rows: WeakMap<Record<string, BotProfile>, BotRowData[]>;
}
// Tokens link only one publication back; index values never contain a raw card map or a prior index.
const botIndexes = new WeakMap<object, WeakRef<BotIndex>>();
const botIndexesByCards = new WeakMap<Record<string, ThreadCard>, { token: object; index: BotIndex }>();
function getBotIndex(cards: Record<string, ThreadCard>): BotIndex {
  const rev = cardRevision(cards);
  const cached = botIndexesByCards.get(cards);
  if (cached?.token === rev.token) return cached.index;
  const previous = rev.previous && botIndexes.get(rev.previous)?.deref();
  let cardsByBot: Map<string, ThreadCard>;
  let botKeys: Set<string>;
  if (previous && rev.ids && rev.ids.every((key) => previous.botKeys.has(key) === Boolean(cards[key]?.kind === "bot" && cards[key]?.botId))) {
    botKeys = previous.botKeys;
    if (rev.ids.some((key) => botKeys.has(key))) {
      cardsByBot = new Map();
      for (const key of botKeys) {
        const card = cards[key];
        if (card?.kind === "bot" && card.botId) cardsByBot.set(card.botId, card);
      }
    } else cardsByBot = previous.cardsByBot;
  } else {
    cardsByBot = new Map();
    botKeys = new Set();
    for (const key in cards) {
      const card = cards[key];
      if (card?.kind === "bot" && card.botId) {
        botKeys.add(key);
        cardsByBot.set(card.botId, card);
      }
    }
  }
  const index = { cardsByBot, botKeys, rows: new WeakMap<Record<string, BotProfile>, BotRowData[]>() };
  botIndexes.set(rev.token, new WeakRef(index));
  botIndexesByCards.set(cards, { token: rev.token, index });
  return index;
}

const cardIndexCache = new WeakMap<Record<string, ThreadCard>, CardIndex>();
const EMPTY_WORKERS: ThreadCard[] = Object.freeze([]) as unknown as ThreadCard[];

function getCardIndex(cards: Record<string, ThreadCard>): CardIndex {
  let index = cardIndexCache.get(cards);
  if (index) return index;
  const workersByParent = new Map<string, ThreadCard[]>();
  const knownRemoteNodes = collectKnownRemoteNodeIds(cards);
  const addWorker = (ownerKey: string, card: ThreadCard) => {
    if (!ownerKey || ownerKey === threadKey(card.id, card.machine)) return;
    let list = workersByParent.get(ownerKey);
    if (!list) {
      list = [];
      workersByParent.set(ownerKey, list);
    }
    list.push(card);
  };
  for (const id in cards) {
    const c = cards[id];
    if (!c) continue;
    if (!c.archivedAt) {
      const parentId = c.parent?.threadId ?? null;
      const launchedBy = c.launchedBy ?? null;
      if (parentId) addWorker(threadKey(parentId, c.machine), c);
      if (launchedBy?.threadId && launchedBy.threadId !== parentId) {
        addWorker(resolveLauncherOwnerKey(c, launchedBy, cards, knownRemoteNodes), c);
      }
    }
  }
  index = {
    workersByParent,
    sortedWorkersByParent: new Map(),
  };
  cardIndexCache.set(cards, index);
  return index;
}

export function botRows(state: HostState): BotRowData[] {
  const index = getBotIndex(state.cards);
  const cached = index.rows.get(state.bots);
  if (cached) return cached;
  const { cardsByBot } = index;
  const ids = new Set<string>();
  for (const botId in state.bots) ids.add(botId);
  for (const botId of cardsByBot.keys()) ids.add(botId);
  const rows: BotRowData[] = [];
  for (const botId of ids) {
    const bot = state.bots[botId];
    const card = (bot ? state.cards[bot.sessionThreadId] : undefined) ?? cardsByBot.get(botId) ?? null;
    // A queued card whose workspace preparation failed (P5-W) waits for Retry: nothing works on it.
    const st: BotState = card?.status === "needs_you" ? "needs-you" : card?.status === "running" || (card?.status === "queued" && !preparationFailed(card)) ? "working" : "idle";
    rows.push({
      botId,
      threadId: bot?.sessionThreadId ?? card?.id ?? null,
      name: bot?.name ?? card?.title ?? botId,
      purpose: bot?.purpose ?? "",
      face: bot?.face ?? null,
      role: bot?.role ?? (botId === "main" ? "main" : "member"),
      state: st,
      line: card?.needsYou?.summary ?? card?.latestAnswerExcerpt ?? "",
      updatedAt: card?.updatedAt ?? null,
      card,
    });
  }
  index.rows.set(state.bots, rows);
  return rows;
}

/** Worker threads started or launched by a thread (parent or launchedBy), sorted needs_you -> failed -> running -> done (newest first). */
export function workerThreads(state: HostState, parentThreadId: string): ThreadCard[] {
  const index = getCardIndex(state.cards);
  const cached = index.sortedWorkersByParent.get(parentThreadId);
  if (cached) return cached;
  const raw = index.workersByParent.get(parentThreadId);
  if (!raw || raw.length === 0) return EMPTY_WORKERS;
  const sorted = raw.length === 1 ? raw : sortBotTasks(raw);
  index.sortedWorkersByParent.set(parentThreadId, sorted);
  return sorted;
}

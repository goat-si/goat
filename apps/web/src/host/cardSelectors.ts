// WeakMap-indexed selectors over HostState.cards / bots (keeps repeated reads O(1) at 30-machine / 1,000+ thread scale).
import { isSuppressedBotAssistantReply, sanitizeBotAssistantText } from "../bot-home/botReplySanitizer.ts";
import { goatBotPreviewText } from "@goat2/client/goat-bot-preview-text";
import { FAILED_START_SUMMARY, isFailedStartHold } from "@goat2/client";
import type { BotProfile, ThreadCard } from "./wire.ts";
import type { PoolFence } from "./hostStatus.ts";
import type { HostState } from "./store.ts";
import { cardRevision } from "@goat2/client/card-sync";
import { resolveLauncherOwnerKey, threadKey } from "./threadIdentity.ts";

/** The thread's workspace preparation failed: no run exists and waiting input starts none until retry. */
export const preparationFailed = (card: Pick<ThreadCard, "workspace"> | null | undefined): boolean => card?.workspace?.preparation === "failed";

// The failed-start rule is shared with the phone (@goat2/client failedStart.ts); its web call sites import it from here.
export { FAILED_START_SUMMARY, isFailedStartHold };

/** A run of the thread is going, starting or waiting for a slot. The host refuses to settle it (settlement_admission) and
 * stops it when the session is cleared. */
export const cardRunGoing = (card: { readonly status: string; readonly activeRunId?: string | null | undefined } | null | undefined): boolean =>
  card != null && (card.status === "running" || card.status === "queued" || card.activeRunId != null);

type RunningCard = Pick<ThreadCard, "status"> & Partial<Pick<ThreadCard, "fenced" | "machine">>;
type RunningCards = Readonly<Record<string, RunningCard>>;
interface RunningIndex { counts: { running: number; local: number }; cards: WeakRef<RunningCards> }
const runningIndexes = new WeakMap<object, WeakRef<RunningIndex>>();
const runningByCards = new WeakMap<RunningCards, { token: object; index: RunningIndex }>();

/** Running counts follow card publications without revisiting unchanged cards. */
export function runningCardCounts(cards: RunningCards): { running: number; local: number } {
  const rev = cardRevision(cards as Readonly<Record<string, ThreadCard>>);
  const hit = runningByCards.get(cards);
  if (hit?.token === rev.token) return hit.index.counts;
  const prior = rev.previous && runningIndexes.get(rev.previous)?.deref();
  const oldCards = prior?.cards.deref();
  let running = prior && oldCards && rev.ids ? prior.counts.running : 0;
  let local = prior && oldCards && rev.ids ? prior.counts.local : 0;
  const add = (card: RunningCard | undefined, sign: number) => {
    if (card?.status !== "running") return;
    running += sign;
    if (card.fenced == null && card.machine == null) local += sign;
  };
  if (oldCards && rev.ids && prior) {
    for (const id of rev.ids) { add(oldCards[id], -1); add(cards[id], 1); }
  } else {
    for (const id in cards) add(cards[id], 1);
  }
  const index = { counts: { running, local }, cards: new WeakRef(cards) };
  runningIndexes.set(rev.token, new WeakRef(index));
  runningByCards.set(cards, { token: rev.token, index });
  return index.counts;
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

/** A bot row's state from its session card. A queued card whose workspace preparation failed (P5-W) waits for Retry:
 * nothing works on it. */
export function botStateOf(card: ThreadCard | null): BotState {
  return card?.status === "needs_you" ? "needs-you" : card?.status === "running" || (card?.status === "queued" && !preparationFailed(card)) ? "working" : "idle";
}

export function botPreviewLine(card: ThreadCard | null): string {
  if (card?.needsYou?.summary) return goatBotPreviewText(card.needsYou.summary);
  const excerpt = card?.latestAnswerExcerpt;
  return excerpt && !isSuppressedBotAssistantReply(excerpt) ? goatBotPreviewText(sanitizeBotAssistantText(excerpt)) : "";
}

/**
 * The newest activity in a bot's session (`card`) and its open chat tabs, else when the bot was made. An empty tab does
 * not count. updatedAt also moves with a rename or a new model, so it only stands in on cards from before both other
 * times: a card with a creation time and no activity was never used.
 */
export function botActivityAt(cards: Readonly<Record<string, ThreadCard | undefined>>, card: ThreadCard | null, profile: BotProfile | undefined, machine?: ThreadCard["machine"]): string | null {
  let newest: string | null = null;
  let newestMs = -Infinity;
  const see = (at: string | null | undefined) => {
    const ms = Date.parse(at ?? "");
    if (at && ms > newestMs) [newest, newestMs] = [at, ms];
  };
  if (card) see(card.lastActivityAt ?? card.createdAt ?? card.updatedAt);
  for (const tab of profile?.chatTabs ?? []) {
    const chat = tab.closedAt ? undefined : cards[threadKey(tab.threadId, machine)];
    if (chat && !chat.archivedAt) see(chat.lastActivityAt ?? (chat.createdAt ? null : chat.updatedAt));
  }
  return newest;
}

export interface BotRowData {
  botId: string;
  threadId: string | null;
  name: string;
  purpose: string;
  face: BotProfile["face"] | null;
  role: "main" | "member";
  state: BotState;
  line: string;
  /** When the bot last had a message or a run (botActivityAt): the time its row shows and is listed by. */
  updatedAt: string | null;
  card: ThreadCard | null;
  /** Set when the bot view shows one of the bot's chat tabs (#4246): `threadId` and `card` are that tab's. */
  tabThreadId?: string;
  /** Session identity and authority from the current Hub read. Never infer either from the local profile. */
  poolProfile?: BotProfile;
  /** A remote roster can arrive before its session card. This is only for loading its face. */
  avatarMachineId?: string;
  logicalId?: string;
  poolKey?: string;
  expectedPoolOwner?: PoolFence;
}

interface CardIndex {
  readonly workersByParent: Map<string, ThreadCard[]>;
  readonly sortedWorkersByParent: Map<string, ThreadCard[]>;
  readonly cards: WeakRef<Record<string, ThreadCard>>;
  readonly ownersByCard: Map<string, string[]>;
  readonly previous: WeakRef<CardIndex> | undefined;
}

interface BotIndex {
  readonly cardsByBot: Map<string, ThreadCard>;
  readonly botKeys: Set<string>;
  readonly rows: WeakMap<Record<string, BotProfile>, BotRowData[]>;
  /** Rows before the host's roster answer is complete: profiles only (see botRows). */
  readonly profileRows: WeakMap<Record<string, BotProfile>, BotRowData[]>;
  readonly previous: WeakRef<BotIndex> | undefined;
}
// Tokens link only one publication back; index values never contain a raw card map or a prior index.
const botIndexes = new WeakMap<object, WeakRef<BotIndex>>();
const botIndexesByCards = new WeakMap<Record<string, ThreadCard>, { token: object; index: BotIndex }>();
// Remote cards are already indexed by (machine, thread) in the store. They are joined by
// exact bot id in botSessionCard, never added to the local card-only fallback.
function localBotCard(card: ThreadCard | undefined): card is ThreadCard & { botId: string } {
  return card?.kind === "bot" && !card.machine && Boolean(card.botId);
}

export function botSessionCard(cards: Readonly<Record<string, ThreadCard | undefined>>, profile: BotProfile, machine?: ThreadCard["machine"]): ThreadCard | null {
  const card = cards[threadKey(profile.sessionThreadId, machine)];
  return card?.kind === "bot" && !card.archivedAt && card.id === profile.sessionThreadId &&
    card.botId === profile.botId && card.machine?.nodeId === machine?.nodeId ? card : null;
}

export function botThreadKey(row: BotRowData): string | null {
  return row.threadId ? threadKey(row.threadId, row.card?.machine) : null;
}

function getBotIndex(cards: Record<string, ThreadCard>): BotIndex {
  const rev = cardRevision(cards);
  const cached = botIndexesByCards.get(cards);
  if (cached?.token === rev.token) return cached.index;
  const previous = rev.previous && botIndexes.get(rev.previous)?.deref();
  let cardsByBot: Map<string, ThreadCard>;
  let botKeys: Set<string>;
  if (previous && rev.ids && rev.ids.every((key) => previous.botKeys.has(key) === localBotCard(cards[key]))) {
    botKeys = previous.botKeys;
    if (rev.ids.some((key) => botKeys.has(key))) {
      cardsByBot = new Map();
      for (const key of botKeys) {
        const card = cards[key];
        if (localBotCard(card)) cardsByBot.set(card.botId, card);
      }
    } else cardsByBot = previous.cardsByBot;
  } else {
    cardsByBot = new Map();
    botKeys = new Set();
    for (const key in cards) {
      const card = cards[key];
      if (localBotCard(card)) {
        botKeys.add(key);
        cardsByBot.set(card.botId, card);
      }
    }
  }
  const index: BotIndex = { cardsByBot, botKeys, rows: new WeakMap<Record<string, BotProfile>, BotRowData[]>(), profileRows: new WeakMap<Record<string, BotProfile>, BotRowData[]>(), previous: previous ? new WeakRef(previous) : undefined };
  botIndexes.set(rev.token, new WeakRef(index));
  botIndexesByCards.set(cards, { token: rev.token, index });
  return index;
}

const cardIndexCache = new WeakMap<Record<string, ThreadCard>, { readonly token: object; readonly indexes: Map<string | null | undefined, CardIndex> }>();
const cardIndexes = new WeakMap<object, Map<string | null | undefined, WeakRef<CardIndex>>>();
const EMPTY_WORKERS: ThreadCard[] = Object.freeze([]) as unknown as ThreadCard[];

function getCardIndex(cards: Record<string, ThreadCard>, localNodeId: string | null | undefined): CardIndex {
  const rev = cardRevision(cards);
  const hit = cardIndexCache.get(cards);
  const cached = hit?.token === rev.token ? hit.indexes.get(localNodeId) : undefined;
  if (cached) return cached;
  const previous = rev.previous && cardIndexes.get(rev.previous)?.get(localNodeId)?.deref();
  const oldCards = previous?.cards.deref();
  const canDelta = previous && oldCards && oldCards !== cards && rev.ids && rev.ids.every((key) => {
    const old = oldCards[key], next = cards[key];
    return old && next && old.id === next.id && old.machine?.nodeId === next.machine?.nodeId;
  });
  const workersByParent = canDelta ? new Map(previous.workersByParent) : new Map<string, ThreadCard[]>();
  const ownersByCard = canDelta ? new Map(previous.ownersByCard) : new Map<string, string[]>();
  const addWorker = (ownerKey: string, card: ThreadCard) => {
    if (!ownerKey || ownerKey === threadKey(card.id, card.machine)) return;
    let list = workersByParent.get(ownerKey);
    if (!list) {
      list = [];
      workersByParent.set(ownerKey, list);
    }
    list.push(card);
  };
  const ownersOf = (c: ThreadCard): string[] => {
    if (c.archivedAt) return [];
    const result: string[] = [];
    const parentId = c.parent?.threadId ?? null;
    if (parentId) result.push(threadKey(parentId, c.machine));
    if (c.launchedBy?.threadId && c.launchedBy.threadId !== parentId) result.push(resolveLauncherOwnerKey(c, c.launchedBy, cards, localNodeId));
    return result.filter((owner) => owner && owner !== threadKey(c.id, c.machine));
  };
  if (canDelta && rev.ids && oldCards) {
    for (const id of rev.ids) {
      const old = oldCards[id], card = cards[id];
      if (!old || !card) throw new Error("Card revision changed during indexing");
      const oldOwners = ownersByCard.get(id) ?? [];
      const newOwners = ownersOf(card);
      for (const owner of new Set([...oldOwners, ...newOwners])) {
        const list = [...(workersByParent.get(owner) ?? [])];
        const at = list.indexOf(old);
        if (at >= 0 && newOwners.includes(owner)) list[at] = card;
        else {
          if (at >= 0) list.splice(at, 1);
          if (newOwners.includes(owner)) {
            list.push(card);
            // Equal ids on different machines compare equal, so retain map insertion order.
            if (list.some((other) => other !== card && other.id === card.id)) {
              const order = new Map<ThreadCard, number>();
              Object.keys(cards).forEach((key, position) => {
                const current = cards[key], before = oldCards[key];
                if (current) order.set(current, position);
                if (before) order.set(before, position);
              });
              list.sort((a, b) => (order.get(a) ?? 0) - (order.get(b) ?? 0));
            }
          }
        }
        if (list.length) workersByParent.set(owner, list); else workersByParent.delete(owner);
      }
      ownersByCard.set(id, newOwners);
    }
  } else for (const id in cards) {
    const c = cards[id];
    if (!c) continue;
    const owners = ownersOf(c);
    ownersByCard.set(id, owners);
    for (const owner of owners) addWorker(owner, c);
  }
  const index: CardIndex = {
    workersByParent,
    sortedWorkersByParent: new Map(),
    cards: new WeakRef(cards),
    ownersByCard,
    previous: previous ? new WeakRef(previous) : undefined,
  };
  let indexes = cardIndexes.get(rev.token);
  if (!indexes) cardIndexes.set(rev.token, indexes = new Map());
  indexes.set(localNodeId, new WeakRef(index));
  const current = hit?.token === rev.token ? hit.indexes : new Map();
  current.set(localNodeId, index);
  cardIndexCache.set(cards, { token: rev.token, indexes: current });
  return index;
}

/**
 * The bots Bot Home, the rail and the palette show. A bot's name, face, purpose and role come from its profile. A
 * session card whose profile has not arrived stands in for its bot (card title, a face from its id) only once the
 * host's roster answer is complete (`cardsCaughtUp`): the host sends every card at once but every bot only after its
 * restart recovery (cards_answer.rs, P4-B), and after an app update the renderer has no cached profiles (the card cache
 * is keyed by the credential each host start makes). Before that answer such a card made a stand-in row that then
 * snapped into the configured bot, so it makes none and Bot Home shows its loading state.
 */
export function botRows(state: Pick<HostState, "cards" | "bots" | "cardsCaughtUp">): BotRowData[] {
  const index = getBotIndex(state.cards);
  const settled = state.cardsCaughtUp;
  const rowsOf = (i: BotIndex) => settled ? i.rows : i.profileRows;
  const cached = rowsOf(index).get(state.bots);
  if (cached) return cached;
  const { cardsByBot } = index;
  const ids = new Set<string>();
  for (const botId in state.bots) ids.add(botId);
  if (settled) for (const botId of cardsByBot.keys()) ids.add(botId);
  const rows: BotRowData[] = [];
  for (const botId of ids) {
    const bot = state.bots[botId];
    const card = bot ? botSessionCard(state.cards, bot) : cardsByBot.get(botId) ?? null;
    const st = botStateOf(card);
    rows.push({
      botId,
      threadId: bot?.sessionThreadId ?? card?.id ?? null,
      name: bot?.name ?? card?.title ?? botId,
      purpose: bot?.purpose ?? "",
      face: bot?.face ?? null,
      role: bot?.role ?? (botId === "main" ? "main" : "member"),
      state: st,
      line: botPreviewLine(card),
      updatedAt: botActivityAt(state.cards, card, bot),
      card,
    });
  }
  const previousIndex = index.previous?.deref();
  const previous = previousIndex && rowsOf(previousIndex).get(state.bots);
  const result = previous && previous.length === rows.length && rows.every((row, i) => {
    const old = previous[i];
    return old !== undefined && row.botId === old.botId && row.threadId === old.threadId && row.name === old.name && row.purpose === old.purpose && row.face === old.face && row.role === old.role && row.state === old.state && row.line === old.line && row.updatedAt === old.updatedAt && row.card === old.card;
  }) ? previous : rows;
  rowsOf(index).set(state.bots, result);
  return result;
}

/** Where a send to a bot goes: its profile's session, else its local session card. A routing lookup, so it uses the
 * card before the roster answer is complete too (botRows does not show such a bot yet). */
export function botSessionThreadIdOf(state: Pick<HostState, "cards" | "bots">, botId: string): string | null {
  const bot = state.bots[botId];
  if (bot) return bot.sessionThreadId;
  return getBotIndex(state.cards).cardsByBot.get(botId)?.id ?? null;
}

/** The bot whose session thread this is (its profile's, else a local session card's whose profile has not arrived).
 * A routing lookup, like botSessionThreadIdOf. */
export function botIdOfSessionThread(state: Pick<HostState, "cards" | "bots">, threadId: string): string | null {
  for (const botId in state.bots) if (state.bots[botId]?.sessionThreadId === threadId) return botId;
  for (const [botId, card] of getBotIndex(state.cards).cardsByBot) if (card.id === threadId && !state.bots[botId]) return botId;
  return null;
}

/** Worker threads started or launched by a thread (parent or launchedBy), sorted needs_you -> failed -> running -> done (newest first).
 * `localNodeId`: this machine's node id (useLocalNodeId); with it a thread launched from another machine is never
 * listed under a same-id thread here (resolveLauncherOwnerKey). */
export function workerThreads(state: HostState, parentThreadId: string, localNodeId?: string | null): ThreadCard[] {
  const index = getCardIndex(state.cards, localNodeId);
  const cached = index.sortedWorkersByParent.get(parentThreadId);
  if (cached) return cached;
  const raw = index.workersByParent.get(parentThreadId);
  if (!raw || raw.length === 0) return EMPTY_WORKERS;
  const keyed = raw.map((card) => ({ card, rank: BOT_TASK_BUCKET_RANK[botTaskBucket(card)], time: card.updatedAt }));
  keyed.sort((a, b) => a.rank - b.rank || (a.time < b.time ? 1 : a.time > b.time ? -1 : 0) || a.card.id.localeCompare(b.card.id));
  let sorted = keyed.map(({ card }) => card);
  const previous = index.previous?.deref()?.sortedWorkersByParent.get(parentThreadId);
  if (previous && previous.length === sorted.length && sorted.every((card, i) => card === previous[i])) sorted = previous;
  index.sortedWorkersByParent.set(parentThreadId, sorted);
  return sorted;
}

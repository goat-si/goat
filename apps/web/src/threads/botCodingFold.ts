// The bot coding fold (owner decision D5, lane S2c-web): one collapsed "Bots · N running" line at the top of Threads for
// the coding work bots are running, and the lineage walk that keeps everything a bot owns (its own conversations, its
// general work and its coding work, running or finished, with their subagents) out of the Threads list while "Show bot
// conversations in Threads" is off (settings/bot/botThreadsVisibility.ts). Finished bot work stays reachable from the
// bot's Tasks in Bot Home.
//
// Only the host's explicit kind decides (ThreadCard.botWorkKind, S1b): a coding thread is one the host recorded as
// "coding", running means an active run (activeRunId), never a status, title or provider that looks like it. A thread
// whose run ended stays in the fold for BOT_CODING_HOLD_MS, so a gap between two turns does not move it to the list.
import type { BotProfile } from "@goat2/contracts-rs";
import type { ThreadCard } from "../host/wire.ts";
import { resolveLauncherOwnerKey, threadKey, threadKeyParts } from "../host/threadIdentity.ts";

type Cards = Readonly<Record<string, ThreadCard | undefined>>;
type Bots = Readonly<Record<string, BotProfile | undefined>>;

/** Deeper lineages are not walked (a broken or hostile chain must not stall the list). */
const MAX_LINEAGE_DEPTH = 32;

/** A bot's coding work with an active run. Archived threads stay out, as in the list. */
export function runsAsBotCoding(card: ThreadCard): boolean {
  return card.botWorkKind === "coding" && card.activeRunId != null && !card.archivedAt;
}

/**
 * How long a coding thread whose run ended stays in the fold (and out of the list). Between two turns, or while a launch
 * settles, activeRunId clears for a moment; without the hold the thread jumped from the fold to Priority and back.
 */
export const BOT_CODING_HOLD_MS = 2500;

/**
 * Whether the fold shows this card. foldKeys is the one membership set the fold and the list both read
 * (useBotCodingFoldKeys: running now, or ran less than BOT_CODING_HOLD_MS ago), so a thread is never in both (with bot
 * conversations shown, a thread the fold lets go is listed). Without it (a caller outside Threads) only a running card
 * counts.
 */
export function inBotCodingFold(card: ThreadCard, foldKeys?: ReadonlySet<string>): boolean {
  if (foldKeys === undefined) return runsAsBotCoding(card);
  return card.botWorkKind === "coding" && !card.archivedAt && foldKeys.has(threadKey(card.id, card.machine));
}

/** The thread one step up a card's lineage: its parent (subagent), else its launcher, else the main thread of a side chat.
 * `localNodeId`: this machine's node id (useLocalNodeId); with it a launcher on another machine is never a same-id
 * thread here (resolveLauncherOwnerKey), so another machine's bot work never takes a local bot's lineage. */
function upKey(card: ThreadCard, cards: Cards, localNodeId: string | null | undefined): string | null {
  if (card.parent) return threadKey(card.parent.threadId, card.machine);
  const launcher = card.launchedBy;
  // The launcher where this map holds it (its index is built once per published map, on the first unknown machine id).
  if (launcher) return resolveLauncherOwnerKey(card, launcher, cards, localNodeId);
  if (card.sideChatOf) return threadKey(card.sideChatOf, card.machine);
  return null;
}

export type BotWorkOwner =
  | { readonly kind: "bot"; readonly card: ThreadCard }
  | { readonly kind: "coding" | "general"; readonly card: ThreadCard };

/**
 * The nearest card up this card's lineage (itself first) that belongs to a bot: a bot's own thread (kind "bot"), or a
 * thread the host classified as a bot's work (botWorkKind; a kind this client does not know counts as general). Null
 * when the lineage reaches no such card (a person's own thread, or a chain whose cards this client does not hold).
 */
export function botWorkOwnerOf(card: ThreadCard, cards: Cards, localNodeId?: string | null): BotWorkOwner | null {
  if (card.kind === "bot") return { kind: "bot", card };
  if (card.botWorkKind !== undefined) return { kind: card.botWorkKind === "coding" ? "coding" : "general", card };
  const firstUp = upKey(card, cards, localNodeId);
  if (firstUp === null) return null;
  let current: ThreadCard | undefined = cards[firstUp];
  if (current === undefined) return null;
  const seen = new Set<string>([threadKey(card.id, card.machine)]);
  for (let depth = 1; current !== undefined && depth < MAX_LINEAGE_DEPTH; depth++) {
    const key = threadKey(current.id, current.machine);
    if (seen.has(key)) return null;
    seen.add(key);
    if (current.kind === "bot") return { kind: "bot", card: current };
    if (current.botWorkKind !== undefined) return { kind: current.botWorkKind === "coding" ? "coding" : "general", card: current };
    const up = upKey(current, cards, localNodeId);
    if (up === null) return null;
    current = cards[up];
  }
  return null;
}

/**
 * Whether the Threads list leaves this card out while bot conversations are hidden: anything a bot owns, whatever its
 * kind and whether or not it runs (a bot's own thread, its general and coding work, and their subagents). While coding
 * work runs the fold shows it; once it ends it stays out of Priority and Threads (the bot's Tasks in Bot Home keep it).
 */
export function hiddenAsBotConversation(card: ThreadCard, cards: Cards, localNodeId?: string | null): boolean {
  return botWorkOwnerOf(card, cards, localNodeId) !== null;
}

export type BotCodingRow = {
  readonly key: string;
  readonly title: string;
  /** The bot that dispatched the work (dispatchingBotOf); null when this client cannot tell. */
  readonly botId: string | null;
  readonly botName: string | null;
  readonly botRole: BotProfile["role"] | null;
  /** The machine it runs on; null for this host. */
  readonly machineName: string | null;
  /** The project it is filed under, when known. */
  readonly projectName: string | null;
};

function botById(botId: string | null | undefined, bots: Bots): BotProfile | null {
  return botId ? bots[botId] ?? null : null;
}

function botBySession(threadId: string, bots: Bots): BotProfile | null {
  for (const id in bots) {
    const bot = bots[id];
    if (bot?.sessionThreadId === threadId) return bot;
  }
  return null;
}

/**
 * The bot that dispatched this work: the first card up its lineage (itself first) whose botId names a bot this client
 * knows, or whose thread is a bot's session thread. A launcher this client does not hold (another machine, a card not
 * loaded yet) still names its bot when its thread id is that bot's sessionThreadId. Null when nothing names one.
 */
export function dispatchingBotOf(card: ThreadCard, cards: Cards, bots: Bots, localNodeId?: string | null): BotProfile | null {
  let current: ThreadCard | undefined = card;
  const seen = new Set<string>();
  for (let depth = 0; current !== undefined && depth < MAX_LINEAGE_DEPTH; depth++) {
    const key = threadKey(current.id, current.machine);
    if (seen.has(key)) return null;
    seen.add(key);
    const own = botById(current.botId, bots) ?? botBySession(current.id, bots);
    if (own) return own;
    const up = upKey(current, cards, localNodeId);
    if (up === null) return null;
    const next: ThreadCard | undefined = cards[up];
    if (next === undefined) return botBySession(threadKeyParts(up)?.threadId ?? up, bots);
    current = next;
  }
  return null;
}

const NO_ROWS: readonly BotCodingRow[] = [];
const NO_PROJECTS: Readonly<Record<string, string>> = Object.freeze({});

/** The fold's running keys from the live cards, sorted: compared by value, so a streaming frame changes nothing. */
export function runningBotCodingKeys(cards: Cards): readonly string[] {
  const hit = keysCache.get(cards);
  if (hit) return hit;
  const keys: string[] = [];
  for (const key in cards) {
    const card = cards[key];
    if (card !== undefined && runsAsBotCoding(card)) keys.push(threadKey(card.id, card.machine));
  }
  keys.sort();
  keysCache.set(cards, keys);
  return keys;
}
const keysCache = new WeakMap<Cards, readonly string[]>();

export function sameKeys(a: readonly string[], b: readonly string[]): boolean {
  return a === b || (a.length === b.length && a.every((key, i) => key === b[i]));
}

/**
 * The fold's rows: the cards in foldKeys (running, or held for BOT_CODING_HOLD_MS after their run ended), newest run
 * first, each with the bot that dispatched it. Without foldKeys, the running cards.
 */
export function runningBotCodingRows(cards: Cards, bots: Bots, foldKeys?: ReadonlySet<string>, projectNames: Readonly<Record<string, string>> = NO_PROJECTS, localNodeId?: string | null): readonly BotCodingRow[] {
  const shown: ThreadCard[] = [];
  if (foldKeys === undefined) {
    for (const key of runningBotCodingKeys(cards)) { const card = cards[key]; if (card) shown.push(card); }
  } else {
    for (const key of foldKeys) {
      const card = cards[key];
      if (card !== undefined && inBotCodingFold(card, foldKeys)) shown.push(card);
    }
  }
  if (shown.length === 0) return NO_ROWS;
  return shown
    .sort((a, b) => (b.activeRunStartedAt ?? "").localeCompare(a.activeRunStartedAt ?? "") || threadKey(a.id, a.machine).localeCompare(threadKey(b.id, b.machine)))
    .map((card) => {
      const bot = dispatchingBotOf(card, cards, bots, localNodeId);
      return {
        key: threadKey(card.id, card.machine), title: card.title,
        botId: bot?.botId ?? null, botName: bot?.name ?? null, botRole: bot?.role ?? null,
        machineName: card.machine?.name ?? null,
        projectName: card.projectId ? projectNames[card.projectId] ?? null : null,
      };
    });
}

/** Equal rows by value: the fold re-renders only when what it draws changed. */
export function sameBotCodingRows(a: readonly BotCodingRow[], b: readonly BotCodingRow[]): boolean {
  if (a === b) return true;
  if (a.length !== b.length) return false;
  return a.every((row, i) => {
    const other = b[i];
    return other !== undefined && row.key === other.key && row.title === other.title && row.botId === other.botId &&
      row.botName === other.botName && row.botRole === other.botRole && row.machineName === other.machineName && row.projectName === other.projectName;
  });
}


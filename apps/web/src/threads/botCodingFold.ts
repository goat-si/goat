// The bot coding fold (owner decision D5, lane S2c-web): one collapsed "Bots · N running" line at the top of Threads for
// the coding work bots are running, and the lineage walk that keeps a bot's own conversations and its non-coding work out
// of the Threads list while "Show bot conversations in Threads" is off (settings/bot/botThreadsVisibility.ts).
//
// Only the host's explicit kind decides (ThreadCard.botWorkKind, S1b): a coding thread is one the host recorded as
// "coding", running means an active run (activeRunId), never a status, title or provider that looks like it.
import type { BotProfile } from "@goat2/contracts-rs";
import type { ThreadCard } from "../host/wire.ts";
import { LOCAL_HOST_ENVIRONMENT_ID, threadKey } from "../host/threadIdentity.ts";

type Cards = Readonly<Record<string, ThreadCard | undefined>>;
type Bots = Readonly<Record<string, BotProfile | undefined>>;

/** Deeper lineages are not walked (a broken or hostile chain must not stall the list). */
const MAX_LINEAGE_DEPTH = 32;

/** A bot's coding work with an active run: what the fold counts. Archived threads stay out, as in the list. */
export function inBotCodingFold(card: ThreadCard): boolean {
  return card.botWorkKind === "coding" && card.activeRunId != null && !card.archivedAt;
}

/** The thread one step up a card's lineage: its parent (subagent), else its launcher, else the main thread of a side chat. */
function upKey(card: ThreadCard, cards: Cards): string | null {
  if (card.parent) return threadKey(card.parent.threadId, card.machine);
  const launcher = card.launchedBy;
  if (launcher) {
    // As resolveLauncherOwnerKey (host/threadIdentity.ts) without its scan of every card for known machines: no
    // environment is the child's own machine, the local environment is this host, else that machine's card if known.
    const env = launcher.environmentId?.trim() || null;
    if (env === null) return threadKey(launcher.threadId, card.machine);
    if (env === LOCAL_HOST_ENVIRONMENT_ID) return launcher.threadId;
    const remote = threadKey(launcher.threadId, { nodeId: env });
    return cards[remote] ? remote : launcher.threadId;
  }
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
export function botWorkOwnerOf(card: ThreadCard, cards: Cards): BotWorkOwner | null {
  let current: ThreadCard | undefined = card;
  const seen = new Set<string>();
  for (let depth = 0; current !== undefined && depth < MAX_LINEAGE_DEPTH; depth++) {
    const key = threadKey(current.id, current.machine);
    if (seen.has(key)) return null;
    seen.add(key);
    if (current.kind === "bot") return { kind: "bot", card: current };
    if (current.botWorkKind !== undefined) return { kind: current.botWorkKind === "coding" ? "coding" : "general", card: current };
    const up = upKey(current, cards);
    if (up === null) return null;
    current = cards[up];
  }
  return null;
}

/**
 * Whether the Threads list leaves this card out while bot conversations are hidden: a bot's own thread and everything
 * under it except coding work; coding work (with its subagents) only while it runs, as the fold shows it then.
 */
export function hiddenAsBotConversation(card: ThreadCard, cards: Cards): boolean {
  const owner = botWorkOwnerOf(card, cards);
  if (owner === null) return false;
  return owner.kind === "coding" ? inBotCodingFold(owner.card) : true;
}

export type BotCodingRow = {
  readonly key: string;
  readonly title: string;
  /** The bot whose work it is, when this client knows its profile. */
  readonly botName: string | null;
  /** The machine it runs on; null for this host. */
  readonly machineName: string | null;
};

function botNameOf(card: ThreadCard, cards: Cards, bots: Bots): string | null {
  const own = card.botId ? bots[card.botId]?.name : undefined;
  if (own) return own;
  const up = upKey(card, cards);
  const owner = up === null ? undefined : cards[up];
  const botCard = owner === undefined ? null : botWorkOwnerOf(owner, cards)?.card ?? null;
  return botCard?.botId ? bots[botCard.botId]?.name ?? null : null;
}

const NO_ROWS: readonly BotCodingRow[] = [];
// Rows per cards map (a new map only when a card changed), so a store notice for anything else costs a lookup.
const rowsCache = new WeakMap<Cards, { readonly bots: Bots; readonly rows: readonly BotCodingRow[] }>();

/** The fold's rows: running coding work of every bot, newest run first. */
export function runningBotCodingRows(cards: Cards, bots: Bots): readonly BotCodingRow[] {
  const hit = rowsCache.get(cards);
  if (hit && hit.bots === bots) return hit.rows;
  const running: ThreadCard[] = [];
  for (const key in cards) {
    const card = cards[key];
    if (card !== undefined && inBotCodingFold(card)) running.push(card);
  }
  const rows = running.length === 0 ? NO_ROWS : running
    .sort((a, b) => (b.activeRunStartedAt ?? "").localeCompare(a.activeRunStartedAt ?? "") || threadKey(a.id, a.machine).localeCompare(threadKey(b.id, b.machine)))
    .map((card) => ({ key: threadKey(card.id, card.machine), title: card.title, botName: botNameOf(card, cards, bots), machineName: card.machine?.name ?? null }));
  rowsCache.set(cards, { bots, rows });
  return rows;
}

/** Equal rows by value: the fold re-renders only when what it draws changed. */
export function sameBotCodingRows(a: readonly BotCodingRow[], b: readonly BotCodingRow[]): boolean {
  if (a === b) return true;
  if (a.length !== b.length) return false;
  return a.every((row, i) => {
    const other = b[i];
    return other !== undefined && row.key === other.key && row.title === other.title && row.botName === other.botName && row.machineName === other.machineName;
  });
}

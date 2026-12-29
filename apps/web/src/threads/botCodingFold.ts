// Use the host's botWorkKind and activeRunId to identify running coding work.
// When bot conversations are hidden, finished work stays in Bot Home's Tasks and out of Threads.
import type { BotProfile } from "@goat2/contracts-rs";
import type { ThreadCard } from "../host/wire.ts";
import { resolveLauncherOwnerKey, threadKey, threadKeyParts } from "../host/threadIdentity.ts";

type Cards = Readonly<Record<string, ThreadCard | undefined>>;
type Bots = Readonly<Record<string, BotProfile | undefined>>;

/** Deeper lineages are not walked (a broken or hostile chain must not stall the list). */
const MAX_LINEAGE_DEPTH = 32;

export function runsAsBotCoding(card: ThreadCard): boolean {
  return card.botWorkKind === "coding" && card.activeRunId != null && !card.archivedAt;
}

/** activeRunId briefly clears between turns and during launch. Keep the thread from jumping to Priority. */
export const BOT_CODING_HOLD_MS = 2500;

/** The fold and list share one set of running and recently finished keys so a thread never appears in both. */
export function inBotCodingFold(card: ThreadCard, foldKeys?: ReadonlySet<string>): boolean {
  if (foldKeys === undefined) return runsAsBotCoding(card);
  return card.botWorkKind === "coding" && !card.archivedAt && foldKeys.has(threadKey(card.id, card.machine));
}

/** Resolve launchers by machine so a remote thread cannot inherit a same-id local bot's lineage. */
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

/** Use the nearest known bot or work card, starting with this one. Unknown work kinds count as general. */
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

/** Hiding bot conversations also hides their subagents, even after the work ends. */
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

/** A missing launcher card can still identify its bot through the bot's session thread id. */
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

/** Include recently finished work only when the caller supplies the fold's shared keys. */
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


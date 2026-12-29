import { changedCardKeys, publishCardRevision } from "../host/cardRevisions.ts";
import { threadKey } from "../host/threadIdentity.ts";
import type { ThreadCard } from "../host/wire.ts";
import type { UiState } from "../ui-state/uiState.ts";
import { botWorkOwnerOf, hiddenAsBotConversation, inBotCodingFold } from "./botCodingFold.ts";
import { isThreadUnread, type ReadMarks } from "./readState.ts";

// A card shown with this client's unread flag: one copy per card object and flag, so the sidebar's per-card shell cache
// (seam sidebar/cardShell.ts) still hits and an unread card is not decoded again on every card frame.
const unreadCopies = new WeakMap<ThreadCard, ThreadCard>();
function withUnread(card: ThreadCard, unread: boolean): ThreadCard {
  const hit = unreadCopies.get(card);
  if (hit && (hit.unread ?? false) === unread) return hit;
  const copy = { ...card, unread };
  unreadCopies.set(card, copy);
  return copy;
}
// Each card's unread flag with what it was decided from (that thread's read position and first-seen answer, the host
// read-state flag, whether it is the open thread): only cards that changed, or whose read state did, are decided again
// (10,000 threads made the full pass a large share of each sidebar update, mesh-30).
const unreadDecided = new WeakMap<ThreadCard, { readonly position: unknown; readonly firstSeen: unknown; readonly host: boolean; readonly open: boolean; readonly manual: boolean; readonly unread: boolean }>();
function unreadOf(card: ThreadCard, activeThreadId: string | null, marks: Parameters<typeof isThreadUnread>[2], manualUnread: ReadonlySet<string>): boolean {
  const key = threadKey(card.id, card.machine);
  const position = marks.positions[key];
  const firstSeen = marks.firstSeen[key];
  const open = key === activeThreadId;
  const manual = manualUnread.has(key);
  const hit = unreadDecided.get(card);
  if (hit && hit.position === position && hit.firstSeen === firstSeen && hit.host === marks.hostReadState && hit.open === open && hit.manual === manual) return hit.unread;
  const unread = manual ? true : isThreadUnread(card, activeThreadId, marks);
  unreadDecided.set(card, { position, firstSeen, host: marks.hostReadState, open, manual, unread });
  return unread;
}

/** Whether the fold shows this card's coding work: the card itself, or the coding thread its subagent chain runs under. */
function inFoldWithSubagents(c: ThreadCard, cards: Readonly<Record<string, ThreadCard>>, foldKeys: ReadonlySet<string> | undefined, localNodeId: string | null | undefined): boolean {
  const owner = botWorkOwnerOf(c, cards, localNodeId);
  return owner?.kind === "coding" && inBotCodingFold(owner.card, foldKeys);
}

/** The thread sidebar's cards: thread cards (not bots or archived ones) with this client's unread flag (readState.ts). */
type ListReadState = Pick<UiState, "readPositions" | "firstSeenAnswers" | "hostReadState" | "threadId">;
const noMarks = Object.freeze({});
export const marksOf = (ui: ListReadState) => ({ positions: ui.readPositions ?? noMarks, firstSeen: ui.firstSeenAnswers ?? noMarks, hostReadState: ui.hostReadState ?? false });
/** One card as the list shows it, or null when the list leaves it out. Bot conversations stay out unless this device's
 * "Show bot conversations in Threads" (Settings > Bots, settings/bot/botThreadsVisibility.ts) is on: a bot's own thread
 * and everything under it, coding work too, running or finished (the "Bots · N running" line at the top shows running
 * coding work, BotCodingFold.tsx; botCodingFold.ts walks the lineage). When it is on, the fold's coding work still stays
 * out of the list. localNodeId: this machine's node id (useLocalNodeId), so the walk never takes another machine's
 * launcher for a same-id thread here. */
export function listCardOf(c: ThreadCard, ui: ListReadState, marks: ReadMarks, manualUnread: ReadonlySet<string>, showBotConversations: boolean, cards: Readonly<Record<string, ThreadCard>>, live: ThreadCard = c, foldKeys?: ReadonlySet<string>, localNodeId?: string | null): ThreadCard | null {
  if (c.archivedAt) return null;
  if (!showBotConversations) {
    if (c.kind === "bot" || hiddenAsBotConversation(c, cards, localNodeId)) return null;
  } else if (inFoldWithSubagents(c, cards, foldKeys, localNodeId)) {
    // Shown bot conversations still leave the fold's coding work (and its subagents) to the fold: never in both. foldKeys
    // is the fold's own membership (useBotCodingFoldKeys), so a coding thread it holds between turns stays out too.
    return null;
  }
  const unread = unreadOf(live, ui.threadId, marks, manualUnread);
  return unread === (c.unread ?? false) ? c : withUnread(c, unread);
}

type Cards = Readonly<Record<string, ThreadCard>>;

interface ListProjection {
  readonly rows: Record<string, ThreadCard>;
  // A legacy or standalone input may use a different key than its row. Only the full pass can resolve collisions.
  readonly canonicalKeys: boolean;
}

function rebuildList(cards: Cards, ui: ListReadState, marks: ReadMarks, manual: ReadonlySet<string>, show: boolean, live: Cards, foldKeys?: ReadonlySet<string>, localNodeId?: string | null): ListProjection {
  const rows: Record<string, ThreadCard> = {};
  let canonicalKeys = true;
  for (const key in cards) {
    const card = cards[key];
    if (!card) continue;
    const rowKey = threadKey(card.id, card.machine);
    if (key !== rowKey) canonicalKeys = false;
    const row = listCardOf(card, ui, marks, manual, show, cards, live[key] ?? card, foldKeys, localNodeId);
    if (row !== null) rows[rowKey] = row;
  }
  return { rows, canonicalKeys };
}

/** A quiet row keeps its display fields, while its unread flag comes from the current live card. */
export function listCardsOf(cards: Cards, ui: ListReadState, manual: ReadonlySet<string>, show = false, live: Cards = cards, foldKeys?: ReadonlySet<string>, localNodeId?: string | null) {
  return rebuildList(cards, ui, marksOf(ui), manual, show, live, foldKeys, localNodeId).rows;
}

interface LastList extends ListProjection {
  readonly cards: Cards;
  readonly live: Cards;
  readonly marks: ReadMarks;
  readonly threadId: string | null;
  readonly manual: ReadonlySet<string>;
  readonly show: boolean;
  readonly foldKeys: ReadonlySet<string> | undefined;
  readonly localNodeId: string | null | undefined;
}

function sameListLineage(a: ThreadCard, b: ThreadCard): boolean {
  return a.kind === b.kind && a.botWorkKind === b.botWorkKind && a.activeRunId === b.activeRunId &&
    a.archivedAt === b.archivedAt && a.sideChatOf === b.sideChatOf &&
    a.parent?.threadId === b.parent?.threadId && a.launchedBy?.threadId === b.launchedBy?.threadId &&
    a.launchedBy?.environmentId === b.launchedBy?.environmentId;
}

// A visibility change may reposition a row. A lineage change can affect unchanged descendants.
function updateList(last: LastList, keys: readonly string[], cards: Cards, live: Cards, ui: ListReadState) {
  let rows = last.rows;
  let changed: Set<string> | null = null;
  const sameLive = live === cards;
  for (const key of keys) {
    const before = last.cards[key];
    const after = cards[key];
    if (!before || !after) {
      // Only a live-only or threadId-switch key that does not exist in `cards` can be skipped safely.
      if (before === undefined && after === undefined) continue;
      return null;
    }
    if (threadKey(after.id, after.machine) !== key || !sameListLineage(before, after)) return null;
    const liveCard = sameLive ? after : (live[key] ?? after);
    const row = listCardOf(after, ui, last.marks, last.manual, last.show, cards, liveCard, last.foldKeys, last.localNodeId);
    if ((row === null) !== (last.rows[key] === undefined)) return null;
    if (row !== null && row !== last.rows[key]) {
      if (rows === last.rows) rows = { ...rows };
      rows[key] = row;
      changed ??= new Set();
      changed.add(key);
    }
  }
  return { rows, canonicalKeys: true, changed };
}

/** One mounted list keeps only its current inputs and rows. Skipped publications use the full pass. */
export function createListCardsProjector(readChanges: (previous: Cards, next: Cards) => readonly string[] | null = changedCardKeys) {
  let last: LastList | undefined;
  return (cards: Cards, ui: ListReadState, manual: ReadonlySet<string>, show: boolean, live: Cards, foldKeys?: ReadonlySet<string>, localNodeId?: string | null) => {
    const marks = marksOf(ui);
    let projection: ListProjection | null = null;
    if (last?.canonicalKeys &&
        last.manual === manual && last.show === show && last.foldKeys === foldKeys && last.localNodeId === localNodeId &&
        last.marks.positions === marks.positions && last.marks.firstSeen === marks.firstSeen &&
        last.marks.hostReadState === marks.hostReadState) {
      const cardKeys = cards === last.cards ? [] : readChanges(last.cards, cards);
      const liveKeys =
        live === last.live
          ? []
          : live === cards && last.live === last.cards
            ? cardKeys
            : changedCardKeys(last.live, live);
      if (cardKeys !== null && liveKeys !== null) {
        let keys: readonly string[];
        if (last.threadId === ui.threadId && (liveKeys.length === 0 || liveKeys === cardKeys)) {
          keys = cardKeys;
        } else if (last.threadId === ui.threadId && cardKeys.length === 0) {
          keys = liveKeys;
        } else {
          const union = new Set<string>(cardKeys);
          for (const key of liveKeys) union.add(key);
          if (last.threadId !== ui.threadId) {
            if (last.threadId !== null) union.add(last.threadId);
            if (ui.threadId !== null) union.add(ui.threadId);
          }
          keys = [...union];
        }
        const updated = keys.length === 0 ? { rows: last.rows, canonicalKeys: true, changed: null } : updateList(last, keys, cards, live, ui);
        if (updated) {
          projection = { rows: updated.rows, canonicalKeys: updated.canonicalKeys };
          if (updated.changed && updated.rows !== last.rows) publishCardRevision(last.rows, updated.rows, updated.changed);
        }
      }
    }
    projection ??= rebuildList(cards, ui, marks, manual, show, live, foldKeys, localNodeId);
    last = { ...projection, cards, live, marks, threadId: ui.threadId, manual, show, foldKeys, localNodeId };
    return projection.rows;
  };
}

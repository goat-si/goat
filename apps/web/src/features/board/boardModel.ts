// Thread board model (Cycle 06): pure helpers over the board_ws/1 contract types. Nothing here talks to a host or React;
// boardState.ts feeds host answers and pushed updates through these functions and useBoard.ts reads the result.
import type {
  BoardChannel, BoardRosterEntry,
  BoardDeliveryReceipt,
  BoardDeliveryState,
  BoardEpoch,
  BoardEvent,
  BoardEventKind,
  BoardMembership,
  BoardPlan,
  BoardReadResult,
  BoardSummary,
  BoardUpdate,
} from "@goat2/contracts-rs";

/** A board is anchored to its owner thread's id (crates/goat2-contracts board.rs BOARD_ID_PREFIX). */
export const BOARD_ID_PREFIX = "brd_";
export const boardIdOf = (ownerThreadId: string): string => BOARD_ID_PREFIX + ownerThreadId;

/** First page of a fresh board view, and each catch-up page after a reconnect. */
export const BOARD_FIRST_PAGE = 50;
export const BOARD_CATCH_UP_PAGE = 200;

export type BoardStatus = "loading" | "missing" | "ready" | "error";

/** Delivery steps in order; a receipt only moves forward (BoardAckInput). */
export const DELIVERY_STEPS: readonly BoardDeliveryState[] = ["posted", "queued", "accepted", "read", "resolved"];
const stepOf = (state: BoardDeliveryState): number => DELIVERY_STEPS.indexOf(state);

/** One board as the UI shows it: immutable, replaced on every change so useSyncExternalStore compares by identity. */
export interface BoardView {
  readonly boardId: string;
  readonly status: BoardStatus;
  readonly summary: BoardSummary | null;
  readonly plan: BoardPlan | null;
  /** Active members, by member id order of arrival. */
  readonly channels: readonly BoardChannel[];
  readonly channelsRevision: number;
  readonly roster: readonly BoardRosterEntry[];
  readonly members: readonly BoardMembership[];
  /** Members that left (active: false), kept so their posts still show a name. */
  readonly formerMembers: readonly BoardMembership[];
  /** Visible events, ascending by seq, one per seq. */
  readonly events: readonly BoardEvent[];
  /** eventId -> memberId -> furthest delivery state. */
  readonly receipts: ReadonlyMap<string, ReadonlyMap<string, BoardDeliveryState>>;
  readonly epoch: BoardEpoch | null;
  /** Highest seq this view holds (0 when none). */
  readonly lastSeq: number;
  /** Error code of the last failed load (board error code or client reason). */
  readonly error: string | null;
}

export const emptyBoardView = (boardId: string): BoardView => ({
  boardId, status: "loading", summary: null, plan: null, members: [], formerMembers: [], channels: [], channelsRevision: 0, roster: [], events: [], receipts: new Map(), epoch: null, lastSeq: 0, error: null,
});

/** Merge events into an ascending, seq-unique list; events of another epoch are ignored. */
export function mergeEvents(current: readonly BoardEvent[], incoming: readonly BoardEvent[], epoch: BoardEpoch | null): readonly BoardEvent[] {
  const fresh = incoming.filter((event) => epoch === null || event.epoch === epoch);
  if (fresh.length === 0) return current;
  const bySeq = new Map<number, BoardEvent>();
  for (const event of current) bySeq.set(event.seq, event);
  let changed = false;
  for (const event of fresh) {
    if (bySeq.get(event.seq)?.eventId === event.eventId) continue;
    bySeq.set(event.seq, event);
    changed = true;
  }
  if (!changed) return current;
  return [...bySeq.values()].sort((a, b) => a.seq - b.seq);
}

const lastSeqOf = (events: readonly BoardEvent[], floor: number): number => Math.max(floor, events.at(-1)?.seq ?? 0);

/** A read page applied to the view (first window or a catch-up page), with the resolutions it carries. */
export function applyRead(view: BoardView, read: BoardReadResult): BoardView {
  const epoch = view.epoch ?? read.epoch;
  if (read.epoch !== epoch) return view;
  const events = mergeEvents(view.events, read.events, epoch);
  let receipts = view.receipts;
  for (const receipt of read.resolvedReceipts ?? []) receipts = withReceipt(receipts, receipt);
  return { ...view, epoch, events, receipts, lastSeq: lastSeqOf(events, view.lastSeq) };
}

export function withReceipt(receipts: BoardView["receipts"], receipt: BoardDeliveryReceipt): BoardView["receipts"] {
  const forEvent = receipts.get(receipt.eventId);
  const before = forEvent?.get(receipt.memberId);
  if (before !== undefined && stepOf(before) >= stepOf(receipt.state)) return receipts;
  const next = new Map(receipts);
  next.set(receipt.eventId, new Map(forEvent ?? []).set(receipt.memberId, receipt.state));
  return next;
}

function withMember(members: readonly BoardMembership[], membership: BoardMembership): readonly BoardMembership[] {
  const rest = members.filter((member) => member.memberId !== membership.memberId);
  if (!membership.active) return rest.length === members.length ? members : rest;
  const at = members.findIndex((member) => member.memberId === membership.memberId);
  if (at === -1) return [...members, membership];
  const next = [...members];
  next[at] = membership;
  return next;
}

/** A member that left moves to the former members (newest membership wins), so its posts keep a name. */
function withFormer(former: readonly BoardMembership[], membership: BoardMembership | undefined): readonly BoardMembership[] {
  if (!membership) return former;
  return [...former.filter((member) => member.memberId !== membership.memberId), { ...membership, active: false }];
}

/** "resync" means the subscription ended: the caller reloads from scratch (boardState.ts). */
export type UpdateOutcome = { readonly view: BoardView; readonly resync: boolean };

export function applyUpdate(view: BoardView, update: BoardUpdate): UpdateOutcome {
  switch (update.type) {
    case "event": {
      const events = mergeEvents(view.events, [update.event], view.epoch ?? update.event.epoch);
      if (events === view.events) return { view, resync: false };
      const system = update.event.system;
      const members = system?.type === "member_joined" ? withMember(view.members, system.membership)
        : system?.type === "member_left" ? view.members.filter((member) => member.memberId !== system.memberId)
        : view.members;
      const formerMembers = system?.type === "member_left"
        ? withFormer(view.formerMembers, view.members.find((member) => member.memberId === system.memberId))
        : system?.type === "member_joined" ? view.formerMembers.filter((member) => member.memberId !== system.membership.memberId)
        : view.formerMembers;
      return { view: { ...view, epoch: view.epoch ?? update.event.epoch, events, members, formerMembers, lastSeq: lastSeqOf(events, view.lastSeq), status: "ready" }, resync: false };
    }
    case "channels":
      if (update.boardId !== view.boardId || update.revision <= view.channelsRevision) return { view, resync: false };
      return { view: { ...view, channels: update.channels, channelsRevision: update.revision }, resync: false };
    case "member":
      return {
        view: {
          ...view,
          members: withMember(view.members, update.membership),
          formerMembers: update.membership.active
            ? view.formerMembers.filter((member) => member.memberId !== update.membership.memberId)
            : withFormer(view.formerMembers, update.membership),
          roster: view.roster.filter(row => row.memberId !== update.membership.memberId),
        },
        resync: false,
      };
    case "receipt": {
      const receipts = withReceipt(view.receipts, update.receipt);
      return { view: receipts === view.receipts ? view : { ...view, receipts }, resync: false };
    }
    case "plan":
      if (view.plan && view.plan.revision >= update.plan.revision) return { view, resync: false };
      return { view: { ...view, plan: update.plan }, resync: false };
    case "summary":
      if (view.epoch !== null && update.summary.epoch !== view.epoch) return { view, resync: true };
      return { view: { ...view, summary: update.summary, epoch: update.summary.epoch, status: "ready" }, resync: false };
    case "resync":
      return { view, resync: true };
  }
}

/** Board error codes after which a cursor cannot continue: the view starts over (full resync). */
export const RESYNC_CODES: ReadonlySet<string> = new Set(["cursor_expired", "epoch_mismatch", "cursor_ahead"]);

// ---- Attention ----------------------------------------------------------------------------------------------------

/** What makes an event ask for the person, most pressing first. */
export type AttentionReason = "emergency" | "blocked" | "urgent" | "ask";
const REASON_ORDER: readonly AttentionReason[] = ["emergency", "blocked", "urgent", "ask"];

export function attentionReason(event: BoardEvent): AttentionReason | null {
  if (event.kind === "emergency") return "emergency";
  if (event.kind === "blocked") return "blocked";
  if (event.urgent) return "urgent";
  if (event.kind === "ask") return "ask";
  return null;
}

/** Replies that settle what they answer: an answer, a done report or a decision reference (linked by replyTo). */
const SETTLING_KINDS: ReadonlySet<BoardEventKind> = new Set(["answer", "done", "decision_ref"]);

/** One conversation (rootEventId) that still needs the person. */
export interface AttentionItem {
  readonly rootEventId: string;
  readonly reason: AttentionReason;
  /** The newest unresolved event of the conversation: what the strip shows and links to. */
  readonly event: BoardEvent;
  readonly count: number;
  /** Every unresolved event of the conversation: what Resolve settles. */
  readonly eventIds: readonly string[];
  /** The unresolved events whose author left the board or reported done after them (never an emergency). */
  readonly staleEventIds: readonly string[];
  /** Every unresolved event is stale: the item leaves the Needs-you count and Clear all may resolve it. */
  readonly stale: boolean;
}

type AttentionView = Pick<BoardView, "events" | "receipts"> & Partial<Pick<BoardView, "members" | "formerMembers">>;

/**
 * Whether nobody can act on this event any more: its author is a member that left the board (and has no active
 * membership), or that posted done after it. Emergencies never go stale; an author the view does not know stays
 * actionable.
 */
function staleEvent(view: AttentionView, event: BoardEvent, reason: AttentionReason, lastDone: ReadonlyMap<string, number>): boolean {
  if (reason === "emergency" || event.author.kind !== "member") return false;
  const memberId = event.author.memberId;
  if ((lastDone.get(memberId) ?? 0) > event.seq) return true;
  if (view.members?.some((member) => member.memberId === memberId)) return false;
  return view.formerMembers?.some((member) => member.memberId === memberId) ?? false;
}

/**
 * Unresolved emergency, blocked, urgent and unanswered ask events, one item per conversation (rootEventId), most pressing
 * first, then newest. An event is settled by a "resolved" receipt (a "read" receipt is not resolved) or by a reply
 * (replyTo) of a settling kind. The person's own posts never ask for the person. Each event is checked for staleness
 * on its own, so one conversation can mix stale and live events.
 */
export function attentionItems(view: AttentionView): readonly AttentionItem[] {
  const settled = new Set<string>();
  const lastDone = new Map<string, number>();
  for (const event of view.events) {
    if (event.replyTo && SETTLING_KINDS.has(event.kind)) settled.add(event.replyTo);
    if (event.kind === "done" && event.author.kind === "member") lastDone.set(event.author.memberId, event.seq);
  }
  const groups = new Map<string, { reason: AttentionReason; event: BoardEvent; count: number; eventIds: string[]; staleEventIds: string[] }>();
  for (const event of view.events) {
    const reason = attentionReason(event);
    if (reason === null || event.author.kind === "person" || settled.has(event.eventId)) continue;
    const states = view.receipts.get(event.eventId);
    if (states && [...states.values()].includes("resolved")) continue;
    const stale = staleEvent(view, event, reason, lastDone);
    const group = groups.get(event.rootEventId);
    if (!group) {
      groups.set(event.rootEventId, { reason, event, count: 1, eventIds: [event.eventId], staleEventIds: stale ? [event.eventId] : [] });
      continue;
    }
    group.count += 1;
    group.eventIds.push(event.eventId);
    if (stale) group.staleEventIds.push(event.eventId);
    if (REASON_ORDER.indexOf(reason) < REASON_ORDER.indexOf(group.reason)) group.reason = reason;
    if (event.seq > group.event.seq) group.event = event;
  }
  return [...groups].map(([rootEventId, group]) => ({ rootEventId, ...group, stale: group.staleEventIds.length === group.eventIds.length }))
    .sort((a, b) => REASON_ORDER.indexOf(a.reason) - REASON_ORDER.indexOf(b.reason) || b.event.seq - a.event.seq);
}

/** The items the person can still act on: what the Needs-you count, badge, tabs and outcomes count. */
export const actionableAttention = <T extends AttentionItem>(items: readonly T[]): readonly T[] => items.filter((item) => !item.stale);

// ---- Timeline -----------------------------------------------------------------------------------------------------

/** Consecutive events of one author within this window read as one group. */
export const GROUP_WINDOW_MS = 7 * 60_000;

export const authorKey = (event: BoardEvent): string =>
  event.author.kind === "member" ? "member:" + event.author.memberId : event.author.kind;

export interface EventGroup {
  readonly key: string;
  readonly author: BoardEvent["author"];
  readonly events: readonly BoardEvent[];
}

/** Author/turn grouping: same author, no gap above GROUP_WINDOW_MS, and never across the frozen "new" divider. */
export function groupEvents(events: readonly BoardEvent[], frozenSeq: number | null): readonly EventGroup[] {
  const groups: { key: string; author: BoardEvent["author"]; events: BoardEvent[] }[] = [];
  for (const event of events) {
    const last = groups.at(-1);
    const prev = last?.events.at(-1);
    const crossesDivider = frozenSeq !== null && prev !== undefined && prev.seq <= frozenSeq && event.seq > frozenSeq;
    const near = prev !== undefined && Date.parse(event.createdAt) - Date.parse(prev.createdAt) <= GROUP_WINDOW_MS;
    if (last && prev && !crossesDivider && near && authorKey(prev) === authorKey(event)) last.events.push(event);
    else groups.push({ key: "seq:" + event.seq, author: event.author, events: [event] });
  }
  return groups;
}

/** The furthest delivery state across an event's recipients ("posted" when no receipt arrived yet). */
export function deliveryOf(view: Pick<BoardView, "receipts">, event: BoardEvent): BoardDeliveryState {
  const states = view.receipts.get(event.eventId);
  if (!states || states.size === 0) return "posted";
  let best = 0;
  for (const state of states.values()) best = Math.max(best, stepOf(state));
  return DELIVERY_STEPS[best] ?? "posted";
}

/** Seq of the first event after the frozen read position, or null when nothing newer is shown. */
export function firstNewSeq(events: readonly BoardEvent[], frozenSeq: number | null): number | null {
  if (frozenSeq === null) return null;
  return events.find((event) => event.seq > frozenSeq)?.seq ?? null;
}

/** "#12" references in plain text, for BoardSeqLink. Only digits after a hash at a word start count. */
export function splitSeqRefs(text: string): readonly (string | number)[] {
  const parts: (string | number)[] = [];
  let at = 0;
  for (const match of text.matchAll(/(^|[^\w#])#(\d{1,9})\b/g)) {
    const start = (match.index ?? 0) + (match[1]?.length ?? 0);
    if (start > at) parts.push(text.slice(at, start));
    parts.push(Number(match[2]));
    at = start + 1 + (match[2]?.length ?? 0);
  }
  if (at < text.length) parts.push(text.slice(at));
  return parts;
}

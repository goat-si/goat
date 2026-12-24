// Pure presentation helpers for the thread board overview: human-readable member labels,
// outcome tag splitting, active-first member ordering, and per-author attention folding so
// stale repeated alerts never bury Outcomes and Members below the fold.
import { threadKey } from "../host/threadIdentity.ts";
import type { BoardChannel, BoardEvent, BoardMembership, BoardOutcome, BoardRosterEntry, MachineRef, ThreadCard } from "@goat2/contracts-rs";
import type { AttentionItem, ShownAttention } from "../features/board/index.ts";

const eventAuthorKey = (event: BoardEvent): string =>
  event.author.kind === "member" ? `member:${event.author.memberId}` : event.author.kind;

/** A raw thread (`thr_`) or board member (`bmb_`) id: shown shortened, with the full id as a tooltip. */
const RAW_THREAD_ID_RE = /^(thr|bmb)_[0-9a-f]{12,}$/i;
const LEADING_OUTCOME_TAG_RE = /^\[([^\[\]]{1,28})\]\s+(.+)$/s;

/** Maximum primary attention rows shown before the "Show N more" fold. */
export const ATTENTION_VISIBLE_CAP = 3;

/** Resolve a member's ThreadCard by direct key first, then by matching card.id (scoped remote keys). */
export function resolveMemberCard(
  cards: Readonly<Record<string, ThreadCard>>,
  threadKey: string,
): ThreadCard | undefined {
  const direct = cards[threadKey];
  if (direct) return direct;
  for (const card of Object.values(cards)) {
    if (!card.machine && card.id === threadKey) return card;
  }
  return undefined;
}

/** Compact a raw `thr_<hex>` or `bmb_<hex>` identifier into `thr_04b1…4a64`; leave readable ids intact. */
export function formatMemberFallback(threadKey: string): string {
  if (!RAW_THREAD_ID_RE.test(threadKey)) return threadKey;
  return `${threadKey.slice(0, 8)}\u2026${threadKey.slice(-4)}`;
}

export interface ResolvedMemberLabel {
  readonly label: string;
  readonly rawTitle: string | undefined;
  readonly isFallbackId: boolean;
}

/**
 * Human-readable display label for a board member, a departed one included: the thread's title, then its board
 * alias, then the shortened id (full id as a tooltip).
 */
export function resolveMemberLabel(
  cards: Readonly<Record<string, ThreadCard>>,
  member: Pick<BoardMembership, "threadKey"> & Partial<Pick<BoardMembership, "alias" | "origin">>,
  machine?: MachineRef | null,
): ResolvedMemberLabel {
  const card = resolveMemberCard(cards, threadKey(member.threadKey, machine));
  const title = card?.title?.trim();
  if (title) return { label: title, rawTitle: undefined, isFallbackId: false };
  const alias = member.origin !== "owner" ? member.alias?.replace(/^@/, "").trim() : undefined;
  if (alias) return { label: "@" + alias, rawTitle: member.threadKey, isFallbackId: false };
  const compact = formatMemberFallback(member.threadKey);
  const abbreviated = compact !== member.threadKey;
  return {
    label: compact,
    rawTitle: abbreviated ? member.threadKey : undefined,
    isFallbackId: abbreviated,
  };
}

/** Split an optional leading `[tag]` prefix from outcome text for pill styling without losing text. */
export function splitOutcomeTag(text: string): { readonly tag: string | null; readonly body: string } {
  const trimmed = text.trim();
  const match = LEADING_OUTCOME_TAG_RE.exec(trimmed);
  if (!match?.[1] || !match[2]) return { tag: null, body: text };
  return { tag: match[1].trim(), body: match[2].trim() };
}

export interface PartitionedAttention {
  readonly primary: readonly ShownAttention[];
  readonly overflow: readonly ShownAttention[];
  /** Extra older unresolved items from the same author collapsed behind the primary row. */
  readonly extraByRoot: ReadonlyMap<string, number>;
}

/**
 * Keeps the most pressing / newest unresolved item per author at the top (capped at `visibleCap`),
 * tucking older repeated alerts from the same author and excess items into `overflow` so the user
 * can expand them on demand without losing Outcomes and Members below the fold.
 */
export function partitionAttentionItems(
  items: readonly ShownAttention[],
  visibleCap: number = ATTENTION_VISIBLE_CAP,
): PartitionedAttention {
  if (items.length <= 1) {
    return { primary: items, overflow: [], extraByRoot: new Map() };
  }
  const latestByAuthor = new Map<string, ShownAttention>();
  const extraCountByAuthor = new Map<string, number>();
  const primaryCandidates: ShownAttention[] = [];
  const superseded: ShownAttention[] = [];

  for (const item of items) {
    const key = eventAuthorKey(item.event);
    if (!latestByAuthor.has(key)) {
      latestByAuthor.set(key, item);
      primaryCandidates.push(item);
    } else {
      extraCountByAuthor.set(key, (extraCountByAuthor.get(key) ?? 0) + 1);
      superseded.push(item);
    }
  }

  const primary = primaryCandidates.slice(0, Math.max(1, visibleCap));
  const excessPrimary = primaryCandidates.slice(Math.max(1, visibleCap));
  const overflow = [...excessPrimary, ...superseded];
  const extraByRoot = new Map<string, number>();
  for (const item of primary) {
    const extra = extraCountByAuthor.get(eventAuthorKey(item.event)) ?? 0;
    if (extra > 0) extraByRoot.set(item.rootEventId, extra);
  }
  return { primary, overflow, extraByRoot };
}

/** Sort board members so active runs come first, then owner, then idle (preserving arrival order). */
export function sortBoardMembers(
  members: readonly BoardMembership[],
  cards: Readonly<Record<string, ThreadCard>>,
  machine?: MachineRef | null,
): readonly BoardMembership[] {
  const rank = (member: BoardMembership): number => {
    const card = resolveMemberCard(cards, threadKey(member.threadKey, machine));
    if (resolveMemberStatus(member, undefined, card) === "working") return 0;
    if (member.origin === "owner") return 1;
    return 2;
  };
  return members
    .map((member, index) => ({ member, index, rank: rank(member) }))
    .sort((a, b) => a.rank - b.rank || a.index - b.index)
    .map((entry) => entry.member);
}

export function resolveMemberStatus(member: BoardMembership, row?: BoardRosterEntry, card?: ThreadCard) {
  const status = row?.status ?? member.status;
  if (status === "done") return "done";
  if ((row?.muted ?? member.muted) || status === "muted") return "muted";
  return card?.activeRunId || status === "working" ? "working" : "waiting";
}

export function resolveMemberAlias(member: BoardMembership, row?: BoardRosterEntry) {
  const alias = row?.alias ?? member.alias;
  return member.origin === "owner" ? "@owner" : alias ? "@" + alias.replace(/^@/, "") : null;
}

export function boardHasMultipleHosts(members: readonly BoardMembership[], roster: readonly BoardRosterEntry[]) {
  return [...members, ...roster].some(member => member.active && Boolean(member.hostName));
}

const danger = (item: AttentionItem) => item.reason === "blocked" || item.reason === "emergency";
export const eventChannel = (event: BoardEvent) => event.channel || "main";

export function projectChannelTabs(channels: readonly BoardChannel[], events: readonly BoardEvent[], attention: readonly AttentionItem[], frozenSeq: number | null, allLabel: string) {
  const tab = (id: string, archived = false) => {
    const matches = (event: BoardEvent) => id === "all" || eventChannel(event) === id;
    const rows = events.filter(matches);
    const pending = attention.filter(item => matches(item.event));
    return {
      id, label: id === "all" ? allLabel : "#" + id, archived, eventCount: rows.length,
      unreadCount: frozenSeq === null ? 0 : rows.filter(event => event.seq > frozenSeq).length,
      attentionCount: pending.length, hasDanger: pending.some(danger),
    };
  };
  const extra = channels.filter(channel => channel.name !== "main").sort((a, b) => Date.parse(a.createdAt) - Date.parse(b.createdAt));
  return [tab("all"), tab("main"), ...extra.map(channel => tab(channel.name, channel.archived))];
}

export interface OutcomeSummary {
  status: "needs_you" | "working" | "done" | "waiting";
  latestSeq: number | null;
  channel: string | null;
  hostNames: string[];
  isBlocked: boolean;
}

export function projectOutcomeSummaries(
  outcomes: readonly BoardOutcome[], events: readonly BoardEvent[], attention: readonly AttentionItem[],
  members: readonly BoardMembership[], cards: Readonly<Record<string, ThreadCard>>,
  machine?: MachineRef | null,
): OutcomeSummary[] {
  return outcomes.map(outcome => {
    const channel = outcome.channel?.replace(/^#/, "") ?? null;
    const assigned = members.filter(member => member.active && outcome.members?.some(id =>
      id === member.memberId || id === member.threadKey || id === resolveMemberAlias(member) ||
      id.replace(/^@/, "") === member.alias));
    const linked = (event: BoardEvent) => event.outcomeId !== undefined
      ? event.outcomeId === outcome.id : !event.system && channel === eventChannel(event);
    const latest = events.findLast(linked);
    const pending = attention.filter(item => linked(item.event));
    const working = assigned.some(member => resolveMemberStatus(member, undefined, resolveMemberCard(cards, threadKey(member.threadKey, machine))) === "working");
    return {
      status: pending.length ? "needs_you" : latest?.kind === "done" ? "done" :
        working || latest?.kind === "progress" ? "working" : "waiting",
      latestSeq: latest?.seq ?? null, channel, isBlocked: pending.some(danger),
      hostNames: [...new Set(assigned.flatMap(member => member.hostName ? [member.hostName] : []))].sort(),
    };
  });
}

// Pure presentation helpers for the thread board overview: human-readable member labels,
// outcome tag splitting, active-first member ordering, and per-author attention folding so
// stale repeated alerts never bury Outcomes and Members below the fold.
import { threadKey } from "../host/threadIdentity.ts";
import type { MachineRef, BoardEvent, BoardMembership, ThreadCard } from "@goat2/contracts-rs";
import type { ShownAttention } from "../features/board/index.ts";

const eventAuthorKey = (event: BoardEvent): string =>
  event.author.kind === "member" ? `member:${event.author.memberId}` : event.author.kind;

const RAW_THREAD_ID_RE = /^thr_[0-9a-f]{12,}$/i;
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

/** Compact a raw 36-char `thr_<hex>` identifier into `thr_04b1…4a64`; leave readable ids intact. */
export function formatMemberFallback(threadKey: string): string {
  if (!RAW_THREAD_ID_RE.test(threadKey)) return threadKey;
  return `${threadKey.slice(0, 8)}\u2026${threadKey.slice(-4)}`;
}

export interface ResolvedMemberLabel {
  readonly label: string;
  readonly rawTitle: string | undefined;
  readonly isFallbackId: boolean;
}

/** Human-readable display label for a board member with tooltip fallback when abbreviated. */
export function resolveMemberLabel(
  cards: Readonly<Record<string, ThreadCard>>,
  member: Pick<BoardMembership, "threadKey">,
  machine?: MachineRef | null,
): ResolvedMemberLabel {
  const card = resolveMemberCard(cards, threadKey(member.threadKey, machine));
  const title = card?.title?.trim();
  if (title) return { label: title, rawTitle: undefined, isFallbackId: false };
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
    if (card?.activeRunId) return 0;
    if (member.origin === "owner") return 1;
    return 2;
  };
  return members
    .map((member, index) => ({ member, index, rank: rank(member) }))
    .sort((a, b) => a.rank - b.rank || a.index - b.index)
    .map((entry) => entry.member);
}

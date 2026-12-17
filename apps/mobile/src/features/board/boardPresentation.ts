import type {
  BoardAttentionItem, BoardAttentionKind, BoardAuthor, BoardPatch, BoardMemberRow,
  BoardOutcome,
  BoardSummaryView,
} from "../../connection/board-core";

export const boardReadOnly = (summary: Pick<BoardSummaryView, "readOnly" | "tombstoned">) =>
  summary.readOnly || summary.tombstoned;
export const visibleOutcomes = (outcomes: ReadonlyArray<BoardOutcome>, expanded: boolean) =>
  expanded ? outcomes : outcomes.slice(0, 3);
export const boardSplit = (width: number) => width >= 700;
/**
 * The steer and live-work footer under the side-by-side panes: up to 240, but never more than 40% of
 * the split, so a short landscape window (or one shortened by the keyboard) keeps the panes readable.
 */
export const boardFooterMaxHeight = (splitHeight: number) =>
  splitHeight > 0 ? Math.min(240, Math.round(splitHeight * 0.4)) : 240;
export const memberDisplay = (id: string, title?: string | null) => title || id.slice(0, 12);

const RAW_ID = /^(thr|bmb)_[0-9a-f]{12,}$/i;
/** A raw `thr_`/`bmb_` id shortened to `bmb_e4c0…1f2a`; readable ids stay as they are. */
export const shortBoardId = (id: string) => (RAW_ID.test(id) ? `${id.slice(0, 8)}\u2026${id.slice(-4)}` : id);
/** A member's name, a departed one included: its thread title, then its board alias, then a short id. */
export function memberLabel(member: BoardMemberRow | undefined, memberId: string, title?: string | null): string {
  if (title) return title;
  const alias = member && member.origin !== "owner" ? member.alias?.replace(/^@/, "").trim() : undefined;
  if (alias) return "@" + alias;
  return shortBoardId(member?.threadKey ?? memberId);
}

/** One Needs-you conversation as the sheet shows it, judged the way the web board does (boardModel.ts). */
export interface MobileAttentionItem {
  readonly item: BoardAttentionItem;
  /** Every unresolved event of the conversation: what Resolve settles. */
  readonly eventIds: ReadonlyArray<string>;
  /** Events whose author left the board or reported done after them (never an emergency): what Clear all settles. */
  readonly staleEventIds: ReadonlyArray<string>;
  readonly stale: boolean;
  /** Author of the newest unresolved event. */
  readonly author?: BoardAuthor;
  readonly presence: "active" | "departed" | "unknown";
}

export function mobileAttention(patch: Pick<BoardPatch, "attention" | "events" | "members">): ReadonlyArray<MobileAttentionItem> {
  const lastDone = new Map<string, number>();
  for (const event of patch.events) {
    if (event.kind === "done" && event.author.type === "member") lastDone.set(event.author.memberId, event.seq);
  }
  const presence = (author?: BoardAuthor): MobileAttentionItem["presence"] => {
    if (author?.type !== "member") return "unknown";
    const rows = patch.members.filter(member => member.memberId === author.memberId);
    return rows.some(member => member.active) ? "active" : rows.length ? "departed" : "unknown";
  };
  return patch.attention.map(item => {
    const staleEventIds = item.entries.filter(entry =>
      entry.kind !== "emergency" && entry.author.type === "member" &&
      ((lastDone.get(entry.author.memberId) ?? 0) > entry.seq || presence(entry.author) === "departed"),
    ).map(entry => entry.eventId);
    const author = item.entries[item.entries.length - 1]?.author;
    return {
      item, eventIds: item.entries.map(entry => entry.eventId), staleEventIds,
      stale: item.entries.length > 0 && staleEventIds.length === item.entries.length,
      ...(author ? { author } : {}), presence: presence(author),
    };
  });
}

/** What the person can still act on: the board entry's "needs you" count. */
export const actionableAttentionCount = (patch: Pick<BoardPatch, "attention" | "events" | "members">) =>
  mobileAttention(patch).filter(entry => !entry.stale).length;
export const seqLabel = (seq: number) => `#${seq}`;
export const attentionSymbol = (kind: BoardAttentionKind) =>
  kind === "ask" ? "questionmark.circle" : "exclamationmark.circle";

export function mobileChannelTabs(patch: BoardPatch) {
  const channels = (patch.channels ?? []).filter(row => row.name !== "main")
    .sort((a, b) => Date.parse(a.createdAt) - Date.parse(b.createdAt));
  if (!channels.length) return [];
  const main = patch.events.filter(event => (event.channel || "main") === "main");
  const mainIds = new Set(main.map(event => event.eventId));
  // Stale items (authors left or finished) never count as needing the person.
  const live = mobileAttention(patch).filter(entry => !entry.stale).map(entry => entry.item);
  return [
    { name: "all", eventCount: patch.events.length, attentionCount: live.length },
    { name: "main", eventCount: main.length, attentionCount: live.filter(item => item.entries.some(entry => mainIds.has(entry.eventId))).length },
    ...channels,
  ];
}
export const mobileAlias = (member: BoardMemberRow) => member.origin === "owner" ? "@owner" :
  member.alias ? "@" + member.alias.replace(/^@/, "") : null;
export const mobileMemberStatus = (member: BoardMemberRow) => member.status === "done" ? "done" :
  member.muted ? "muted" : member.status ?? "waiting";
export const mobileChannelForJump = (patch: BoardPatch, selected: string, seq: number) =>
  (patch.events.find(event => event.seq === seq)?.channel || "main") === selected ? selected : "all";

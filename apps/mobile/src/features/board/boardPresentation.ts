import type {
  BoardAttentionKind, BoardPatch, BoardMemberRow,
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
export const seqLabel = (seq: number) => `#${seq}`;
export const attentionSymbol = (kind: BoardAttentionKind) =>
  kind === "ask" ? "questionmark.circle" : "exclamationmark.circle";

export function mobileChannelTabs(patch: BoardPatch) {
  const channels = (patch.channels ?? []).filter(row => row.name !== "main")
    .sort((a, b) => Date.parse(a.createdAt) - Date.parse(b.createdAt));
  if (!channels.length) return [];
  const main = patch.events.filter(event => (event.channel || "main") === "main");
  const mainIds = new Set(main.map(event => event.eventId));
  return [
    { name: "all", eventCount: patch.events.length, attentionCount: patch.summary.attentionCount },
    { name: "main", eventCount: main.length, attentionCount: patch.attention.filter(item => item.entries.some(entry => mainIds.has(entry.eventId))).length },
    ...channels,
  ];
}
export const mobileAlias = (member: BoardMemberRow) => member.origin === "owner" ? "@owner" :
  member.alias ? "@" + member.alias.replace(/^@/, "") : null;
export const mobileMemberStatus = (member: BoardMemberRow) => member.status === "done" ? "done" :
  member.muted ? "muted" : member.status ?? "waiting";
export const mobileChannelForJump = (patch: BoardPatch, selected: string, seq: number) =>
  (patch.events.find(event => event.seq === seq)?.channel || "main") === selected ? selected : "all";

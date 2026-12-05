// Bot chat rows (owner 2026-11-30, after Neon's BotChat on V1ThreadTimeline, 2d556806df7): the bot chat shows messages and
// decision items only; worker threads live in the right panel (Tasks), and tool work, thinking and folds stay in the thread
// view. Passed as V1ThreadTimeline's rowsFilter (the owner's one recorded MessagesTimeline exception), so the lifted
// timeline still derives every row as v1 does and only the bot chat leaves some out.
//
// Kept: messages (the person's, the bot's, sent messages), the answer's meta row, pages the bot made
// for the person (html-render, mcp-app), v1's standalone events except thread cards (a stopped run's "Run interrupted" with
// its reason, an engine error, a secret request), and the single-entry work rows v1 emits on their own for the person
// (MessagesTimeline.logic.ts ~1611-1628: system notices such as routine runs and "Asked: ... · waiting", notifications,
// errors, answered questions). Left out: coding-thread live working rows (BotChat mounts BotLiveStatusFooter instead),
// tool work groups, thinking, turn and attempt folds, thread cards, subagent and fork
// events, provider context handoffs (engine plumbing: "codex → claude"), proposed plans, viewed images, context compaction
// and the other coding-only rows. The person's own handoff asks (human_handoff) and secret requests stay: they are decisions.

const BOT_CHAT_ROW_KINDS = new Set(["message", "sent-message", "assistant-meta", "html-render", "mcp-app"]);
/** Standalone events that are threads (the right panel lists them) or engine plumbing (the thread view shows them). */
const THREAD_EVENT_TYPES = new Set(["subagent", "fork", "handoff"]);
const PERSON_FACING_WORK_TYPES = new Set(["system_notice", "notification", "error"]);

interface WorkEntry {
  readonly itemType?: string;
  readonly tone?: string;
  readonly sourceActivityKind?: string;
  readonly questionAnswer?: unknown;
}

function personFacingWork(row: { readonly kind: string }): boolean {
  const entries = (row as { readonly groupedEntries?: ReadonlyArray<WorkEntry> }).groupedEntries ?? [];
  return entries.length === 1 && entries.every((entry) =>
    (entry.itemType !== undefined && PERSON_FACING_WORK_TYPES.has(entry.itemType)) || entry.tone === "error" ||
    entry.sourceActivityKind === "runtime.error" || entry.questionAnswer !== undefined);
}

function personFacingEvent(row: { readonly kind: string }): boolean {
  const type = (row as { readonly projectedItem?: { readonly item?: { readonly type?: string } } }).projectedItem?.item?.type;
  return type === undefined || !THREAD_EVENT_TYPES.has(type);
}

/** The rows the bot chat shows, in v1's order; the same array when nothing is left out. */
export function botChatRows<R extends { readonly kind: string; readonly id: string }>(rows: R[]): R[] {
  const kept = rows.filter((row) =>
    BOT_CHAT_ROW_KINDS.has(row.kind) ||
    (row.kind === "work" && personFacingWork(row)) || (row.kind === "event" && personFacingEvent(row)));
  return kept.length === rows.length ? rows : kept;
}

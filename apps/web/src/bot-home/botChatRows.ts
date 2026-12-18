import { botInputNotice } from "@goat2/client/bot-input-notice";

// Bot chat rows (owner 2026-11-30, after Neon's BotChat on V1ThreadTimeline, 2d556806df7): the bot chat shows messages and
// decision items only; worker threads live in the right panel (Tasks), and tool work, thinking and folds stay in the thread
// view. Passed as V1ThreadTimeline's rowsFilter (the owner's one recorded MessagesTimeline exception), so the lifted
// timeline still derives every row as v1 does and only the bot chat leaves some out.
//
// Kept: messages (the person's, the bot's, sent messages), the answer's meta row, pages the bot made
// for the person (html-render, mcp-app), the artifacts a turn made (artifact-cards: the chip that opens one, owner
// 2026-12-12), v1's standalone events except thread cards (a stopped run's "Run interrupted" with
// its reason, an engine error, a secret request), and only the person-facing single-entry work rows
// (errors, the person's own answered/pending asks, and explicit session-reset dividers).
// Left out: coding-thread live working rows (BotChat mounts BotLiveStatusFooter instead), tool work groups,
// thinking, turn and attempt folds, thread cards, subagent and fork events, provider context handoffs
// (engine plumbing: "codex → claude"), proposed plans, viewed images, context compaction, cross-thread relay
// notices ("Update from another thread", <remote_reports>, delegated wakes), watchdog/work-queue system wakes
// ([GOAT watchdog: ...], user.notified watchdog/routine lines), and routine/background notifications (those live
// in the right sidebar / inspector and BotStallDock).
//
// Standalone events are kept by name (owner 2026-12-10, pure bot chat): a stopped run's end, an engine error and the person's
// own decisions (a handoff ask, a secret request). Any other event type, including one a newer host adds before this list
// knows it, stays in the thread view, so tool and engine plumbing never reaches the bot chat by default.

const BOT_CHAT_ROW_KINDS = new Set(["message", "sent-message", "assistant-meta", "html-render", "mcp-app", "artifact-cards"]);
/** Standalone events the person acts on or must see: a run's end, an engine error, a handoff ask, a secret request. */
const PERSON_FACING_EVENT_TYPES = new Set(["run_interrupt_result", "error", "human_handoff", "secret_request"]);
/** System notices that represent the person's own decision/ask status or an explicit session reset divider. */
const PERSON_FACING_NOTICE_PREFIXES = ["ask:", "decision-answer:", "session_cleared:"] as const;
const WATCHDOG_OR_QUEUE_TEXT = /^\[GOAT (?:watchdog: [A-Z0-9_]+|work queue)\b/;

interface WorkEntry {
  readonly id?: string;
  readonly itemType?: string;
  readonly tone?: string;
  readonly sourceActivityKind?: string;
  readonly questionAnswer?: unknown;
  readonly label?: string;
  readonly structuredPayload?: { readonly source?: { readonly kind?: string }; readonly message?: unknown };
}

interface MessageFields {
  readonly role?: string;
  readonly text?: string;
  readonly createdBy?: string;
  readonly creationSource?: string;
  readonly senderThreadId?: string;
}

// Internal inputs (system/watchdog wakes, child reports, cross-thread relays) may be queued or starting before reaching the timeline.
export function isBotChatDraft(input: import("@goat2/contracts-rs").QueuedInput) {
  const source = input.source.kind;
  if (source === "system" || source === "child") return false;
  const createdBy = input.createdBy ?? "user";
  if (createdBy === "system" || createdBy === "agent") return false;
  return botInputNotice({ ...input, createdBy }) === null;
}

/** A message another thread or internal system/watchdog sent the bot (never the person's own chat message). */
function fromAnotherThread(row: { readonly kind: string }): boolean {
  if (row.kind !== "message") return false;
  const message = (row as { readonly message?: MessageFields }).message;
  if (message?.role !== "user") return false;
  if (message.createdBy === "system" || message.createdBy === "agent") return true;
  const text = message.text ?? "";
  if (botInputNotice({ ...message, text }) !== null) return true;
  const humanMessage = message.createdBy === "user" && message.creationSource !== "provider";
  return !humanMessage && WATCHDOG_OR_QUEUE_TEXT.test(text.trim());
}

function isPersonFacingNoticeId(id: string | undefined): boolean {
  return id !== undefined && PERSON_FACING_NOTICE_PREFIXES.some((prefix) => id.startsWith(prefix));
}

function personFacingWork(row: { readonly kind: string }): boolean {
  const entries = (row as { readonly groupedEntries?: ReadonlyArray<WorkEntry> }).groupedEntries ?? [];
  return entries.length === 1 && entries.every((entry) =>
    entry.itemType === "error" ||
    entry.tone === "error" ||
    entry.sourceActivityKind === "runtime.error" ||
    entry.questionAnswer !== undefined ||
    (entry.itemType === "system_notice" && isPersonFacingNoticeId(entry.id)));
}

function personFacingEvent(row: { readonly kind: string }): boolean {
  const type = (row as { readonly projectedItem?: { readonly item?: { readonly type?: string } } }).projectedItem?.item?.type;
  return type !== undefined && PERSON_FACING_EVENT_TYPES.has(type);
}

/** The rows the bot chat shows, in v1's order; the same array when nothing is left out. */
export function botChatRows<R extends { readonly kind: string; readonly id: string }>(rows: R[]): R[] {
  const kept = rows.filter((row) =>
    (BOT_CHAT_ROW_KINDS.has(row.kind) && !fromAnotherThread(row)) ||
    (row.kind === "work" && personFacingWork(row)) || (row.kind === "event" && personFacingEvent(row)));
  return kept.length === rows.length ? rows : kept;
}

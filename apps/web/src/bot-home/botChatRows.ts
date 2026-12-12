// Bot chat rows (owner 2026-11-30, after Neon's BotChat on V1ThreadTimeline, 2d556806df7): the bot chat shows messages and
// decision items only; worker threads live in the right panel (Tasks), and tool work, thinking and folds stay in the thread
// view. Passed as V1ThreadTimeline's rowsFilter (the owner's one recorded MessagesTimeline exception), so the lifted
// timeline still derives every row as v1 does and only the bot chat leaves some out.
//
// Kept: messages (the person's, the bot's, sent messages), the answer's meta row, pages the bot made
// for the person (html-render, mcp-app), the artifacts a turn made (artifact-cards: the chip that opens one, owner
// 2026-12-12), v1's standalone events except thread cards (a stopped run's "Run interrupted" with
// its reason, an engine error, a secret request), and the single-entry work rows v1 emits on their own for the person
// (MessagesTimeline.logic.ts ~1611-1628: system notices such as routine runs and "Asked: ... · waiting", notifications,
// errors, answered questions). Left out: coding-thread live working rows (BotChat mounts BotLiveStatusFooter instead),
// tool work groups, thinking, turn and attempt folds, thread cards, subagent and fork
// events, provider context handoffs (engine plumbing: "codex → claude"), proposed plans, viewed images, context compaction
// and the other coding-only rows. The person's own handoff asks (human_handoff) and secret requests stay: they are decisions.
//
// Also left out (owner 2026-12-06: "굳이 다른스레드에서 어떤 알림이 왔는지 bot에서는 보여줄 필요가 없고"): what other threads
// sent the bot, which the coding thread view draws as a "Sent from another thread" bubble: a child's or worker's report
// (an input from `from.kind: "child"`, projected with createdBy "agent"), a send that names its sender thread, the host's
// framed remote dispatch reports (`<remote_reports>`, goat2-host-core mcp/remote_dispatch.rs), a linked machine's agent
// send (a system input led by the host's "[GOAT: the agent in GOAT thread ..." sender note, core/instructions.rs
// with_message_sender_note), and the quiet "task finished" notice a child's completion wake becomes (a notification
// whose source is a delegated task). The bot's own reply about that work still shows.
//
// Standalone events are kept by name (owner 2026-12-10, pure bot chat): a stopped run's end, an engine error and the person's
// own decisions (a handoff ask, a secret request). Any other event type, including one a newer host adds before this list
// knows it, stays in the thread view, so tool and engine plumbing never reaches the bot chat by default.

const BOT_CHAT_ROW_KINDS = new Set(["message", "sent-message", "assistant-meta", "html-render", "mcp-app", "artifact-cards"]);
/** Standalone events the person acts on or must see: a run's end, an engine error, a handoff ask, a secret request. */
const PERSON_FACING_EVENT_TYPES = new Set(["run_interrupt_result", "error", "human_handoff", "secret_request"]);
const PERSON_FACING_WORK_TYPES = new Set(["system_notice", "notification", "error"]);

interface WorkEntry {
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
  readonly senderThreadId?: string;
}

/** Text openings only the host writes for what another thread sent (remote reports, an agent's cross-thread send). */
const CROSS_THREAD_OPENINGS = ["<remote_reports>", "[GOAT: the agent in GOAT thread "];

function crossThreadText(text: string | undefined): boolean {
  const start = (text ?? "").trimStart();
  return CROSS_THREAD_OPENINGS.some((opening) => start.startsWith(opening));
}

/** A message another thread sent the bot (a child's report, a cross-thread send, a remote dispatch report). */
function fromAnotherThread(row: { readonly kind: string }): boolean {
  if (row.kind !== "message") return false;
  const message = (row as { readonly message?: MessageFields }).message;
  if (message?.role !== "user") return false;
  return message.createdBy === "agent" || message.senderThreadId !== undefined || crossThreadText(message.text);
}

function crossThreadNotice(entry: WorkEntry): boolean {
  return (entry.itemType === "notification" && entry.structuredPayload?.source?.kind === "delegated_task") ||
    (entry.itemType === "system_notice" && (crossThreadText(entry.label) ||
      (typeof entry.structuredPayload?.message === "string" && crossThreadText(entry.structuredPayload.message))));
}

function personFacingWork(row: { readonly kind: string }): boolean {
  const entries = (row as { readonly groupedEntries?: ReadonlyArray<WorkEntry> }).groupedEntries ?? [];
  return entries.length === 1 && entries.every((entry) => !crossThreadNotice(entry) && (
    (entry.itemType !== undefined && PERSON_FACING_WORK_TYPES.has(entry.itemType)) || entry.tone === "error" ||
    entry.sourceActivityKind === "runtime.error" || entry.questionAnswer !== undefined));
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

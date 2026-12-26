import { botInputNotice } from "@goat2/client/bot-input-notice";
import type { BotWorkNotice } from "./botWorkNotices.ts";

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
// notices from working threads (a worker's or coding thread's message, <remote_reports>, delegated wakes),
// watchdog/work-queue system wakes
// ([GOAT watchdog: ...], user.notified watchdog/routine lines), and routine/background notifications (those live
// in the right sidebar / inspector and BotStallDock).
// A message from another bot stays (2026-12-23): bots talking to each other is part of the conversation. It shows as that
// bot's own card (CrossThreadRow.tsx), never as the person's bubble.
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

/** Whether a thread belongs to another bot than the one whose chat this is. */
export type IsPeerBotThread = (threadId: string) => boolean;

/** A message a working thread or internal system/watchdog sent the bot (never the person's own chat message). */
function fromAnotherThread(row: { readonly kind: string }, isPeerBotThread: IsPeerBotThread | undefined): boolean {
  if (row.kind !== "message") return false;
  const message = (row as { readonly message?: MessageFields }).message;
  if (message?.role !== "user") return false;
  const text = message.text ?? "";
  if (message.createdBy === "agent" && message.senderThreadId && isPeerBotThread?.(message.senderThreadId)) {
    return botInputNotice({ ...message, text })?.kind !== "update";
  }
  if (message.createdBy === "system" || message.createdBy === "agent") return true;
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

const NO_WORK: ReadonlyMap<string, BotWorkNotice> = new Map();

/** The rows the bot chat shows, in v1's order; the same array when nothing is left out. Without `isPeerBotThread` no
 * other thread's message is known to be a bot's, so none shows.
 * `group` false gives each message its own row: find steps from match to match by row.
 * `work`: the results the host wrote for the bot's workers, by message id (botWorkNotices.ts). */
export function botChatRows<R extends { readonly kind: string; readonly id: string }>(rows: R[], isPeerBotThread?: IsPeerBotThread, group = true, work = NO_WORK): R[] {
  const shown = rows.filter((row) =>
    (BOT_CHAT_ROW_KINDS.has(row.kind) && !fromAnotherThread(row, isPeerBotThread)) ||
    (row.kind === "work" && personFacingWork(row)) || (row.kind === "event" && personFacingEvent(row)));
  const kept = group && work.size > 0 ? foldWorkResults(shown, work) : shown;
  const grouped = isPeerBotThread === undefined || !group ? kept : groupPeerUpdates(kept);
  return grouped === shown && shown.length === rows.length ? rows : grouped;
}

interface PeerMessage extends MessageFields {
  readonly attachments?: ReadonlyArray<unknown>;
  readonly context?: { readonly records: ReadonlyArray<unknown> };
}
const peerGroups = new WeakMap<object, { readonly updates: ReadonlyArray<PeerMessage>; readonly row: object }>();

/** The peer message a row holds when it can join a run. Attachments, linked
 * context (each message names its own) or a status worth showing keep it on its own row. */
function peerMessageOf(row: { readonly kind: string }): PeerMessage | null {
  if (row.kind !== "message") return null;
  const { message, projectedItem } = row as { readonly message?: PeerMessage; readonly projectedItem?: { readonly item?: { readonly status?: string } } };
  const status = projectedItem?.item?.status;
  if (status !== undefined && status !== "completed" && status !== "pending" && status !== "waiting") return null;
  // Only peer bots' agent messages are left after the filter above.
  return message?.role === "user" && message.createdBy === "agent" && !message.attachments?.length && !message.context?.records.length ? message : null;
}

/** Messages one bot sent back to back become one row that opens to all of them. Anything between them ends the run, so no
 * message moves past an answer or the person's words. The row keeps its object while its messages stay the same. */
function groupPeerUpdates<R extends { readonly kind: string; readonly id: string }>(rows: R[]): R[] {
  const out: R[] = [];
  let first: { row: R; sender: string | undefined; updates: PeerMessage[] } | null = null;
  const flush = () => {
    if (first === null) return;
    const { row, updates } = first;
    first = null;
    if (updates.length === 0) return void out.push(row);
    const known = peerGroups.get(row);
    if (known && known.updates.length === updates.length && known.updates.every((update, i) => update === updates[i])) return void out.push(known.row as R);
    const next = { ...row, agentUpdates: updates };
    peerGroups.set(row, { updates, row: next });
    out.push(next);
  };
  for (const row of rows) {
    const message = peerMessageOf(row);
    if (message !== null && first !== null && (first as { sender: string | undefined }).sender === message.senderThreadId) {
      (first as { updates: PeerMessage[] }).updates.push(message);
      continue;
    }
    flush();
    if (message === null) out.push(row);
    else first = { row, sender: message.senderThreadId, updates: [] };
  }
  flush();
  return out.length === rows.length ? rows : out;
}

/** Results that follow each other become one row. Any other row between them ends it, so an answer keeps its place, and a
 * result that asks the person something keeps a row of its own. */
function foldWorkResults<R extends { readonly kind: string; readonly id: string }>(rows: R[], work: ReadonlyMap<string, BotWorkNotice>): R[] {
  const out: R[] = [];
  let results: BotWorkNotice[] = [];
  let folded = false;
  const flush = () => {
    const [first] = results;
    if (first) out.push({ kind: "bot-work", id: `bot-work:${first.messageId}`, createdAt: first.at, results } as unknown as R);
    results = [];
  };
  for (const row of rows) {
    const id = (row as { readonly message?: { readonly id?: string } }).message?.id;
    const result = id === undefined ? undefined : work.get(id);
    if (result === undefined) {
      // The bot chat hides an answer's meta row, so one between two results parts nothing.
      if (row.kind !== "assistant-meta") flush();
      out.push(row);
    } else if (row.kind === "message") {
      folded = true;
      if (result.ask !== null || results.at(-1)?.ask != null) flush();
      results.push(result);
    }
    // The meta row of a folded line goes with it.
  }
  flush();
  return folded ? out : rows;
}

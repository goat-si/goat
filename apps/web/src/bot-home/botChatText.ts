// W3-Chat S2g (Grok Bot hands-on RM-02/05/08): the text side of the bot chat polish. The bot's answers come from the
// thread log (the same lines the v1 timeline renders), so Copy, Reply and the document viewer use the answer's own
// Markdown, never text scraped back out of the rendered page.
import { stripInlineMarks } from "@goat2/client/inline-mark-text";
import { goatBotPreviewText, previewPrefix } from "@goat2/client/goat-bot-preview-text";
import { isKnownTurnItem } from "@goat2/contracts-rs";
import type { LogLine } from "../host/wire.ts";
import {
  createBotNotifyDeduper,
  createBotResultWatermarks,
  userMessageIdForRequest,
  type BotResultWatermarkSeed,
} from "../host/botNotifyDedup.ts";
import { isBotWorkingNote, isSuppressedBotAssistantReply, sanitizeBotAssistantText } from "./botReplySanitizer.ts";

export interface BotAnswer {
  /** The answer's message id; v1 rows carry it (or the item id) as data-message-id. */
  readonly key: string;
  readonly ids: readonly string[];
  readonly text: string;
  readonly at: string;
}

/** The host's own notice on a bot thread (goat2_p7_host_events S2 watchdog stall, S3 missed routine firing): a quiet
 * system line, not the bot's reply, so it is no answer and marks none of the person's messages read. */
export function isHostNotice(line: Extract<LogLine, { type: "user.notified" }>): boolean {
  return line.kind === "notice" && (line.source === "watchdog" || line.source === "routine");
}

/** Completed bot answers in log order (first completion wins the place, the latest completion the text). */
export function botAnswers(lines: readonly LogLine[] | undefined, resultSeed?: BotResultWatermarkSeed): BotAnswer[] {
  if (!lines) return [];
  const byKey = new Map<string, BotAnswer>();
  const deduper = createBotNotifyDeduper();
  const resultWatermarks = createBotResultWatermarks(resultSeed);
  for (const line of lines) {
    resultWatermarks.observe(line);
    if (line.type === "user.notified") {
      if (isHostNotice(line)) continue;
      if ((line.kind === "result" || line.kind === "ack") && isSuppressedBotAssistantReply(line.text)) continue;
      const sanitizedText = sanitizeBotAssistantText(line.text);
      if (!sanitizedText.trim()) continue;
      if (!deduper.acceptUserNotified(line.runId, line.kind, sanitizedText)) continue;
      const key = `notify:${line.seq}`;
      byKey.set(key, { key, ids: [key], text: sanitizedText, at: line.at });
      continue;
    }
    if (line.type !== "item.completed" || !isKnownTurnItem(line.item)) continue;
    const item = line.item;
    if (item.type !== "assistant_message" || item.streaming || isBotWorkingNote(item)) continue;
    if (isSuppressedBotAssistantReply(item.text)) continue;
    const sanitizedText = sanitizeBotAssistantText(item.text);
    if (!sanitizedText.trim()) continue;
    // The run's turn-closing chatter after its delivered result is not an answer (botNotifyDedup.ts).
    if (resultWatermarks.hides(line.runId)) continue;
    if (!deduper.acceptAssistantMessage(line.runId, sanitizedText)) continue;
    const key = item.messageId;
    const ids = item.id === key ? [key] : [key, item.id];
    byKey.set(key, { key, ids, text: sanitizedText, at: line.at });
  }
  return [...byKey.values()].filter((answer) => answer.text.trim().length > 0);
}

export function answerFor(answers: readonly BotAnswer[], rowMessageId: string | undefined): BotAnswer | undefined {
  if (!rowMessageId) return undefined;
  return answers.find((answer) => answer.ids.includes(rowMessageId));
}

function truncate(text: string, max: number): string {
  return text.length <= max ? text : previewPrefix(text, max).trimEnd() + "…";
}

/** The one-line name of a quoted answer for the "Replying to" chip. */
export function replyExcerpt(text: string, max = 80): string {
  return truncate(goatBotPreviewText(text), max);
}

const QUOTE_MAX = 400;

/** The opening of an answer that a reply quotes: the whole answer when short, else cut at a paragraph or a word. */
function quoteSource(text: string): string {
  const trimmed = text.trim();
  if (trimmed.length <= QUOTE_MAX) return trimmed;
  const head = trimmed.slice(0, QUOTE_MAX);
  const paragraph = head.lastIndexOf("\n\n");
  if (paragraph >= QUOTE_MAX / 2) return head.slice(0, paragraph).trimEnd() + "\n…";
  const space = head.search(/\s\S*$/);
  if (space >= QUOTE_MAX / 2) return head.slice(0, space).trimEnd() + "…";
  return head + "…";
}

/** The message as sent with a reply: the quoted opening as a Markdown blockquote, a blank line, then the message (the
 * shape v1's Reply puts in the composer, composerHandleContext.ts formatQuotedMarkdownBlock). */
export function withReplyQuote(answerText: string, message: string): string {
  const quoted = quoteSource(stripInlineMarks(answerText))
    .replace(/\r\n?/g, "\n")
    .split("\n")
    .map((line) => (line.length > 0 ? `> ${line}` : ">"))
    .join("\n");
  return `${quoted}\n\n${message}`;
}

/** Long bubbles (plain, lists, code or headings) fold in-place with "Show more". */
const LONG_BUBBLE_MIN_CHARS = 500;
const LONG_BUBBLE_MIN_LINES = 12;

const FENCE_OPEN = /^ {0,3}(`{3,}|~{3,})\s*([^\s`]*)/;
const LIVE_VISUAL_LANGS = new Set(["live-html", "chart-json", "genui", "interactive-card"]);

/**
 * Whether an answer holds a live visual: a fenced `live-html` page, `chart-json` chart, or `genui` / `interactive-card`
 * declarative card, never one quoted inside another fence.
 */
export function botBubbleHasLiveVisual(text: string): boolean {
  if (!/live-html|chart-json|genui|interactive-card/i.test(text)) return false;
  let outer: string | null = null;
  for (const line of text.split(/\r?\n/)) {
    const open = FENCE_OPEN.exec(line);
    if (outer !== null) {
      if (open?.[1] && open[1][0] === outer[0] && open[1].length >= outer.length && open[2] === "") outer = null;
      continue;
    }
    if (!open?.[1]) continue;
    if (LIVE_VISUAL_LANGS.has((open[2] ?? "").toLowerCase())) return true;
    outer = open[1];
  }
  return false;
}

export function isLongBotBubble(text: string): boolean {
  const trimmed = text.trim();
  if (!trimmed) return false;
  // A fold would clip the chart or page.
  if (botBubbleHasLiveVisual(trimmed)) return false;
  return trimmed.length > LONG_BUBBLE_MIN_CHARS || trimmed.split(/\r?\n/).length > LONG_BUBBLE_MIN_LINES;
}

/**
 * Resolves the DOM message id of the latest user message that the bot has read: covered by `run.started.inputIds`,
 * `input.delivered` (`outcome: "accepted"`), `checkpoint.fold.activeRunInputIds`, or a subsequent bot reply.
 */
export function latestReadUserMessageId(lines: readonly LogLine[] | undefined): string | null {
  return latestReadUserMessage(lines)?.messageId ?? null;
}

export interface ReadUserMessage {
  readonly messageId: string;
  /** When the person sent it (the accepting line's time); null when only a checkpoint knew the input. */
  readonly sentAt: string | null;
}

/** The latest user message the bot has read (see `latestReadUserMessageId`), with the time it was sent. */
export function latestReadUserMessage(lines: readonly LogLine[] | undefined): ReadUserMessage | null {
  if (!lines || lines.length === 0) return null;
  type Entry = { readonly inputId: string; readonly messageId: string; sentAt: string | null; read: boolean };
  const entries: Entry[] = [];
  const byInputId = new Map<string, Entry>();
  const nonUserInputIds = new Set<string>();
  const preReadInputIds = new Set<string>();

  const registerUser = (inputId: string, messageId: string, alreadyRead = false, sentAt: string | null = null) => {
    const existing = byInputId.get(inputId);
    if (existing) {
      if (alreadyRead) existing.read = true;
      existing.sentAt ??= sentAt;
      return existing;
    }
    const entry: Entry = { inputId, messageId, sentAt, read: alreadyRead || preReadInputIds.has(inputId) };
    entries.push(entry);
    byInputId.set(inputId, entry);
    return entry;
  };

  const markRead = (inputId: string) => {
    if (nonUserInputIds.has(inputId)) return;
    const entry = byInputId.get(inputId);
    if (entry) entry.read = true;
    else preReadInputIds.add(inputId);
  };

  for (const line of lines) {
    switch (line.type) {
      case "checkpoint": {
        for (const q of line.fold.queuedInputs) {
          if (q.source.kind === "user") registerUser(q.inputId, q.inputId);
          else nonUserInputIds.add(q.inputId);
        }
        for (const q of line.fold.steeredInputs ?? []) {
          if (q.source.kind === "user") registerUser(q.inputId, q.inputId, true);
          else nonUserInputIds.add(q.inputId);
        }
        for (const id of line.fold.activeRunInputIds) {
          if (nonUserInputIds.has(id)) continue;
          const existing = byInputId.get(id);
          if (existing) existing.read = true;
          else registerUser(id, id, true);
        }
        break;
      }
      case "input.accepted": {
        if (line.from.kind === "user") {
          const messageId = line.clientRequestId ? userMessageIdForRequest(line.clientRequestId) : line.inputId;
          registerUser(line.inputId, messageId, false, line.at);
        } else {
          nonUserInputIds.add(line.inputId);
        }
        break;
      }
      case "input.changed": {
        if (line.cancelled) {
          const removed = byInputId.get(line.inputId);
          if (removed) {
            byInputId.delete(line.inputId);
            const idx = entries.indexOf(removed);
            if (idx >= 0) entries.splice(idx, 1);
          }
        }
        break;
      }
      case "run.started": {
        for (const id of line.inputIds) markRead(id);
        break;
      }
      case "input.delivered": {
        if (line.outcome === "accepted") markRead(line.inputId);
        break;
      }
      case "user.notified": {
        if (line.text.trim().length > 0 && !isHostNotice(line)) {
          for (const entry of entries) entry.read = true;
        }
        break;
      }
      case "item.completed": {
        if (!isKnownTurnItem(line.item)) break;
        if (line.item.type === "user_message") {
          if (line.item.createdBy === "agent" || line.item.createdBy === "system") break;
          const existing = byInputId.get(line.item.messageId);
          if (!existing) registerUser(line.item.messageId, line.item.messageId, false, line.at);
        } else if (line.item.type === "assistant_message" && !line.item.streaming && line.item.text.trim().length > 0) {
          for (const entry of entries) entry.read = true;
        }
        break;
      }
      default:
        break;
    }
  }

  for (let i = entries.length - 1; i >= 0; i--) {
    const entry = entries[i];
    if (entry?.read) return { messageId: entry.messageId, sentAt: entry.sentAt };
  }
  return null;
}

/** True when a bot thread log already has visible conversational activity (never treat an active thread as empty). */
export function hasVisibleBotChatActivity(
  lines: readonly LogLine[] | undefined,
  streaming: Readonly<Record<string, string>> | undefined,
  runningItems: Readonly<Record<string, unknown>> | undefined,
): boolean {
  if (streaming && Object.keys(streaming).length > 0) return true;
  if (runningItems && Object.keys(runningItems).length > 0) return true;
  if (!lines || lines.length === 0) return false;
  for (const line of lines) {
    if (
      line.type === "input.accepted" ||
      line.type === "run.started" ||
      line.type === "request.opened" ||
      line.type === "session.cleared"
    ) {
      return true;
    }
    if (line.type === "user.notified" && line.text.trim().length > 0) return true;
    if (line.type === "item.completed" && isKnownTurnItem(line.item)) {
      if (line.item.type === "user_message" || line.item.type === "assistant_message") return true;
    }
  }
  return false;
}

/** Cell text on one line: tabs and line breaks would split a spreadsheet cell, so they become single spaces. */
function cellText(cell: Element): string {
  const clone = cell.cloneNode(true) as Element;
  for (const br of clone.querySelectorAll("br")) br.replaceWith(" ");
  return (clone.textContent ?? "").replace(/\s+/g, " ").trim();
}

/** A rendered table as tab-separated lines, the format Excel, Sheets and Notion paste as cells. */
export function tableToTsv(table: HTMLTableElement): string {
  const lines: string[] = [];
  for (const tr of table.rows) {
    const cells: string[] = [];
    for (const cell of tr.cells) {
      cells.push(cellText(cell));
      for (let extra = 1; extra < cell.colSpan; extra++) cells.push("");
    }
    lines.push(cells.join("\t"));
  }
  return lines.join("\n");
}

export { localizeAskAnswer } from "../i18n/askAnswerText.ts";

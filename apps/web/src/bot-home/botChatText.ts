// W3-Chat S2g (Grok Bot hands-on RM-02/05/08): the text side of the bot chat polish. The bot's answers come from the
// thread log (the same lines the v1 timeline renders), so Copy, Reply and the document viewer use the answer's own
// Markdown, never text scraped back out of the rendered page.
import { isKnownTurnItem } from "@goat2/contracts-rs";
import type { LogLine } from "../host/wire.ts";
import { createBotNotifyDeduper, userMessageIdForRequest } from "../host/botNotifyDedup.ts";

export interface BotAnswer {
  /** The answer's message id; v1 rows carry it (or the item id) as data-message-id. */
  readonly key: string;
  readonly ids: readonly string[];
  readonly text: string;
}

/** Completed bot answers in log order (first completion wins the place, the latest completion the text). */
export function botAnswers(lines: readonly LogLine[] | undefined): BotAnswer[] {
  if (!lines) return [];
  const byKey = new Map<string, BotAnswer>();
  const deduper = createBotNotifyDeduper();
  for (const line of lines) {
    if (line.type === "user.notified") {
      if (!deduper.acceptUserNotified(line.runId, line.kind, line.text)) continue;
      const key = `notify:${line.seq}`;
      byKey.set(key, { key, ids: [key], text: line.text });
      continue;
    }
    if (line.type !== "item.completed" || !isKnownTurnItem(line.item)) continue;
    const item = line.item;
    if (item.type !== "assistant_message" || item.streaming) continue;
    if (!deduper.acceptAssistantMessage(line.runId, item.text)) continue;
    const key = item.messageId;
    const ids = item.id === key ? [key] : [key, item.id];
    byKey.set(key, { key, ids, text: item.text });
  }
  return [...byKey.values()].filter((answer) => answer.text.trim().length > 0);
}

export function answerFor(answers: readonly BotAnswer[], rowMessageId: string | undefined): BotAnswer | undefined {
  if (!rowMessageId) return undefined;
  return answers.find((answer) => answer.ids.includes(rowMessageId));
}

/** Markdown reduced to plain words on one line (headings, emphasis, code ticks, links, quote and list marks dropped). */
function plainLine(markdown: string): string {
  return markdown
    .replace(/```[^\n]*\n?/g, " ")
    .replace(/!?\[([^\]]*)\]\([^)]*\)/g, "$1")
    .replace(/^\s{0,3}(#{1,6}\s+|>\s?|[-*+]\s+|\d+[.)]\s+)/gm, "")
    .replace(/\*\*|__|~~|[*`]/g, "")
    .replace(/\|/g, " ")
    .replace(/\s+/g, " ")
    .trim();
}

function truncate(text: string, max: number): string {
  return text.length <= max ? text : text.slice(0, max).trimEnd() + "…";
}

/** The one-line name of a quoted answer for the "Replying to" chip. */
export function replyExcerpt(text: string, max = 80): string {
  return truncate(plainLine(text), max);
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
  const quoted = quoteSource(answerText)
    .replace(/\r\n?/g, "\n")
    .split("\n")
    .map((line) => (line.length > 0 ? `> ${line}` : ">"))
    .join("\n");
  return `${quoted}\n\n${message}`;
}

export interface DocumentOutline {
  readonly title: string;
  readonly sections: number;
  readonly tables: number;
}

const DOCUMENT_MIN_CHARS = 600;
const HEADING = /^\s{0,3}(#{1,6})\s+(.+?)\s*#*\s*$/;
const TABLE_DELIMITER = /^\s*\|?\s*:?-{3,}:?\s*(\|\s*:?-{3,}:?\s*)*\|?\s*$/;

/**
 * A long answer with a title and sections (or a section and a table) reads as a document: the chat offers it in the
 * document viewer. The title is a single top heading that opens the answer; otherwise the first heading names it.
 */
export function documentOutline(text: string): DocumentOutline | null {
  if (text.trim().length < DOCUMENT_MIN_CHARS) return null;
  const headings: Array<{ level: number; text: string }> = [];
  let tables = 0;
  let fenced = false;
  for (const line of text.split("\n")) {
    if (/^\s{0,3}(```|~~~)/.test(line)) {
      fenced = !fenced;
      continue;
    }
    if (fenced) continue;
    const heading = HEADING.exec(line);
    if (heading?.[1] && heading[2]) headings.push({ level: heading[1].length, text: plainLine(heading[2]) });
    else if (line.includes("|") && TABLE_DELIMITER.test(line)) tables++;
  }
  const first = headings[0];
  if (!first) return null;
  const titled = headings.filter((h) => h.level <= first.level).length === 1 && text.trimStart().startsWith("#");
  const sections = titled ? headings.length - 1 : headings.length;
  if (sections < 1 || (sections < 2 && tables < 1)) return null;
  return { title: first.text || "Document", sections, tables };
}

/** Word count of prose in a Markdown answer (fenced code blocks and formatting punctuation omitted). */
export function documentWordCount(text: string): number {
  const withoutFences = text.replace(/```[\s\S]*?```|~~~[\s\S]*?~~~/g, " ");
  const plain = plainLine(withoutFences);
  if (!plain) return 0;
  return plain.split(/\s+/).filter((token) => /[\p{L}\p{N}]/u.test(token)).length;
}

/** Long plain/list/code bubbles fold in-place with "Show more" unless already presented as a structured DocumentCard. */
const LONG_BUBBLE_MIN_CHARS = 500;
const LONG_BUBBLE_MIN_LINES = 12;

export function isLongBotBubble(text: string): boolean {
  const trimmed = text.trim();
  if (!trimmed) return false;
  if (documentOutline(trimmed) !== null) return false;
  return trimmed.length > LONG_BUBBLE_MIN_CHARS || trimmed.split(/\r?\n/).length > LONG_BUBBLE_MIN_LINES;
}

/**
 * Resolves the DOM message id of the latest user message that the bot has read: covered by `run.started.inputIds`,
 * `input.delivered` (`outcome: "accepted"`), `checkpoint.fold.activeRunInputIds`, or a subsequent bot reply.
 */
export function latestReadUserMessageId(lines: readonly LogLine[] | undefined): string | null {
  if (!lines || lines.length === 0) return null;
  const entries: Array<{ readonly inputId: string; readonly messageId: string; read: boolean }> = [];
  const byInputId = new Map<string, { readonly inputId: string; readonly messageId: string; read: boolean }>();
  const nonUserInputIds = new Set<string>();
  const preReadInputIds = new Set<string>();

  const registerUser = (inputId: string, messageId: string, alreadyRead = false) => {
    const existing = byInputId.get(inputId);
    if (existing) {
      if (alreadyRead) existing.read = true;
      return existing;
    }
    const entry = { inputId, messageId, read: alreadyRead || preReadInputIds.has(inputId) };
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
          registerUser(line.inputId, messageId);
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
        if (line.text.trim().length > 0) {
          for (const entry of entries) entry.read = true;
        }
        break;
      }
      case "item.completed": {
        if (!isKnownTurnItem(line.item)) break;
        if (line.item.type === "user_message") {
          if (line.item.createdBy === "agent" || line.item.createdBy === "system") break;
          const existing = byInputId.get(line.item.messageId);
          if (!existing) registerUser(line.item.messageId, line.item.messageId);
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
    if (entry?.read) return entry.messageId;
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
    if (line.type === "input.accepted" || line.type === "run.started" || line.type === "request.opened") return true;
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

const NOT_CONTENT = "button, svg, [data-bot-slot], [aria-hidden='true'], [hidden], script, style";

/** Rendered Markdown as plain HTML for rich paste (mail, docs, wikis): controls and app styling left out. */
export function shareableHtml(rendered: Element): string {
  const clone = rendered.cloneNode(true) as Element;
  for (const node of clone.querySelectorAll(NOT_CONTENT)) node.remove();
  for (const node of [clone, ...clone.querySelectorAll("*")]) {
    for (const attr of [...node.attributes]) {
      if (attr.name === "href" || attr.name === "src" || attr.name === "alt" || attr.name === "colspan" || attr.name === "rowspan") continue;
      node.removeAttribute(attr.name);
    }
  }
  return `<meta charset="utf-8">${clone.innerHTML}`;
}

import { parseChildCompletionWakeHeader, parsePrWatchWake } from "@goat2/client";
import {
  couldBeBotNoReplyPlaceholderPrefix,
  isBotNoReplyPlaceholder,
} from "@goat2/client/bot-notify-dedup";
import type { OrchestrationV2ProjectedTurnItem } from "@goat2/contracts";

import { isBoardWakeText } from "./threadBoardEntry";
import { scanFenceRun } from "@goat2/client/fence-opener";

export type MobileInternalTurnKind =
  | "remote_reports"
  | "watchdog"
  | "runtime_note"
  | "cross_thread"
  | "decision"
  | "pr_watch"
  | "board_wake"
  | "system_notice";

export interface MobileInternalTurnClassification {
  readonly kind: MobileInternalTurnKind;
  readonly watchdogCode?: string | undefined;
}

export interface MobileInternalTurnInput {
  readonly text: string;
  readonly createdBy?: string | undefined;
  readonly senderThreadId?: string | undefined;
  readonly creationSource?: string | undefined;
  readonly scheduledTaskId?: string | undefined;
  readonly hasGuest?: boolean | undefined;
}

const SENDER_NOTE_PREFIX_RE =
  /^\[GOAT: (?:the agent in GOAT thread ".+?"(?: on linked environment ".+?")? sent this message, not the user\.|this message came through GOAT's tools, not from the user typing in this chat\.|this direct local parent may ask this worker [^\]]+)\](?:\s|$)/;
const WATCHDOG_PREFIX_RE = /^\[GOAT (?:watchdog|work ledger):\s*([A-Z0-9_ -]+)\](?:\s|$)/;
const WORK_QUEUE_PREFIX_RE = /^\[GOAT work queue\](?:\s|$)/;
const RUNTIME_NOTE_PREFIX_RE = /^\[GOAT runtime note:\s*([\s\S]*?)\](?:\s|$)/;
const DECISION_CLOSED_RE = /^Decision (?:expired|withdrawn): [\s\S]*?\nDecision id: /;
const NO_REPLY_FIRST_LINE_RE =
  /^[\s`"'()*[\]<>*_.\-—–]*NO_REPLY[\s`"'()*[\]<>*_.!…\-—–。]*$/u;
const NO_REPLY_BEFORE = /[\s`"'()*[\]<>*_.\-—–]/u;
const NO_REPLY_AFTER = /[\s`"'()*[\]<>*_.!…\-—–。]/u;

/** The length of a line break ("\r\n" or "\n") at text[i], else 0. */
function lineBreakAt(text: string, i: number): number {
  if (text[i] === "\n") return 1;
  return text[i] === "\r" && text[i + 1] === "\n" ? 2 : 0;
}

/**
 * The length of a fenced NO_REPLY block at the start of text, else null. Same result as the former
 * regex "^(`{3,}|~{3,})[^\r\n]*\r?\n BEFORE* NO_REPLY AFTER* \r?\n\1[ \t]*(?:\r?\n|$)" (u flag),
 * which retried every shorter opening fence and was O(n^2) on a long first line. The closing fence
 * must be exactly as long as the opening run it pairs with, so the regex took the longest closing
 * run that fits, then the latest line break before it.
 */
export function noReplyFencedBlockLength(text: string): number | null {
  const run = scanFenceRun(text, 0);
  if (!run) return null;
  let i = run.end;
  while (i < text.length && text[i] !== "\r" && text[i] !== "\n") i += 1;
  const firstBreak = lineBreakAt(text, i);
  if (firstBreak === 0) return null;
  i += firstBreak;
  while (i < text.length && NO_REPLY_BEFORE.test(text.charAt(i))) i += 1;
  if (!text.startsWith("NO_REPLY", i)) return null;
  const afterStart = i + "NO_REPLY".length;
  let afterEnd = afterStart;
  while (afterEnd < text.length && NO_REPLY_AFTER.test(text.charAt(afterEnd))) afterEnd += 1;
  let best: { readonly run: number; readonly end: number } | null = null;
  for (let k = afterEnd - 1; k >= afterStart; k -= 1) {
    const lineBreak = lineBreakAt(text, k);
    if (lineBreak === 0) continue;
    const close = k + lineBreak;
    let length = 0;
    while (text[close + length] === run.marker) length += 1;
    if (length < 3 || length > run.fence.length || (best && length <= best.run)) continue;
    let t = close + length;
    while (text[t] === " " || text[t] === "\t") t += 1;
    const tailBreak = lineBreakAt(text, t);
    if (tailBreak === 0 && t !== text.length) continue;
    best = { run: length, end: t + tailBreak };
  }
  return best?.end ?? null;
}
const SILENT_FIRST_LINE_RE = /^[\s`"'()*]*\[SILENT\](?:\s|$)/;
const STANDALONE_ROLE_HEADER_RE = /^(?:user|assistant|model|system)$/i;
const LEAKED_REMOTE_REPORTS_BLOCK_RE =
  /(?:^|\r?\n)[ \t]*<remote_reports>[\s\S]*?(?:<\/remote_reports>|$)/gi;
const INTERNAL_TAIL_LINE_RE =
  /^(?:(?:user|assistant|model|system)$|<USER_REQUEST\b|<\/USER_REQUEST>|<ADDITIONAL_METADATA\b|<\/ADDITIONAL_METADATA>|<remote_reports\b|<\/remote_reports>|\[GOAT watchdog:|\[GOAT work ledger:|\[GOAT work queue\]|\[GOAT runtime note:|\[GOAT: (?:the agent in GOAT thread|this message came through GOAT's tools))/i;
const STREAMING_INTERNAL_TAIL_PREFIXES = [
  "user",
  "assistant",
  "model",
  "system",
  "<user_request>",
  "</user_request>",
  "<additional_metadata>",
  "</additional_metadata>",
  "<remote_reports>",
  "</remote_reports>",
  "[goat watchdog:",
  "[goat work ledger:",
  "[goat work queue]",
  "[goat runtime note:",
  "[goat: the agent in goat thread",
  "[goat: this message came through goat's tools",
] as const;

const PLAINTEXT_FENCE_INFOS = [
  "text",
  "txt",
  "plain",
  "plaintext",
  "markdown",
  "md",
] as const;

function isStreamingNonPlaintextCodeFence(text: string): boolean {
  const trimmed = text.trimStart();
  const match = /^(`{3,}|~{3,})([^\r\n]*)/.exec(trimmed);
  if (match === null) return false;
  const info = match[2]!.trim().toLowerCase();
  if (info.length === 0) return false;
  return !PLAINTEXT_FENCE_INFOS.some((allowed) => allowed.startsWith(info));
}

function hasCompleteBacktickWrapping(firstLine: string): boolean {
  if (!firstLine.startsWith("`")) return true;
  return firstLine.indexOf("`", 1) > 0;
}

function hasLineStartClosingTagAhead(
  lines: ReadonlyArray<string>,
  startIndex: number,
  tag: "USER_REQUEST" | "ADDITIONAL_METADATA",
): boolean {
  const closeRe = new RegExp(`^[ \\t]*</${tag}>(?:[ \\t]*|$)`, "i");
  let innerFenceChar: string | null = null;
  let innerFenceLen = 0;
  for (let i = startIndex; i < lines.length; i += 1) {
    const line = lines[i]!;
    const fenceMatch = /^[ \t]{0,3}(`{3,}|~{3,})/.exec(line);
    if (innerFenceChar !== null) {
      if (
        fenceMatch !== null &&
        fenceMatch[1]![0] === innerFenceChar &&
        fenceMatch[1]!.length >= innerFenceLen &&
        line.trim().slice(fenceMatch[1]!.length).trim() === ""
      ) {
        innerFenceChar = null;
        innerFenceLen = 0;
      }
      continue;
    }
    if (fenceMatch !== null) {
      innerFenceChar = fenceMatch[1]![0]!;
      innerFenceLen = fenceMatch[1]!.length;
      continue;
    }
    if (closeRe.test(line)) return true;
  }
  return false;
}

function isInternalTailAfterNoReply(rawTail: string, streaming: boolean): boolean {
  const strippedTail = sanitizeMobileAssistantText(rawTail, true)
    .replace(LEAKED_REMOTE_REPORTS_BLOCK_RE, "\n")
    .trim();
  if (strippedTail.length === 0) return true;
  const tailLines = strippedTail
    .split(/\r?\n/)
    .map((line) => line.trim())
    .filter((line) => line.length > 0);
  if (tailLines.length === 0) return true;
  if (tailLines.every((line) => STANDALONE_ROLE_HEADER_RE.test(line))) return true;

  const first = tailLines[0]!;
  if (INTERNAL_TAIL_LINE_RE.test(first)) {
    if (tailLines.length === 1 || !STANDALONE_ROLE_HEADER_RE.test(first)) return true;
    const second = tailLines[1]!;
    if (INTERNAL_TAIL_LINE_RE.test(second)) return true;
    if (streaming && tailLines.length === 2) {
      const lowerSecond = second.toLowerCase();
      if (STREAMING_INTERNAL_TAIL_PREFIXES.some((prefix) => prefix.startsWith(lowerSecond))) {
        return true;
      }
    }
    return false;
  }

  if (streaming && tailLines.length === 1) {
    const lowerFirst = first.toLowerCase();
    if (STREAMING_INTERNAL_TAIL_PREFIXES.some((prefix) => prefix.startsWith(lowerFirst))) {
      return true;
    }
  }
  return false;
}

function stripLeadingRuntimeNotes(text: string): string {
  let rest = text.trim();
  for (let i = 0; i < 6; i += 1) {
    const match = RUNTIME_NOTE_PREFIX_RE.exec(rest);
    if (match === null) break;
    rest = rest.slice(match[0].length).trim();
  }
  return rest;
}

/**
 * Strips raw `<USER_REQUEST>...</USER_REQUEST>` and `<ADDITIONAL_METADATA>...</ADDITIONAL_METADATA>`
 * protocol blocks leaked at line start outside fenced code blocks in an assistant bubble.
 * - External fenced code examples and inline prose mentions (e.g. ``The `<USER_REQUEST>` tag``)
 *   remain intact.
 * - Fenced code blocks *inside* an open protocol block (even if they contain `"</USER_REQUEST>"`
 *   string literals) are consumed cleanly until the real line-start closing tag.
 */
export function sanitizeMobileAssistantText(
  text: string,
  assumeProtocolContext = false,
): string {
  if (!/<(?:USER_REQUEST|ADDITIONAL_METADATA)>/i.test(text)) {
    return text;
  }
  const lines = text.split(/\r?\n/);
  const out: string[] = [];
  let fenceChar: string | null = null;
  let fenceLen = 0;
  let activeProtocolTag: "USER_REQUEST" | "ADDITIONAL_METADATA" | null = null;
  let innerFenceChar: string | null = null;
  let innerFenceLen = 0;
  let strippedAnyProtocol = assumeProtocolContext;

  for (let lineIndex = 0; lineIndex < lines.length; lineIndex += 1) {
    let line = lines[lineIndex]!;

    if (activeProtocolTag !== null) {
      const innerFenceMatch = /^[ \t]{0,3}(`{3,}|~{3,})/.exec(line);
      if (innerFenceChar !== null) {
        if (
          innerFenceMatch !== null &&
          innerFenceMatch[1]![0] === innerFenceChar &&
          innerFenceMatch[1]!.length >= innerFenceLen &&
          line.trim().slice(innerFenceMatch[1]!.length).trim() === ""
        ) {
          innerFenceChar = null;
          innerFenceLen = 0;
        }
        continue;
      }
      if (innerFenceMatch !== null) {
        innerFenceChar = innerFenceMatch[1]![0]!;
        innerFenceLen = innerFenceMatch[1]!.length;
        continue;
      }
      const closeRe = new RegExp(`^[ \\t]*</${activeProtocolTag}>[ \\t]*(.*)$`, "i");
      const closeMatch = closeRe.exec(line);
      if (closeMatch === null) continue;
      line = closeMatch[1] ?? "";
      activeProtocolTag = null;
      if (line.trim().length === 0) continue;
    }

    if (fenceChar !== null) {
      out.push(line);
      const fenceMatch = /^[ \t]{0,3}(`{3,}|~{3,})/.exec(line);
      if (
        fenceMatch !== null &&
        fenceMatch[1]![0] === fenceChar &&
        fenceMatch[1]!.length >= fenceLen &&
        line.trim().slice(fenceMatch[1]!.length).trim() === ""
      ) {
        fenceChar = null;
        fenceLen = 0;
      }
      continue;
    }

    const fenceOpen = /^[ \t]{0,3}(`{3,}|~{3,})/.exec(line);
    if (fenceOpen !== null) {
      fenceChar = fenceOpen[1]![0]!;
      fenceLen = fenceOpen[1]!.length;
      out.push(line);
      continue;
    }

    // Real leaked protocol tags start at line start (never mid-sentence inline code mentions).
    const openMatch = /^[ \t]*<(USER_REQUEST|ADDITIONAL_METADATA)>/i.exec(line);
    if (openMatch === null) {
      out.push(line);
      continue;
    }

    const openedTag = openMatch[1]!.toUpperCase() as "USER_REQUEST" | "ADDITIONAL_METADATA";
    let prevNonEmpty: string | null = null;
    for (let j = out.length - 1; j >= 0; j -= 1) {
      const candidate = out[j]!.trim();
      if (candidate.length > 0) {
        prevNonEmpty = candidate;
        break;
      }
    }
    const precededByHeader =
      prevNonEmpty !== null &&
      (STANDALONE_ROLE_HEADER_RE.test(prevNonEmpty) ||
        NO_REPLY_FIRST_LINE_RE.test(prevNonEmpty) ||
        SILENT_FIRST_LINE_RE.test(prevNonEmpty));
    const strongContext = strippedAnyProtocol || precededByHeader;
    const trimmedLine = line.trim();
    const upperTrimmed = trimmedLine.toUpperCase();
    const openTagLiteral = `<${openedTag}>`;
    const closeTagLiteral = `</${openedTag}>`;
    const isStandaloneOpen = upperTrimmed === openTagLiteral;
    const isWholeLineBlock =
      upperTrimmed.startsWith(openTagLiteral) && upperTrimmed.endsWith(closeTagLiteral);
    const isHostEnvelopeInline =
      /^[ \t]*<(?:USER_REQUEST|ADDITIONAL_METADATA)>(?:\[GOAT\s|<remote_reports\b)/i.test(line);
    const isStructuralOpen =
      isStandaloneOpen ||
      isWholeLineBlock ||
      strongContext ||
      isHostEnvelopeInline ||
      hasLineStartClosingTagAhead(lines, lineIndex + 1, openedTag);

    if (!isStructuralOpen) {
      out.push(line);
      continue;
    }

    strippedAnyProtocol = true;

    // Drop an immediately preceding standalone role header (e.g. `user`) echoed before `<USER_REQUEST>`.
    while (out.length > 0 && out[out.length - 1]!.trim() === "") out.pop();
    if (out.length > 0 && STANDALONE_ROLE_HEADER_RE.test(out[out.length - 1]!.trim())) {
      out.pop();
    }

    let cursor = line;
    for (;;) {
      const nextOpen = /^[ \t]*<(USER_REQUEST|ADDITIONAL_METADATA)>/i.exec(cursor);
      if (nextOpen === null) {
        if (cursor.trim().length > 0) out.push(cursor);
        break;
      }
      const tag = nextOpen[1]!.toUpperCase() as "USER_REQUEST" | "ADDITIONAL_METADATA";
      const afterOpen = cursor.slice(nextOpen[0].length);
      const inlineClose = new RegExp(`</${tag}>`, "i").exec(afterOpen);
      if (inlineClose === null) {
        activeProtocolTag = tag;
        innerFenceChar = null;
        innerFenceLen = 0;
        break;
      }
      cursor = afterOpen.slice(inlineClose.index + inlineClose[0].length);
    }
  }

  return out
    .join("\n")
    .replace(/\n{3,}/g, "\n\n")
    .trim();
}

/**
 * True when an assistant message should be completely suppressed:
 * - Standard `NO_REPLY` / `[SILENT]` placeholder (or streaming prefix, without stalling non-plaintext
 *   code/live-visual fence starts like ```` ```ts ```` or ```` ```live-html ````),
 * - First non-empty line is `NO_REPLY` (including complete inline backticks `` `NO_REPLY` `` or
 *   fenced ```` ```\nNO_REPLY\n``` ````) or `[SILENT]` and the rest is empty or consists only of
 *   leaked internal protocol blocks (`user\n<USER_REQUEST>`, `<ADDITIONAL_METADATA>`,
 *   `[GOAT watchdog: ...]`, `<remote_reports>`, etc.) — held across every streaming prefix,
 * - Raw leaked `<USER_REQUEST>` / `<ADDITIONAL_METADATA>` with no remaining user-facing prose.
 */
export function isSuppressedMobileAssistantMessage(
  text: string,
  streaming = false,
): boolean {
  if (streaming && isStreamingNonPlaintextCodeFence(text)) {
    return false;
  }
  if (streaming ? couldBeBotNoReplyPlaceholderPrefix(text) : isBotNoReplyPlaceholder(text)) {
    return true;
  }
  const trimmed = text.trim();
  if (trimmed.length === 0) return false;

  // Completed fenced `NO_REPLY` block (e.g. ```\nNO_REPLY\n``` or ```text\nNO_REPLY\n```) followed
  // only by empty/internal protocol tails (held during both streaming and settled renders).
  const fencedNoReplyLength = noReplyFencedBlockLength(trimmed);
  if (fencedNoReplyLength !== null) {
    const rawTail = trimmed.slice(fencedNoReplyLength);
    if (rawTail.trim().length === 0 || isInternalTailAfterNoReply(rawTail, streaming)) {
      return true;
    }
  }

  const sanitized = sanitizeMobileAssistantText(text);
  if (sanitized.length === 0) return true;
  if (streaming ? couldBeBotNoReplyPlaceholderPrefix(sanitized) : isBotNoReplyPlaceholder(sanitized)) {
    return true;
  }

  const nonEmptyLines = text
    .split(/\r?\n/)
    .map((line) => line.trim())
    .filter((line) => line.length > 0);
  const firstLine = nonEmptyLines[0] ?? "";
  if (SILENT_FIRST_LINE_RE.test(firstLine)) return true;

  // Plain or complete inline-backtick `NO_REPLY` first line followed only by internal protocol tails
  // (held during both streaming and settled renders).
  const firstLineMatchesNoReply =
    hasCompleteBacktickWrapping(firstLine) && NO_REPLY_FIRST_LINE_RE.test(firstLine);

  if (firstLineMatchesNoReply) {
    const firstNewline = trimmed.search(/\r?\n/);
    if (firstNewline < 0) return true;
    const rawTail = trimmed.slice(firstNewline + 1);
    if (isInternalTailAfterNoReply(rawTail, streaming)) {
      return true;
    }
  }

  return false;
}

/**
 * Classifies a `user`-role turn item or feed message as an internal host/cross-thread/watchdog/
 * runtime-note envelope vs a real person's message (`null`).
 *
 * Keeps human-pasted `[GOAT: ...]` sender notes as real user messages when `createdBy === "user"`
 * and `creationSource !== "provider"` (matching `@goat2/client/bot-input-notice`), while always
 * catching host watchdog notices, runtime notes, `<remote_reports>`, and `createdBy: "system"` /
 * `"agent"` / `senderThreadId` / `creationSource: "mcp"` turns.
 */
export function classifyMobileInternalTurn(
  input: MobileInternalTurnInput,
): MobileInternalTurnClassification | null {
  if (input.hasGuest === true || input.scheduledTaskId !== undefined) return null;

  const trimmed = input.text.trim();
  if (trimmed.startsWith("<remote_reports>")) {
    return { kind: "remote_reports" };
  }

  const internal =
    input.createdBy === "system" ||
    input.createdBy === "agent" ||
    input.senderThreadId != null ||
    input.creationSource === "mcp";

  const afterLeadingRuntimeNotes = stripLeadingRuntimeNotes(trimmed);

  if (internal) {
    if (
      DECISION_CLOSED_RE.test(afterLeadingRuntimeNotes) ||
      afterLeadingRuntimeNotes.startsWith("Decision answered:")
    ) {
      return { kind: "decision" };
    }
    const watchdogMatch = WATCHDOG_PREFIX_RE.exec(afterLeadingRuntimeNotes);
    if (watchdogMatch !== null) {
      return { kind: "watchdog", watchdogCode: watchdogMatch[1]?.trim() };
    }
    if (WORK_QUEUE_PREFIX_RE.test(afterLeadingRuntimeNotes)) {
      return { kind: "watchdog", watchdogCode: "WORK_QUEUE" };
    }
    if (RUNTIME_NOTE_PREFIX_RE.test(trimmed)) {
      return { kind: "runtime_note" };
    }
    if (input.createdBy === "system") {
      if (parsePrWatchWake(input.text) !== null) return { kind: "pr_watch" };
      if (isBoardWakeText(input.text)) return { kind: "board_wake" };
    }
    if (
      input.createdBy === "agent" ||
      input.senderThreadId != null ||
      input.creationSource === "mcp" ||
      SENDER_NOTE_PREFIX_RE.test(afterLeadingRuntimeNotes) ||
      /<goat_skill\b/.test(trimmed)
    ) {
      return { kind: "cross_thread" };
    }
    if (input.createdBy === "system") {
      return { kind: "system_notice" };
    }
  }

  // Host envelopes are engine/system-only. A person may paste the same text into chat.
  if (input.createdBy === "user" && input.creationSource !== "provider") {
    return null;
  }

  const watchdogMatch = WATCHDOG_PREFIX_RE.exec(afterLeadingRuntimeNotes);
  if (watchdogMatch !== null) {
    return { kind: "watchdog", watchdogCode: watchdogMatch[1]?.trim() };
  }
  if (WORK_QUEUE_PREFIX_RE.test(afterLeadingRuntimeNotes)) {
    return { kind: "watchdog", watchdogCode: "WORK_QUEUE" };
  }
  if (RUNTIME_NOTE_PREFIX_RE.test(trimmed)) {
    return { kind: "runtime_note" };
  }

  if (
    SENDER_NOTE_PREFIX_RE.test(afterLeadingRuntimeNotes) ||
    /^<goat_skill\s/.test(trimmed) ||
    parseChildCompletionWakeHeader(afterLeadingRuntimeNotes) !== null
  ) {
    return { kind: "cross_thread" };
  }

  return null;
}

/**
 * In Mobile Bot Chat, hide all internal cross-thread updates, `<remote_reports>`, watchdog alerts,
 * runtime notes, PR/board wakes, and other non-decision system inputs so the inline chat shows only
 * real human/bot conversation (plus person-facing decision answer/closed events).
 */
export function isHiddenInMobileBotChat(input: MobileInternalTurnInput): boolean {
  const classified = classifyMobileInternalTurn(input);
  return classified !== null && classified.kind !== "decision";
}

/**
 * Filters hidden internal `user_message` turn items and suppressed/leaked `NO_REPLY` / protocol
 * `assistant_message` turn items out of a Bot Chat turn stream, preserving the original array
 * reference when nothing changes so downstream memoization stays stable.
 */
export function filterMobileBotTurnItems(
  items: ReadonlyArray<OrchestrationV2ProjectedTurnItem>,
): ReadonlyArray<OrchestrationV2ProjectedTurnItem> {
  let filtered: OrchestrationV2ProjectedTurnItem[] | null = null;
  for (let index = 0; index < items.length; index += 1) {
    const entry = items[index]!;
    if (entry.item.type === "user_message") {
      const classified = classifyMobileInternalTurn({
        text: entry.item.text,
        createdBy: entry.item.createdBy,
        senderThreadId: entry.item.senderThreadId,
        creationSource: entry.item.creationSource,
      });
      if (classified !== null && classified.kind !== "decision") {
        if (filtered === null) filtered = items.slice(0, index);
        continue;
      }
      if (classified?.kind === "decision") {
        const cleaned = stripLeadingRuntimeNotes(entry.item.text);
        if (cleaned !== entry.item.text) {
          if (filtered === null) filtered = items.slice(0, index);
          filtered.push({
            ...entry,
            item: { ...entry.item, text: cleaned },
          });
          continue;
        }
      }
    }
    if (entry.item.type === "assistant_message") {
      if (isSuppressedMobileAssistantMessage(entry.item.text, entry.item.streaming)) {
        if (filtered === null) filtered = items.slice(0, index);
        continue;
      }
      const sanitized = sanitizeMobileAssistantText(entry.item.text);
      if (sanitized !== entry.item.text) {
        if (filtered === null) filtered = items.slice(0, index);
        if (sanitized.trim().length > 0) {
          filtered.push({
            ...entry,
            item: { ...entry.item, text: sanitized },
          });
        }
        continue;
      }
    }
    if (filtered !== null) {
      filtered.push(entry);
    }
  }
  return filtered ?? items;
}

/**
 * True when a normal-thread `user`-role message is an internal/cross-thread/watchdog/remote_reports/
 * runtime-note envelope that must never render as a right-aligned user bubble (RN or native).
 */
export function isNonUserInternalThreadMessage(input: MobileInternalTurnInput): boolean {
  return classifyMobileInternalTurn(input) !== null;
}

/**
 * Strips leading host envelope headers (`[GOAT: ...]`, `[GOAT watchdog: ...]`, `[GOAT work queue]`,
 * `[GOAT work ledger: ...]`, `[GOAT runtime note: ...]`) to extract clean readable body text for
 * compact normal-thread system/update rows.
 */
export function stripMobileInternalEnvelope(text: string): {
  readonly summary: string;
  readonly body: string;
} {
  let remaining = text.trim();
  let runtimeNoteInner: string | null = null;

  for (let guard = 0; guard < 6; guard += 1) {
    const senderMatch = SENDER_NOTE_PREFIX_RE.exec(remaining);
    if (senderMatch !== null) {
      remaining = remaining.slice(senderMatch[0].length).trim();
      continue;
    }
    const watchdogMatch = WATCHDOG_PREFIX_RE.exec(remaining);
    if (watchdogMatch !== null) {
      remaining = remaining.slice(watchdogMatch[0].length).trim();
      continue;
    }
    const workQueueMatch = WORK_QUEUE_PREFIX_RE.exec(remaining);
    if (workQueueMatch !== null) {
      remaining = remaining.slice(workQueueMatch[0].length).trim();
      continue;
    }
    const runtimeMatch = RUNTIME_NOTE_PREFIX_RE.exec(remaining);
    if (runtimeMatch !== null) {
      runtimeNoteInner = runtimeMatch[1]?.trim() ?? null;
      remaining = remaining.slice(runtimeMatch[0].length).trim();
      continue;
    }
    break;
  }

  const body = remaining || runtimeNoteInner || text.trim();
  const firstLine =
    body
      .split(/\r?\n/)
      .map((line) => line.trim())
      .find((line) => line.length > 0) ?? "";
  return { summary: firstLine, body };
}

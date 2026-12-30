import { stripCitationTags } from "@goat2/client/goat-bot-preview-text";
import { stripLeafDirectives } from "@goat2/client/leaf-directives";
import {
  couldBeBotNoReplyPlaceholderPrefix,
  isBotNoReplyPlaceholder,
  stripLeadingNoReplyEcho,
} from "@goat2/client/bot-notify-dedup";

const FENCE_OPEN = /^ {0,3}(`{3,}|~{3,})\s*([^\s`]*)/;
const LEAKED_CLOSE_BY_OPEN: Readonly<Record<string, string>> = {
  "<USER_REQUEST>": "</USER_REQUEST>",
  "<ADDITIONAL_METADATA>": "</ADDITIONAL_METADATA>",
};

const INTERNAL_TAG_OPENERS = ["<USER_REQUEST>", "<ADDITIONAL_METADATA>", "<remote_reports>"] as const;
const INTERNAL_TAG_CLOSERS: Readonly<Record<string, string>> = {
  "<USER_REQUEST>": "</USER_REQUEST>",
  "<ADDITIONAL_METADATA>": "</ADDITIONAL_METADATA>",
  "<remote_reports>": "</remote_reports>",
};

const RAW_INTERNAL_LINE_PREFIXES = [
  "[GOAT watchdog:",
  "[GOAT work queue]",
  "[GOAT runtime note:",
  '[GOAT: the agent in GOAT thread "',
  "[GOAT: this message came through GOAT's tools, not from the user typing in this chat.]",
] as const;

const PARTIAL_ENVELOPE_PREFIXES = [
  "user",
  "<USER_REQUEST>",
  "<ADDITIONAL_METADATA>",
] as const;

const PARTIAL_INTERNAL_LINE_PREFIXES = [
  "user",
  "<USER_REQUEST>",
  "<ADDITIONAL_METADATA>",
  "<remote_reports>",
  ...RAW_INTERNAL_LINE_PREFIXES,
] as const;

/**
 * Whether a bot wrote a message to itself between its work: `commentary` or a `partial_answer`. The bot chat never shows
 * one. A message whose engine names no phase is an answer.
 */
export function isBotWorkingNote(item: { readonly phase?: string | null | undefined }): boolean {
  return item.phase === "commentary" || item.phase === "partial_answer";
}

/** `text` without an engine's own directive lines (`::browser-complete{...}`) and the blank lines they leave at its ends. */
function withoutDirectives(text: string, streaming: boolean): string {
  const rest = stripLeafDirectives(text, streaming);
  return rest === text ? text : rest.trimEnd().replace(/^[\r\n]+/, "");
}

function hasLeakedEnvelopeMarker(text: string): boolean {
  return text.includes("<USER_REQUEST>") || text.includes("<ADDITIONAL_METADATA>");
}

/**
 * Matches a structural leaked envelope opening line while avoiding false positives on ordinary prose
 * like `"<USER_REQUEST> is the element that wraps your input."`.
 *
 * When `strongContext` is true (preceded by a bare `"user"` line or already inside a trailing leaked
 * envelope chain), any line starting with `<USER_REQUEST>` or `<ADDITIONAL_METADATA>` (including an
 * unclosed inline body streaming in, e.g. `<ADDITIONAL_METADATA>now`) opens a leaked block.
 */
function structuralLeakedOpenTag(
  trimmedLine: string,
  strongContext: boolean,
): "<USER_REQUEST>" | "<ADDITIONAL_METADATA>" | null {
  for (const openTag of ["<USER_REQUEST>", "<ADDITIONAL_METADATA>"] as const) {
    if (trimmedLine === openTag) return openTag;
    const closeTag = LEAKED_CLOSE_BY_OPEN[openTag];
    if (closeTag !== undefined && trimmedLine.startsWith(openTag) && trimmedLine.endsWith(closeTag)) {
      return openTag;
    }
    if (strongContext && trimmedLine.startsWith(openTag)) return openTag;
    if (trimmedLine.startsWith(openTag) && trimmedLine.slice(openTag.length).trimStart().startsWith("[GOAT ")) {
      return openTag;
    }
  }
  return null;
}

function isPartialEnvelopeTail(trimmedLine: string): boolean {
  if (trimmedLine.length === 0) return true;
  return PARTIAL_ENVELOPE_PREFIXES.some((prefix) => prefix.startsWith(trimmedLine));
}

/**
 * Single-pass O(N) stripper for raw harness/prompt echo blocks (`user\n<USER_REQUEST>...</USER_REQUEST>`,
 * `<ADDITIONAL_METADATA>...</ADDITIONAL_METADATA>`) leaked at the tail of a bot assistant reply.
 *
 * Guarantees:
 * - Zero split/join allocations on ordinary replies without leaked markers.
 * - Strict O(N) single pass even with thousands of repeated XML blocks followed by normal prose.
 * - Partial streaming prefixes and inline bodies after a closed leaked block (e.g.
 *   `</USER_REQUEST>\n<ADDITIONAL_METADATA>now` or `</USER_REQUEST>\nuser\n<USER_REQ`) never
 *   re-expose the previously stripped block.
 * - Prose mentioning `<USER_REQUEST>` or fenced code examples stay untouched.
 * - A reply that opens with a placeholder (`NO_REPLY`, a fenced or quoted marker) and a leaked echo before its answer
 *   (`<USER_REQUEST>`, `<ADDITIONAL_METADATA>`, `<remote_reports>`, GOAT wakes) keeps only the answer, also one on
 *   the line of the closing tag: the host's live stream cuts the same way (`stripLeadingNoReplyEcho`, verifier findings
 *   on #6384).
 * - A line that is only an engine's own directive comes off; while `streaming`, also one that has only started.
 */
export function sanitizeBotAssistantText(raw: string, streaming = false): string {
  const text = withoutDirectives(raw, streaming);
  const answer = stripLeadingNoReplyEcho(text);
  const stripped =
    answer === text ? stripTrailingLeakedEnvelopes(text) : stripTrailingLeakedEnvelopes(answer.trimStart());
  return stripCitationTags(stripped);
}

/** {@link sanitizeBotAssistantText} for leaked envelopes after the reply's text (and before an answer that follows them). */
function stripTrailingLeakedEnvelopes(text: string): string {
  if (!hasLeakedEnvelopeMarker(text)) return text;
  const lines = text.split(/\r?\n/);
  let fence: string | null = null;
  let trailingStart: number | null = null;

  let i = 0;
  while (i < lines.length) {
    const line = lines[i] ?? "";
    const open = FENCE_OPEN.exec(line);
    if (fence !== null) {
      if (open?.[1] && open[1][0] === fence[0] && open[1].length >= fence.length && open[2] === "") {
        fence = null;
      }
      i += 1;
      continue;
    }
    if (open?.[1]) {
      trailingStart = null;
      fence = open[1];
      i += 1;
      continue;
    }
    const trimmed = line.trim();
    if (trimmed.length === 0) {
      i += 1;
      continue;
    }
    if (trimmed === "user") {
      const nextLine = lines[i + 1];
      const nextTrimmed = nextLine?.trim() ?? "";
      const nextIsOpen = nextLine !== undefined && structuralLeakedOpenTag(nextTrimmed, true) !== null;
      const nextIsPartialEof =
        trailingStart !== null &&
        nextLine !== undefined &&
        i + 1 === lines.length - 1 &&
        isPartialEnvelopeTail(nextTrimmed);
      if (nextIsOpen) {
        if (trailingStart === null) trailingStart = i;
        // Consume the immediately following envelope line with strongContext = true.
        const openTag = structuralLeakedOpenTag(nextTrimmed, true);
        const closeTag = openTag !== null ? LEAKED_CLOSE_BY_OPEN[openTag] : undefined;
        i += 2;
        if (closeTag !== undefined && !nextTrimmed.endsWith(closeTag)) {
          while (i < lines.length) {
            const candidate = lines[i]?.trim() ?? "";
            i += 1;
            if (candidate === closeTag || candidate.endsWith(closeTag)) break;
          }
        }
        continue;
      }
      if (nextIsPartialEof) {
        i += 2;
        continue;
      }
      if (trailingStart !== null && i === lines.length - 1) {
        i += 1;
        continue;
      }
      trailingStart = null;
      i += 1;
      continue;
    }
    const openTag = structuralLeakedOpenTag(trimmed, trailingStart !== null);
    if (openTag !== null) {
      if (trailingStart === null) trailingStart = i;
      const closeTag = LEAKED_CLOSE_BY_OPEN[openTag];
      if (closeTag !== undefined && trimmed.endsWith(closeTag)) {
        i += 1;
        continue;
      }
      i += 1;
      while (i < lines.length) {
        const candidate = lines[i]?.trim() ?? "";
        i += 1;
        if (closeTag !== undefined && (candidate === closeTag || candidate.endsWith(closeTag))) {
          break;
        }
      }
      continue;
    }
    // Partial trailing tag streaming right after an already-stripped block (e.g. `</USER_REQUEST>\n<ADDIT`).
    if (trailingStart !== null && i === lines.length - 1 && isPartialEnvelopeTail(trimmed)) {
      i += 1;
      continue;
    }
    // Any real prose after an earlier block resets the trailing leaked span.
    trailingStart = null;
    i += 1;
  }

  if (trailingStart === null) return text;
  return lines.slice(0, trailingStart).join("\n").trimEnd();
}

/**
 * Extracts a leading silent marker block (either a single non-empty line like `NO_REPLY` / `` `NO_REPLY` ``
 * or a leading fenced code block like ```` ```text\nNO_REPLY\n``` ````) without splitting the whole string.
 */
function leadingSilentBlockRest(text: string): string | null {
  let pos = 0;
  const len = text.length;
  while (pos < len) {
    let lineEnd = text.indexOf("\n", pos);
    if (lineEnd < 0) lineEnd = len;
    const contentEnd = lineEnd > pos && text.charCodeAt(lineEnd - 1) === 13 ? lineEnd - 1 : lineEnd;
    const firstLine = text.slice(pos, contentEnd);
    const trimmed = firstLine.trim();
    if (trimmed.length === 0) {
      pos = lineEnd + 1;
      continue;
    }
    const restStart = lineEnd < len ? lineEnd + 1 : len;
    // Case 1: leading fenced code block wrapping a silent marker (e.g. ```text\nNO_REPLY\n``` + internal tail).
    if ((trimmed.startsWith("```") || trimmed.startsWith("~~~")) && trimmed.length <= 32) {
      const ch = trimmed.charAt(0);
      let openLen = 0;
      while (openLen < trimmed.length && trimmed.charAt(openLen) === ch) openLen += 1;
      const info = trimmed.slice(openLen).trim();
      if (openLen >= 3 && (info.length === 0 || !/[\s`]/.test(info))) {
        let scan = restStart;
        const bodyStart = scan;
        const scanCap = Math.min(len, bodyStart + 128);
        while (scan < scanCap) {
          let nextEnd = text.indexOf("\n", scan);
          if (nextEnd < 0) nextEnd = len;
          const nextContentEnd = nextEnd > scan && text.charCodeAt(nextEnd - 1) === 13 ? nextEnd - 1 : nextEnd;
          const cand = text.slice(scan, nextContentEnd).trim();
          let closeLen = 0;
          while (closeLen < cand.length && cand.charAt(closeLen) === ch) closeLen += 1;
          if (closeLen >= openLen && closeLen === cand.length) {
            // With its fence: a directive inside code is text a person asked to see.
            if (isBotNoReplyPlaceholder(text.slice(pos, nextContentEnd))) {
              return nextEnd < len ? text.slice(nextEnd + 1) : "";
            }
            return null;
          }
          scan = nextEnd + 1;
        }
      }
      return null;
    }
    // Case 2: single leading line silent marker (NO_REPLY, `NO_REPLY`, [SILENT], etc.).
    if (trimmed.length > 64) return null;
    if (isBotNoReplyPlaceholder(trimmed)) {
      return text.slice(restStart);
    }
    return null;
  }
  return null;
}

function isStructuralInternalTag(
  trimmed: string,
  strongContext: boolean,
): "<USER_REQUEST>" | "<ADDITIONAL_METADATA>" | "<remote_reports>" | null {
  for (const openTag of INTERNAL_TAG_OPENERS) {
    if (trimmed === openTag) return openTag;
    const closeTag = INTERNAL_TAG_CLOSERS[openTag];
    if (closeTag !== undefined && trimmed.startsWith(openTag) && trimmed.endsWith(closeTag)) return openTag;
    if (strongContext && trimmed.startsWith(openTag)) return openTag;
    if (trimmed.startsWith(openTag) && trimmed.slice(openTag.length).trimStart().startsWith("[GOAT ")) return openTag;
  }
  return null;
}

function isPartialInternalLine(trimmedLine: string): boolean {
  if (trimmedLine.length === 0) return true;
  return PARTIAL_INTERNAL_LINE_PREFIXES.some((prefix) => prefix.startsWith(trimmedLine));
}

function consumeInternalTagBlock(
  lines: readonly string[],
  startIndex: number,
  openTag: "<USER_REQUEST>" | "<ADDITIONAL_METADATA>" | "<remote_reports>",
): { readonly nextIndex: number; readonly valid: boolean } {
  const closeTag = INTERNAL_TAG_CLOSERS[openTag];
  const firstTrimmed = lines[startIndex]?.trim() ?? "";
  if (closeTag !== undefined) {
    const inlineCloseIdx = firstTrimmed.indexOf(closeTag, openTag.length);
    if (inlineCloseIdx >= 0) {
      const trailing = firstTrimmed.slice(inlineCloseIdx + closeTag.length).trim();
      return { nextIndex: startIndex + 1, valid: trailing.length === 0 };
    }
  }
  let i = startIndex + 1;
  while (i < lines.length) {
    const candidate = lines[i]?.trim() ?? "";
    i += 1;
    if (closeTag !== undefined) {
      const closeIdx = candidate.indexOf(closeTag);
      if (closeIdx >= 0) {
        const trailing = candidate.slice(closeIdx + closeTag.length).trim();
        return { nextIndex: i, valid: trailing.length === 0 };
      }
    }
  }
  return { nextIndex: i, valid: true };
}

/**
 * True ONLY when the ENTIRE remaining text after a `NO_REPLY` marker consists solely of
 * structural internal blocks (`<USER_REQUEST>`, `<ADDITIONAL_METADATA>`, `<remote_reports>`)
 * or raw host/watchdog/cross-thread lines — never when real prose follows a closed block.
 * When `streaming` is true, also holds unclosed inline tags and partial internal openers at EOF.
 */
function isInternalTailOnly(tail: string, streaming = false): boolean {
  const trimmedTail = tail.trim();
  if (trimmedTail.length === 0) return true;
  const lines = tail.split(/\r?\n/);
  let i = 0;
  let sawInternal = false;
  while (i < lines.length) {
    const trimmed = lines[i]?.trim() ?? "";
    if (trimmed.length === 0) {
      i += 1;
      continue;
    }
    if (trimmed === "user") {
      if (i === lines.length - 1) return streaming || sawInternal;
      const nextLine = lines[i + 1]?.trim() ?? "";
      const nextTag = isStructuralInternalTag(nextLine, true);
      if (nextTag !== null) {
        sawInternal = true;
        const consumed = consumeInternalTagBlock(lines, i + 1, nextTag);
        if (!consumed.valid) return false;
        i = consumed.nextIndex;
        continue;
      }
      if (RAW_INTERNAL_LINE_PREFIXES.some((p) => nextLine.startsWith(p))) {
        return true;
      }
      if ((streaming || sawInternal) && i + 1 === lines.length - 1 && isPartialInternalLine(nextLine)) {
        return true;
      }
      return false;
    }
    const openTag = isStructuralInternalTag(trimmed, streaming || sawInternal);
    if (openTag !== null) {
      sawInternal = true;
      const consumed = consumeInternalTagBlock(lines, i, openTag);
      if (!consumed.valid) return false;
      i = consumed.nextIndex;
      continue;
    }
    if (RAW_INTERNAL_LINE_PREFIXES.some((prefix) => trimmed.startsWith(prefix))) {
      return true;
    }
    if ((streaming || sawInternal) && i === lines.length - 1 && isPartialInternalLine(trimmed)) {
      return true;
    }
    return false;
  }
  return sawInternal;
}

function couldBeInternalTailPrefix(tail: string): boolean {
  return isInternalTailOnly(tail, true);
}

/**
 * Strengthened Web bot-chat silence guard: suppresses standard `NO_REPLY` / `[SILENT]` placeholders
 * (including inline `` `NO_REPLY` `` and fenced ```` ```\nNO_REPLY\n``` ```` matching Rust Layer 1 parity),
 * `NO_REPLY` lines or fenced silent markers followed strictly by internal prompt/watchdog/`<remote_reports>`
 * blocks, and replies that become empty or `NO_REPLY` once trailing leaked XML envelopes are stripped.
 */
export function isSuppressedBotAssistantReply(text: string): boolean {
  if (isBotNoReplyPlaceholder(text)) return true;
  const sanitized = sanitizeBotAssistantText(text);
  if (sanitized !== text) {
    if (sanitized.trim().length === 0 || isBotNoReplyPlaceholder(sanitized)) return true;
  }
  const rest = leadingSilentBlockRest(sanitized);
  if (rest !== null && isInternalTailOnly(rest)) return true;
  return false;
}

/**
 * Streaming prefix guard for bot assistant replies: holds standard `NO_REPLY` / `[SILENT]` prefixes
 * (including backtick/fenced Rust parity forms) plus `NO_REPLY` (or fenced silent marker) followed by a
 * streaming `user\n<USER_REQUEST>` / `[GOAT watchdog:` / `<remote_reports>` leak, while releasing ordinary
 * replies promptly without scanning full bodies unnecessarily.
 */
export function couldBeSuppressedBotAssistantReplyPrefix(raw: string): boolean {
  const text = withoutDirectives(raw, true);
  if (text.length === 0 && raw.trim().length > 0) return true;
  if (couldBeBotNoReplyPlaceholderPrefix(text)) return true;
  if (isSuppressedBotAssistantReply(text)) return true;
  const rest = leadingSilentBlockRest(text);
  if (rest !== null && couldBeInternalTailPrefix(rest)) return true;
  return false;
}

/**
 * A reply as the bot chat shows it, or null for no bubble. Its words are hidden when the run was `isAnswered` already, in a
 * working note, in a whole-reply placeholder ("NO_REPLY", "No response.", or NO_REPLY + leaked prompt XML), and when `accepts`
 * says the person has them. The files a run delivered are for the person, also when its closing words are not.
 */
export function shownBotReply<
  T extends { readonly text: string; readonly streaming: boolean; readonly phase?: string | null; readonly attachments?: readonly unknown[] | null },
>(item: T, isAnswered: boolean, accepts: (text: string) => boolean): T | null {
  const text = sanitizeBotAssistantText(item.text, item.streaming);
  const isHidden = isAnswered || isBotWorkingNote(item) || (!item.streaming && (isSuppressedBotAssistantReply(item.text) || !accepts(text)));
  if (isHidden) return item.attachments?.length ? { ...item, text: "" } : null;
  return text === item.text ? item : { ...item, text };
}

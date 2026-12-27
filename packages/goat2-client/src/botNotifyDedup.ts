// Parity-Pair: crates/goat2-client-core/src/internal_delivery/turn_echo.rs
// Parity-Pair: crates/goat2-client-core/src/mobile_ui_contracts/feed_rules.rs
// Shared pure helpers for bot thread `user.notified` multi-bubble dedup and user request message ids.
// Lives in @goat2/client so both GOAT 2 (`bot-home/`) and the v1 seam (`projectThread.ts`)
// share identical logic without going through the web surfaces barrel.
import type { LogLine, ThreadCard } from "@goat2/contracts-rs";
import { stripLeafDirectives } from "./leafDirectives.ts";
import { stripInlineMarks } from "./shared/inlineMarkText.ts";
import { utf8ByteLength } from "./utf8.ts";

export const USER_REQUEST_MESSAGE_ID_PREFIX = "req:";

/** Namespaces clientRequestId so user message ids never collide with engine item ids (e.g. "c1"). */
export function userMessageIdForRequest(clientRequestId: string): string {
  return `${USER_REQUEST_MESSAGE_ID_PREFIX}${clientRequestId}`;
}

export function normalizeBotBubbleText(text: string): string {
  return text.trim().replace(/\r\n?/g, "\n").replace(/\s+/g, " ");
}

const SILENT_PREFIX = "[SILENT]";
const SILENT_EXACT_LIST = ["nothing_to_do", "[nothing_to_do]", "no_report", "no_reply", "heartbeat_ok"] as const;
const SILENT_EXACT = new Set<string>(SILENT_EXACT_LIST);
const SILENT_EXACT_MAX_LENGTH = Math.max(...SILENT_EXACT_LIST.map((marker) => marker.length));
const NO_REPLY_PHRASE_LIST = [
  "no response",
  "no reply",
  "no final message",
  "no further response",
  "no response needed",
  "no reply needed",
  "응답 없음",
  "답변 없음",
] as const;
const NO_REPLY_PHRASES = new Set<string>(NO_REPLY_PHRASE_LIST);
// Brackets, emphasis, inline code, quotes and closing punctuation may be nested around a control.
// One character of that class; non-global, so `test` keeps no lastIndex. Every member is one BMP unit.
const NO_REPLY_WRAPPING_CHAR = /[\s()[\]<>*`~_"'.!…\-—–。]/u;
const NO_REPLY_LEADING_WRAPPING = /^[\s()[\]<>*`~_"'.!…\-—–。]+/u;
const NO_REPLY_ALL_WRAPPING = /^[\s()[\]<>*`~_"'.!…\-—–。]*$/u;
const NO_REPLY_NON_SEP_WRAPPING = /[()[\]<>*`~."'!…—–。]/u;
const NO_REPLY_TRAILING_SEP = /[\s_-]$/u;
/**
 * Non-space code points in the longest phrase. Stripping wrapping, turning `_`/`-` into spaces, lowercasing and
 * collapsing whitespace never drop a code point outside the wrapping class (lowercasing maps one code point to one or
 * more, never to whitespace), so a text with more of those than this cannot be a phrase.
 */
const NO_REPLY_CORE_MAX_CODE_POINTS = Math.max(
  ...NO_REPLY_PHRASE_LIST.map((phrase) => Array.from(phrase.replace(/\s/gu, "")).length),
);

/** Upper bound on UTF-8 bytes held while an incomplete prefix could still become a bot no-reply placeholder. */
export const BOT_NO_REPLY_HOLD_MAX_BYTES = 64;

/**
 * Whether `text` has more code points outside the wrapping class than any phrase has letters. Stops at the first one
 * over the budget, so an ordinary answer is rejected after a few dozen characters whatever its length.
 */
function exceedsNoReplyCoreBudget(text: string): boolean {
  let significant = 0;
  for (const char of text) {
    if (NO_REPLY_WRAPPING_CHAR.test(char)) continue;
    significant += 1;
    if (significant > NO_REPLY_CORE_MAX_CODE_POINTS) return true;
  }
  return false;
}

/** `text` without its leading and trailing wrapping runs; a linear scan (a `[...]+$` regex is quadratic on long runs). */
function stripNoReplyWrapping(text: string): string {
  let start = 0;
  while (start < text.length && NO_REPLY_WRAPPING_CHAR.test(text.charAt(start))) start += 1;
  let end = text.length;
  while (end > start && NO_REPLY_WRAPPING_CHAR.test(text.charAt(end - 1))) end -= 1;
  return text.slice(start, end);
}

function noReplyCore(text: string): string {
  return text.replace(/[_-]/g, " ").toLowerCase().split(/\s+/u).filter(Boolean).join(" ");
}

function isAscii(text: string): boolean {
  for (let i = 0; i < text.length; i++) {
    if (text.charCodeAt(i) > 0x7f) return false;
  }
  return true;
}

/** Unwraps one pair of inline backticks (`NO_REPLY`) or one whole fenced code block (```\nNO_REPLY\n```). */
function unwrapWholeCodeMarker(trimmed: string): string {
  if (trimmed.length >= 6 && (trimmed.startsWith("```") || trimmed.startsWith("~~~"))) {
    const ch = trimmed.charAt(0);
    let openLen = 0;
    while (openLen < trimmed.length && trimmed.charAt(openLen) === ch) openLen += 1;
    const nl = trimmed.indexOf("\n", openLen);
    if (nl < 0) return trimmed;
    const info = trimmed.slice(openLen, nl).trim();
    if (info.length > 0 && /[\s`]/.test(info)) return trimmed;
    // Find the FIRST matching closing fence; anything non-empty after it means this is NOT a whole-message fence.
    let pos = nl + 1;
    const len = trimmed.length;
    while (pos < len) {
      let lineEnd = trimmed.indexOf("\n", pos);
      if (lineEnd < 0) lineEnd = len;
      const contentEnd = lineEnd > pos && trimmed.charCodeAt(lineEnd - 1) === 13 ? lineEnd - 1 : lineEnd;
      const lineTrimmed = trimmed.slice(pos, contentEnd).trim();
      let closeLen = 0;
      while (closeLen < lineTrimmed.length && lineTrimmed.charAt(closeLen) === ch) closeLen += 1;
      if (closeLen >= openLen && closeLen === lineTrimmed.length) {
        const trailing = lineEnd < len ? trimmed.slice(lineEnd + 1).trim() : "";
        if (trailing.length > 0) return trimmed;
        return trimmed.slice(nl + 1, pos).trim();
      }
      pos = lineEnd + 1;
    }
    return trimmed;
  }
  if (trimmed.length >= 2 && trimmed.startsWith("`") && trimmed.endsWith("`") && !trimmed.startsWith("``")) {
    const inner = trimmed.slice(1, -1);
    if (!inner.includes("`") && !inner.includes("\n")) return inner.trim();
  }
  return trimmed;
}

/** Quotes and emphasis that may wrap a silent marker ("[SILENT]", **NO_REPLY**); brackets stay ([SILENT] keeps its own). */
const MARKER_QUOTE_CHARS = new Set(['"', "'", "*", "~", "_", ">", "`", "\u201c", "\u201d", "\u2018", "\u2019"]);
/** Closing punctuation after a silent marker (NO_REPLY.). */
const MARKER_CLOSING_CHARS = new Set([".", "!", "\u3002", "\u2026"]);
/** The longest text (in characters) {@link unquoteMarker} looks at: a quoted marker is short. */
const QUOTED_MARKER_MAX_CHARS = 128;

function isSpace(char: string): boolean {
  return /\s/u.test(char);
}

/** `text` without quotes or emphasis around it and closing punctuation after it (short texts only). */
function unquoteMarker(text: string): string {
  if (text.length > QUOTED_MARKER_MAX_CHARS) return text;
  const quoted = (char: string) => isSpace(char) || MARKER_QUOTE_CHARS.has(char);
  let start = 0;
  let end = text.length;
  while (start < end && quoted(text.charAt(start))) start += 1;
  while (end > start && quoted(text.charAt(end - 1))) end -= 1;
  while (end > start && (isSpace(text.charAt(end - 1)) || MARKER_CLOSING_CHARS.has(text.charAt(end - 1)))) end -= 1;
  while (end > start && quoted(text.charAt(end - 1))) end -= 1;
  return text.slice(start, end);
}

/** A silent marker alone (exact, ASCII case-insensitive), or `[SILENT]` with an optional reason. */
function isSilentMarkerText(trimmed: string): boolean {
  if (trimmed.length <= SILENT_EXACT_MAX_LENGTH && isAscii(trimmed) && SILENT_EXACT.has(trimmed.toLowerCase())) {
    return true;
  }
  return trimmed === SILENT_PREFIX || /^\[SILENT\]\s/u.test(trimmed);
}

/**
 * A silent marker alone, without a reason: what a quoted or punctuated marker must be ("[SILENT]", NO_REPLY.), so a list
 * item "* [SILENT] Build failed." stays an answer. Host twin: `is_exact_silent_marker`.
 */
function isExactSilentMarker(text: string): boolean {
  return (
    text === SILENT_PREFIX ||
    (text.length <= SILENT_EXACT_MAX_LENGTH && isAscii(text) && SILENT_EXACT.has(text.toLowerCase()))
  );
}

/** {@link isBotNoReplyPlaceholder} without the leaked-echo rule. Host twin: `is_whole_placeholder`. */
function isWholeNoReplyPlaceholder(text: string): boolean {
  const rawTrimmed = text.trim();
  if (rawTrimmed.length === 0) return false;
  const trimmed = unwrapWholeCodeMarker(rawTrimmed);
  if (trimmed.length === 0) return false;
  if (isSilentMarkerText(trimmed)) return true;
  const unquoted = unquoteMarker(trimmed);
  if (unquoted.length !== trimmed.length && isExactSilentMarker(unquoted)) return true;
  if (exceedsNoReplyCoreBudget(trimmed)) return false;
  const bare = stripNoReplyWrapping(trimmed);
  // Markdown can be nested under a list or parentheses. Keep plain "(NO_REPORT)" literal.
  return bare.toLowerCase() === "heartbeat_ok" ||
    ((trimmed.includes("`") || trimmed.includes("~") || trimmed.includes("*")) && isExactSilentMarker(bare)) ||
    NO_REPLY_PHRASES.has(noReplyCore(bare));
}

// A leaked turn echo (bug report 2026-12-18): a model ends its turn with NO_REPLY and goes on writing its prompt
// template for the next turn (Antigravity: "user", "<USER_REQUEST>...", "<ADDITIONAL_METADATA>..."). Host twin:
// goat2-host-kit push::silence (TURN_ECHO_ROLES, TURN_ECHO_TAGS, classify_turn_echo).
const TURN_ECHO_ROLES = ["user", "assistant", "system", "model", "human", "developer"] as const;
const TURN_ECHO_TAGS = [
  "user_request",
  "additional_metadata",
  "user_query",
  "user_input",
  "user_message",
  "user_instructions",
  "system-reminder",
  "system_reminder",
  "environment_context",
  "remote_reports",
  "conversation_summary",
  "user_prompt",
] as const;
/** The opening of a system message GOAT wakes a bot with ("[GOAT watchdog: ...]", "[GOAT work queue]"). */
const GOAT_WAKE_PREFIX = "[GOAT ";

/** `part` equals `word` (lowercase ASCII) ignoring ASCII case. */
function asciiEqualsLower(part: string, word: string): boolean {
  return part.length === word.length && isAscii(part) && part.toLowerCase() === word;
}

/** `part` starts `word` (lowercase ASCII) ignoring ASCII case. */
function asciiPrefixOfLower(part: string, word: string): boolean {
  return part.length <= word.length && isAscii(part) && word.startsWith(part.toLowerCase());
}

function isTurnEchoRoleLine(line: string): boolean {
  let body = line.trim();
  if (body.endsWith(":")) body = body.slice(0, -1).trimEnd();
  return TURN_ECHO_ROLES.some((role) => asciiEqualsLower(body, role));
}

function isGoatWakeLine(line: string): boolean {
  return line.trimStart().startsWith(GOAT_WAKE_PREFIX);
}

/** Whether an unfinished line may still become a template tag or a GOAT wake line, or (before a role line) a role line. */
function mayStartEchoLine(partial: string, afterRole: boolean): boolean {
  if (utf8ByteLength(partial, BOT_NO_REPLY_HOLD_MAX_BYTES) > BOT_NO_REPLY_HOLD_MAX_BYTES) return false;
  const body = partial.trim();
  if (body.length === 0) return true;
  const role = (body.endsWith(":") ? body.slice(0, -1) : body).trimEnd();
  if (!afterRole && TURN_ECHO_ROLES.some((word) => asciiPrefixOfLower(role, word))) return true;
  if (body.startsWith("<")) {
    let name = body.slice(1);
    if (name.startsWith("/")) name = name.slice(1);
    if (TURN_ECHO_TAGS.some((tag) => asciiPrefixOfLower(name, tag))) return true;
  }
  if (GOAT_WAKE_PREFIX.startsWith(body)) return true;
  // A tag whose GOAT wake is still arriving ("<USER_REQUEST> [GO").
  if (!body.startsWith("<")) return false;
  const name = templateTagName(body.slice(1));
  if (name === null) return false;
  const after = body.slice(1 + name.length);
  return after.startsWith(">") && GOAT_WAKE_PREFIX.startsWith(after.slice(1).trimStart());
}

/** How far what follows a no-reply marker line is a leaked turn echo ({@link classifyTurnEcho}). */
type TurnEcho = "no" | "pending" | "internal";
/** The template tag name at the start of `rest` (after "<" or "</"), delimited by ">" or a space. */
function templateTagName(rest: string): string | null {
  let end = 0;
  while (end < rest.length && rest.charAt(end) !== ">" && !isSpace(rest.charAt(end))) end += 1;
  if (end === rest.length) return null;
  const name = rest.slice(0, end);
  return TURN_ECHO_TAGS.some((tag) => asciiEqualsLower(name, tag)) ? name : null;
}

/** The index just past the first closing tag </name> (ASCII case ignored) in `text`, or -1. */
function findCloseTag(text: string, name: string): number {
  const lower = name.toLowerCase();
  let from = 0;
  for (;;) {
    const at = text.indexOf("</", from);
    if (at < 0) return -1;
    const start = at + 2;
    if (asciiEqualsLower(text.slice(start, start + name.length), lower)) {
      const after = text.slice(start + name.length).trimStart();
      if (after.startsWith(">")) return text.length - after.length + 1;
    }
    from = start;
  }
}

/**
 * What a line of a leaked turn echo is: a template tag alone on its line ("open"), one with its text right after it and no
 * closing tag on the line ("openWithText": a block only when its closing tag follows), a whole block on one line with
 * nothing after it ("whole"), or a closing tag alone ("close"). A tag followed by a space and words
 * ("<USER_REQUEST> is the tag used for input.") is prose. Host twin: `envelope_line`.
 */
type Envelope = { kind: "open" | "openWithText" | "whole"; name: string } | { kind: "close" };

function envelopeLine(text: string): Envelope | null {
  const line = text.trim();
  if (line.startsWith("</")) {
    const rest = line.slice(2);
    const name = templateTagName(rest);
    if (name === null) return null;
    const after = rest.slice(name.length).trimStart();
    if (!after.startsWith(">")) return null;
    return after.slice(1).trim().length === 0 ? { kind: "close" } : null;
  }
  if (!line.startsWith("<")) return null;
  const rest = line.slice(1);
  const name = templateTagName(rest);
  if (name === null) return null;
  const gt = rest.indexOf(">");
  if (gt < 0) return null;
  const after = rest.slice(gt + 1);
  if (after.trim().length === 0) return { kind: "open", name };
  const end = findCloseTag(after, name);
  if (end >= 0) return after.slice(end).trim().length === 0 ? { kind: "whole", name } : null;
  // A space after the tag is prose, unless a GOAT wake follows it ("<USER_REQUEST> [GOAT ...").
  if (isSpace(after.charAt(0)) && !after.trimStart().startsWith(GOAT_WAKE_PREFIX)) return null;
  return { kind: "openWithText", name };
}

/**
 * A whole envelope with text after it on its line (`<remote_reports>x</remote_reports> answer`): where that text starts in
 * `raw`, past its spaces. Null for any other line. Only after a no-reply marker ({@link classifyTurnEcho}) is such a line
 * an envelope; elsewhere it is prose. Host twin: `whole_envelope_tail`.
 */
function wholeEnvelopeTail(raw: string): number | null {
  const lead = raw.length - raw.trimStart().length;
  if (raw.charAt(lead) !== "<") return null;
  const rest = raw.slice(lead + 1);
  const name = templateTagName(rest);
  if (name === null) return null;
  const gt = rest.indexOf(">");
  if (gt < 0) return null;
  const afterAt = lead + 1 + gt + 1;
  const end = findCloseTag(raw.slice(afterAt), name);
  if (end < 0) return null;
  const tail = raw.slice(afterAt + end);
  if (tail.trim().length === 0) return null;
  return raw.length - tail.trimStart().length;
}

/**
 * Classifies `rest`, what follows a no-reply marker line. It is a leaked turn echo ("internal") when all of it is internal:
 * template envelopes, GOAT wakes and role lines, with at least one envelope or wake. Any other text is an answer, also
 * after a closed envelope ("NO_REPLY\n<USER_REQUEST>hi</USER_REQUEST>\nreal answer"). `streaming`: `rest` may still
 * grow, so an unfinished line that may still become internal, and a tag with text whose closing tag has not come yet, are
 * internal for now; on a final text the latter is prose unless its closing tag follows. Host twin: `classify_turn_echo`.
 */
function classifyTurnEcho(rest: string, streaming: boolean): TurnEcho {
  return classifyTurnEchoAt(rest, streaming)[0];
}

/**
 * {@link classifyTurnEcho}, with where the answer starts in `rest` when it is one after internal text (the UTF-16 index of
 * its first line, or of the text right after a closing tag on the same line). Host twin: `classify_turn_echo_at`.
 */
function classifyTurnEchoAt(rest: string, streaming: boolean): readonly [TurnEcho, number | null] {
  let openBlock: string | null = null;
  let afterRole = false;
  let internal = false;
  let offset = 0;
  // A closing tag's tail on its line and where it starts in `rest`.
  let carried: string | null = null;
  let carriedAt = 0;
  for (;;) {
    let raw: string;
    let rawAt: number;
    if (carried !== null) {
      raw = carried;
      rawAt = carriedAt;
      carried = null;
    } else {
      if (offset >= rest.length) break;
      const nl = rest.indexOf("\n", offset);
      const end = nl < 0 ? rest.length : nl + 1;
      raw = rest.slice(offset, end);
      rawAt = offset;
      offset = end;
    }
    const answerAt = internal ? rawAt : null;
    if (openBlock !== null) {
      const end = findCloseTag(raw, openBlock);
      if (end >= 0) {
        openBlock = null;
        // The answer on the closing tag's line starts past its spaces.
        const tail = raw.slice(end).trimStart();
        if (tail.length > 0) {
          carried = tail;
          carriedAt = rawAt + raw.length - tail.length;
        }
      }
      continue;
    }
    const complete = raw.endsWith("\n");
    const line = raw.trim();
    if (line.length === 0) {
      if (complete) continue;
      break;
    }
    // After a marker, a whole envelope with the answer after it on its line
    // ("<remote_reports>x</remote_reports> answer") is internal up to the answer.
    const tailAt = wholeEnvelopeTail(raw);
    if (tailAt !== null) {
      carried = raw.slice(tailAt);
      carriedAt = rawAt + tailAt;
      internal = true;
      afterRole = false;
      continue;
    }
    const envelope = envelopeLine(line);
    if (envelope?.kind === "openWithText" && !streaming && findCloseTag(rest.slice(offset), envelope.name) < 0) {
      return ["no", answerAt];
    }
    if (envelope !== null) {
      if (envelope.kind === "open" || envelope.kind === "openWithText") openBlock = envelope.name;
    } else if (!isGoatWakeLine(line)) {
      if (!complete) {
        if (streaming && mayStartEchoLine(raw, afterRole)) break;
        return ["no", answerAt];
      }
      if (isTurnEchoRoleLine(line)) {
        afterRole = true;
        continue;
      }
      return ["no", answerAt];
    }
    internal = true;
    afterRole = false;
  }
  return [internal ? "internal" : "pending", null];
}

/** The longest first unit (UTF-16 units) a placeholder may be before a leaked turn echo. */
const FIRST_UNIT_MAX_UTF16 = 256;

/**
 * The opening placeholder of a bot reply and everything after it: its first non-empty line, or a whole fenced block that
 * opens it (through its first closing fence line), when a line break follows. Null when that unit is longer than
 * {@link FIRST_UNIT_MAX_UTF16} or nothing follows it. Reads at most that much of `text`. Host twin: `first_unit_and_rest`.
 */
function firstUnitAndRest(text: string): readonly [string, string] | null {
  const body = text.trimStart();
  const head = body.slice(0, FIRST_UNIT_MAX_UTF16 + 1);
  let unitEnd: number;
  const ch = head.charAt(0);
  let open = 0;
  if (ch === "\u0060" || ch === "~") {
    while (open < head.length && head.charAt(open) === ch) open += 1;
  }
  if (open >= 3) {
    let pos = head.indexOf("\n") + 1;
    if (pos === 0) return null;
    for (;;) {
      const lineEnd = head.indexOf("\n", pos);
      if (lineEnd < 0) return null;
      const line = head.slice(pos, lineEnd).trim();
      let close = 0;
      while (close < line.length && line.charAt(close) === ch) close += 1;
      if (close >= open && close === line.length) {
        unitEnd = lineEnd;
        break;
      }
      pos = lineEnd + 1;
    }
  } else {
    unitEnd = head.indexOf("\n");
    if (unitEnd < 0) return null;
  }
  if (unitEnd > FIRST_UNIT_MAX_UTF16) return null;
  return [body.slice(0, unitEnd).trim(), body.slice(unitEnd + 1)];
}

/**
 * Whether a bot's whole message says nothing for the person: a silent marker (`NO_REPLY`, `[SILENT]`,
 * `nothing_to_do`, inline `` `NO_REPLY` ``, fenced ```` ```\nNO_REPLY\n``` ````, quoted "[SILENT]", NO_REPLY.) or a
 * placeholder such as "No response." or "(no reply)" that a model told to end its turn silently writes instead of
 * nothing, or such a first line followed by a leaked turn echo (`user` then `<USER_REQUEST>...`, or a
 * `[GOAT watchdog: ...]` wake). On a bot thread such a message is never a bubble. Only the whole reply matches ("No
 * response from the server yet." is an answer). Host twin: goat2-host-kit `push::silence::is_no_reply_placeholder`;
 * both run the shared vectors in botNotifyDedup.parity.json.
 */
export function isBotNoReplyPlaceholder(raw: string): boolean {
  const cleaned = stripLeafDirectives(raw);
  if (!cleaned.trim() && raw.trim()) return true;
  const text = stripInlineMarks(cleaned);
  if (isWholeNoReplyPlaceholder(text)) return true;
  const split = firstUnitAndRest(text);
  return split !== null && isWholeNoReplyPlaceholder(split[0]) && classifyTurnEcho(split[1], false) === "internal";
}

/**
 * Where the answer starts in a bot reply that opens with a placeholder (a marker line, or a whole fenced marker) and a
 * leaked turn echo before its answer (`NO_REPLY\n<USER_REQUEST>...</USER_REQUEST>\nThe result is ready.`, also
 * `<remote_reports>` blocks, GOAT wakes and role lines, and an answer on the line of a closing tag): the UTF-16 index of
 * the answer. 0 for any other reply, so one without such an echo keeps every character. The reply may still be
 * streaming. Host twin: goat2-host-kit `push::silence::stream_visible_start`; both run the `answerAfterEcho` vectors
 * in botNotifyDedup.parity.json.
 */
export function botNoReplyEchoAnswerStart(text: string): number {
  const split = firstUnitAndRest(text);
  if (split === null || !isWholeNoReplyPlaceholder(stripInlineMarks(split[0]))) return 0;
  const [kind, at] = classifyTurnEchoAt(split[1], true);
  return kind === "no" && at !== null ? text.length - split[1].length + at : 0;
}

/**
 * `text` from where its answer starts ({@link botNoReplyEchoAnswerStart}): a leading placeholder and the leaked turn
 * echo after it come off, the answer (from the closing tag on its line, if any) stays as it is. Any other text comes back
 * unchanged.
 */
export function stripLeadingNoReplyEcho(text: string): string {
  const start = botNoReplyEchoAnswerStart(text);
  return start === 0 ? text : text.slice(start);
}

/**
 * A streamed reply that starts with a complete placeholder line may still be a leaked turn echo as a whole: held until
 * text that is not internal comes (then all of it shows) or the reply ends. Never decided early: an answer may follow a
 * closed envelope. An echo is held however long it is (verifier finding on #6384).
 */
function couldBeMarkerThenEchoPrefix(text: string): boolean {
  const split = firstUnitAndRest(text);
  if (split === null || !isWholeNoReplyPlaceholder(split[0])) return false;
  return classifyTurnEcho(split[1], true) !== "no";
}

/** A streamed reply that opens with quotes or emphasis may still become a quoted silent marker ("[SIL, **NO_REP). */
function couldBeQuotedMarkerPrefix(text: string): boolean {
  const body = text.trimStart();
  if (body.length === 0 || !MARKER_QUOTE_CHARS.has(body.charAt(0))) return false;
  let start = 0;
  let end = body.length;
  while (start < end && (isSpace(body.charAt(start)) || MARKER_QUOTE_CHARS.has(body.charAt(start)))) start += 1;
  while (
    end > start &&
    (isSpace(body.charAt(end - 1)) || MARKER_QUOTE_CHARS.has(body.charAt(end - 1)) || MARKER_CLOSING_CHARS.has(body.charAt(end - 1)))
  ) {
    end -= 1;
  }
  const inner = body.slice(start, end);
  // Only an exact marker may be quoted: [SILENT] with a reason after it is not held.
  return inner.length === 0 || (couldBeSilentPrefix(inner) && !(inner.startsWith(SILENT_PREFIX) && inner.length > SILENT_PREFIX.length));
}

function couldBeSilentPrefix(text: string): boolean {
  const trimmed = text.trimStart();
  if (trimmed.length === 0) return true;
  if (trimmed.length <= SILENT_PREFIX.length) {
    if (SILENT_PREFIX.startsWith(trimmed)) return true;
  } else if (trimmed.startsWith(SILENT_PREFIX) && /^\s/u.test(trimmed.slice(SILENT_PREFIX.length))) {
    return true;
  }
  const body = trimmed.trimEnd();
  if (!isAscii(body)) return false;
  const lowerBody = body.toLowerCase();
  if (trimmed.length > body.length) {
    return SILENT_EXACT.has(lowerBody);
  }
  return SILENT_EXACT_LIST.some((marker) => marker.startsWith(lowerBody));
}

function couldBeNoReplyPhrasePrefix(text: string): boolean {
  const rest = text.replace(NO_REPLY_LEADING_WRAPPING, "");
  if (rest.length === 0) return true;
  const splitIdx = rest.search(NO_REPLY_NON_SEP_WRAPPING);
  if (splitIdx >= 0) {
    const body = rest.slice(0, splitIdx);
    const tail = rest.slice(splitIdx);
    if (!NO_REPLY_ALL_WRAPPING.test(tail)) return false;
    return NO_REPLY_PHRASES.has(noReplyCore(body));
  }
  if (couldBeSilentPrefix(rest)) return true;
  const coreTrimmed = noReplyCore(rest);
  if (NO_REPLY_PHRASES.has(coreTrimmed)) return true;
  const normalized = NO_REPLY_TRAILING_SEP.test(rest) ? `${coreTrimmed} ` : coreTrimmed;
  return NO_REPLY_PHRASE_LIST.some((phrase) => phrase.startsWith(normalized));
}

function couldBeCodeWrappedNoReplyPrefix(text: string): boolean {
  const trimmed = text.trimStart();
  if (!trimmed.startsWith("`") && !trimmed.startsWith("~")) return false;
  // Inline single-backtick prefix: "`", "`NO", "`NO_REPLY", "`NO_REPLY`"
  if (trimmed.startsWith("`") && !trimmed.startsWith("``")) {
    const rest = trimmed.slice(1);
    const closeIdx = rest.indexOf("`");
    if (closeIdx >= 0) {
      if (rest.slice(closeIdx + 1).trim().length > 0) return false;
      return isWholeNoReplyPlaceholder(rest.slice(0, closeIdx));
    }
    if (rest.includes("\n")) return false;
    return couldBeSilentPrefix(rest) || couldBeNoReplyPhrasePrefix(rest);
  }
  // Fenced code block prefix: "``", "```", "```text\nNO_REP", "```\nNO_REPLY\n``"
  const ch = trimmed.charAt(0);
  let openLen = 0;
  while (openLen < trimmed.length && trimmed.charAt(openLen) === ch) openLen += 1;
  if (openLen < 3) return openLen === trimmed.length;
  const nl = trimmed.indexOf("\n", openLen);
  if (nl < 0) {
    const info = trimmed.slice(openLen).trim();
    return info.length === 0 || (!/[\s`]/.test(info) && info.length <= 16);
  }
  const info = trimmed.slice(openLen, nl).trim();
  if (info.length > 0 && /[\s`]/.test(info)) return false;
  const body = trimmed.slice(nl + 1);
  const bodyTrimmed = body.trimStart();
  if (bodyTrimmed.length === 0) return true;
  const innerNl = bodyTrimmed.indexOf("\n");
  if (innerNl < 0) {
    return couldBeSilentPrefix(bodyTrimmed) || couldBeNoReplyPhrasePrefix(bodyTrimmed);
  }
  const firstLine = bodyTrimmed.slice(0, innerNl);
  // Inside code a directive is text a person asked to see.
  if (!isWholeNoReplyPlaceholder(firstLine)) return false;
  const after = bodyTrimmed.slice(innerNl + 1).trim();
  if (after.length === 0) return true;
  for (let i = 0; i < after.length; i++) {
    if (after.charAt(i) !== ch) return false;
  }
  return true;
}

/**
 * Whether a streaming bot reply prefix could still end up as a whole-reply no-reply placeholder (`NO_REPLY`,
 * `` `NO_REPLY` ``, ```` ```\nNO_REPLY\n``` ````, `No response.`, `[SILENT] ...`, etc.). Held until the stream
 * diverges or completes so the placeholder never flashes in chat.
 * Host twin: goat2-host-kit `push::silence::could_be_no_reply_placeholder_prefix`.
 */
export function couldBeBotNoReplyPlaceholderPrefix(raw: string): boolean {
  const text = stripInlineMarks(stripLeafDirectives(raw, true), true);
  if (isBotNoReplyPlaceholder(text) || couldBeMarkerThenEchoPrefix(text)) return true;
  if (utf8ByteLength(text, BOT_NO_REPLY_HOLD_MAX_BYTES) > BOT_NO_REPLY_HOLD_MAX_BYTES) return false;
  return (
    couldBeSilentPrefix(text) ||
    couldBeNoReplyPhrasePrefix(text) ||
    couldBeCodeWrappedNoReplyPrefix(text) ||
    couldBeQuotedMarkerPrefix(text)
  );
}

/**
 * Bot threads: the host owes a run one result per person's message it carries (its start inputs and accepted steers;
 * guards.rs `bind` / `sent`), and once every one has a session result (`goat_send_to_user` kind "result", source
 * "session") it owes nothing more and writes no last_answer mirror (`run_finished`). From then on any assistant_message
 * of the run is the model closing its turn ("전송했습니다.", "Sent.") and never a bubble. An ack never counts; a
 * message steered in after the result is owed its own answer, so the run's words show again until that one is sent.
 * Feed every line in log order; `hides(runId)` answers for an assistant message met at that point.
 */
export interface BotResultWatermarks {
  observe(line: LogLine): void;
  hides(runId: string | null): boolean;
  /** After the last line: when the run is answered in full, the time of its latest result, else null. */
  resultAt(runId: string | null): string | null;
  /** Runs answered in full (after every line observed so far). */
  hiddenRunIds(): Set<string>;
  /** What was observed so far, JSON-safe, to carry past a thread_reset (`botResultWatermarkSeed`). */
  snapshot(): BotResultWatermarkSeed;
}

/**
 * The watermarks' state carried past lines that are gone. A thread_reset replays from a checkpoint, which says nothing
 * about results, so without it the run's closing words ("전송했습니다.") would show again after the replay.
 */
export interface BotResultWatermarkSeed {
  readonly runs: ReadonlyArray<{
    readonly runId: string;
    readonly known: boolean;
    readonly inputs: readonly string[];
    readonly answered: readonly string[];
    /** The run's session results, each by its time and text, so a replayed result is never counted twice. */
    readonly results: readonly string[];
    readonly at: string | null;
    /** Inclusive-start, exclusive-end log seq intervals during which this run was answered in full. */
    readonly hiddenRanges?: ReadonlyArray<readonly [number, number | null]> | undefined;
  }>;
  readonly notPerson: readonly string[];
  /** The last log seq the seed covers; a replay may repeat lines up to it. */
  readonly throughSeq: number;
}

/** A seed keeps the newest runs and non-person inputs only: older runs get no more messages. */
const SEED_RUNS_KEPT = 32;
const SEED_NOT_PERSON_KEPT = 256;
/**
 * A replay starts at a checkpoint no older than the latest one the seed saw, so a span that ended before it can never
 * matter and is dropped; this cap only bounds a run that steers again and again with no checkpoint between.
 */
export const BOT_RESULT_SEED_RANGES_KEPT = 64;

interface RunAnswers {
  /** The person's messages the run carries, in the order they joined it. */
  readonly inputs: string[];
  readonly answered: Set<string>;
  readonly results: Set<string>;
  readonly hiddenRanges: Array<[number, number | null]>;
  at: string | null;
}

export function createBotResultWatermarks(seed?: BotResultWatermarkSeed): BotResultWatermarks {
  // Inputs that are not a person's message (a child's report, a system wake, an agent's send) are owed nothing.
  const notPerson = new Set<string>();
  const runs = new Map<string, RunAnswers>();
  // Runs whose start (and so every message they carry) is in view; a run seen only in part is never hidden.
  const known = new Set<string>();
  const run = (runId: string) => {
    let entry = runs.get(runId);
    if (!entry) {
      entry = { inputs: [], answered: new Set(), results: new Set(), hiddenRanges: [], at: null };
      runs.set(runId, entry);
    }
    return entry;
  };
  const syncHiddenRange = (runId: string, seq: number) => {
    const entry = runs.get(runId);
    if (!entry) return;
    const isAnswered =
      known.has(runId) && entry.results.size > 0 && entry.inputs.every((id) => entry.answered.has(id));
    const last = entry.hiddenRanges.at(-1);
    if (isAnswered) {
      if (!last || last[1] !== null) entry.hiddenRanges.push([seq, null]);
    } else if (last && last[1] === null) {
      last[1] = seq;
    }
  };
  const bind = (runId: string, inputId: string, seq: number) => {
    if (notPerson.has(inputId)) return;
    const entry = run(runId);
    if (!entry.inputs.includes(inputId)) entry.inputs.push(inputId);
    syncHiddenRange(runId, seq);
  };
  const learn = (inputId: string, person: boolean) => {
    if (person) notPerson.delete(inputId);
    else notPerson.add(inputId);
  };
  const answered = (runId: string | null) => {
    if (runId === null || !known.has(runId)) return null;
    const entry = runs.get(runId);
    return entry && entry.results.size > 0 && entry.inputs.every((id) => entry.answered.has(id)) ? entry : null;
  };
  // The seed joins once the lines pass what it covers (or after the last line), so a replay that repeats its lines
  // keeps log order; the join is a union, so what both saw counts once.
  let pending: BotResultWatermarkSeed | null = seed ?? null;
  let throughSeq = 0;
  let observedAny = false;
  let lastObservedSeq = 0;
  let lastCheckpointSeq = 0;
  const mergeHiddenRanges = (
    a: ReadonlyArray<readonly [number, number | null]>,
    b: ReadonlyArray<readonly [number, number | null]>,
  ): Array<[number, number | null]> => {
    const sorted = [...a, ...b]
      .map(([start, end]): [number, number | null] => [start, end])
      .sort((x, y) => x[0] - y[0]);
    const out: Array<[number, number | null]> = [];
    for (const [start, end] of sorted) {
      const prev = out.at(-1);
      if (!prev) {
        out.push([start, end]);
        continue;
      }
      if (prev[1] === null || start <= prev[1]) {
        prev[1] = prev[1] === null || end === null ? null : Math.max(prev[1], end);
      } else {
        out.push([start, end]);
      }
    }
    return out;
  };
  const settle = () => {
    const saved = pending;
    if (saved === null) return;
    pending = null;
    throughSeq = Math.max(throughSeq, saved.throughSeq);
    for (const id of saved.notPerson) notPerson.add(id);
    for (const one of saved.runs) {
      const entry = run(one.runId);
      entry.inputs.push(...one.inputs.filter((id) => !entry.inputs.includes(id)));
      for (const id of one.answered) entry.answered.add(id);
      for (const key of one.results) entry.results.add(key);
      if (one.hiddenRanges) {
        const merged = mergeHiddenRanges(one.hiddenRanges, entry.hiddenRanges);
        entry.hiddenRanges.splice(0, entry.hiddenRanges.length, ...merged);
      }
      if (one.at !== null && (entry.at === null || one.at > entry.at)) entry.at = one.at;
      if (one.known) known.add(one.runId);
    }
  };
  const hiddenByPendingAtSeq = (runId: string, seq: number): boolean => {
    const saved = pending;
    if (saved === null) return false;
    const one = saved.runs.find((candidate) => candidate.runId === runId);
    if (!one) return false;
    const live = runs.get(runId);
    if (one.hiddenRanges !== undefined) {
      const inRange = one.hiddenRanges.some(([start, end]) => seq >= start && (end === null || seq < end));
      if (!inRange) return false;
      if (live && live.inputs.some((id) => !one.inputs.includes(id) && !live.answered.has(id))) {
        return false;
      }
      return true;
    }
    const seedAnswered =
      one.known && one.results.length > 0 && one.inputs.every((id) => one.answered.includes(id));
    if (!seedAnswered) return false;
    if (live && live.inputs.some((id) => !one.answered.includes(id) && !live.answered.has(id))) {
      return false;
    }
    return true;
  };
  return {
    observe(line) {
      if (pending !== null && line.seq > pending.throughSeq) settle();
      observedAny = true;
      lastObservedSeq = line.seq;
      throughSeq = Math.max(throughSeq, line.seq);
      switch (line.type) {
        case "input.accepted":
          learn(line.inputId, line.from.kind === "user" && line.createdBy !== "agent");
          break;
        case "checkpoint":
          lastCheckpointSeq = Math.max(lastCheckpointSeq, line.seq);
          for (const q of [...line.fold.queuedInputs, ...(line.fold.steeredInputs ?? [])]) {
            learn(q.inputId, q.source.kind === "user" && q.createdBy !== "agent");
          }
          if (line.fold.activeRunId !== null) {
            known.add(line.fold.activeRunId);
            for (const id of line.fold.activeRunInputIds) bind(line.fold.activeRunId, id, line.seq);
            for (const q of line.fold.steeredInputs ?? []) bind(line.fold.activeRunId, q.inputId, line.seq);
          }
          break;
        case "run.started":
          known.add(line.runId);
          for (const id of line.inputIds) bind(line.runId, id, line.seq);
          break;
        case "input.delivered":
          if (line.outcome === "accepted") bind(line.runId, line.inputId, line.seq);
          else {
            const entry = runs.get(line.runId);
            const index = entry ? entry.inputs.indexOf(line.inputId) : -1;
            if (entry && index >= 0) entry.inputs.splice(index, 1);
            entry?.answered.delete(line.inputId);
            syncHiddenRange(line.runId, line.seq);
          }
          break;
        case "user.notified":
          if (line.runId !== null && line.kind === "result" && line.source === "session" && line.text.trim().length > 0 && !isBotNoReplyPlaceholder(line.text)) {
            const entry = run(line.runId);
            const key = line.at + "\u0000" + line.text.trim();
            if (entry.results.has(key)) break;
            entry.results.add(key);
            entry.at = line.at;
            // Each result answers the oldest message still owed one (guards.rs `sent`); later ones are more bubbles.
            const owed = entry.inputs.find((id) => !entry.answered.has(id));
            if (owed !== undefined) entry.answered.add(owed);
            syncHiddenRange(line.runId, line.seq);
          }
          break;
        default:
          break;
      }
    },
    hides: (runId) => {
      if (runId === null) return false;
      if (!observedAny) {
        settle();
        return answered(runId) !== null;
      }
      if (answered(runId) !== null) return true;
      return pending !== null && hiddenByPendingAtSeq(runId, lastObservedSeq);
    },
    resultAt: (runId) => {
      settle();
      return answered(runId)?.at ?? null;
    },
    hiddenRunIds: () => {
      settle();
      return new Set([...runs.keys()].filter((runId) => answered(runId) !== null));
    },
    snapshot: () => {
      settle();
      return {
        runs: [...runs.entries()]
          .filter(([runId, entry]) => known.has(runId) || entry.results.size > 0)
          .slice(-SEED_RUNS_KEPT)
          .map(([runId, entry]) => ({
            runId,
            known: known.has(runId),
            inputs: [...entry.inputs],
            answered: [...entry.answered],
            results: [...entry.results],
            at: entry.at,
            ...((ranges) => (ranges.length > 0 ? { hiddenRanges: ranges } : {}))(
              entry.hiddenRanges
                .filter(([, end]) => end === null || end > lastCheckpointSeq)
                .slice(-BOT_RESULT_SEED_RANGES_KEPT)
                .map(([start, end]): readonly [number, number | null] => [start, end]),
            ),
          })),
        notPerson: [...notPerson].slice(-SEED_NOT_PERSON_KEPT),
        throughSeq,
      };
    },
  };
}

/** The seed a thread view keeps across a thread_reset: the previous seed, then every line the reset drops. */
export function botResultWatermarkSeed(
  previous: BotResultWatermarkSeed | undefined,
  dropped: readonly LogLine[],
): BotResultWatermarkSeed | undefined {
  if (previous === undefined && dropped.length === 0) return undefined;
  const watermarks = createBotResultWatermarks(previous);
  for (const line of dropped) watermarks.observe(line);
  return watermarks.snapshot();
}

export interface BotNotifyDeduper {
  acceptAssistantMessage(runId: string | null, text: string): boolean;
  acceptUserNotified(runId: string | null, kind: string, text: string): boolean;
}

export function createBotNotifyDeduper(): BotNotifyDeduper {
  const assistantByRun = new Map<string, Set<string>>();
  const notifiedByRun = new Map<string, Set<string>>();
  const acksByRun = new Map<string, Set<string>>();

  const addTo = (map: Map<string, Set<string>>, runId: string, value: string) => {
    let set = map.get(runId);
    if (!set) {
      set = new Set<string>();
      map.set(runId, set);
    }
    set.add(value);
  };

  return {
    acceptAssistantMessage(runId, text) {
      const norm = normalizeBotBubbleText(text);
      if (runId !== null && norm.length > 0) {
        if (notifiedByRun.get(runId)?.has(norm)) return false;
        addTo(assistantByRun, runId, norm);
      }
      return true;
    },
    acceptUserNotified(runId, kind, text) {
      const norm = normalizeBotBubbleText(text);
      if (norm.length === 0) return false;
      if (runId !== null) {
        if (kind === "ack") addTo(acksByRun, runId, norm);
        const seenAssistant = assistantByRun.get(runId);
        if (seenAssistant?.has(norm)) return false;
        if (notifiedByRun.get(runId)?.has(norm)) return false;
        // Host guards::final_text strips a repeated leading ack from `last_answer`; dedupe that suffix mirror too.
        if (kind === "result" && seenAssistant && seenAssistant.size > 0) {
          const acks = acksByRun.get(runId);
          if (acks) {
            for (const ack of acks) {
              if (seenAssistant.has(`${ack} ${norm}`)) return false;
            }
          }
        }
        addTo(notifiedByRun, runId, norm);
      }
      return true;
    },
  };
}

/** Old hosts can send the closing control as a fresh answer. Keep only a known answer from this conversation. */
export function visibleBotCard(card: ThreadCard, previous?: ThreadCard): ThreadCard {
  if (card.kind !== "bot" || !card.latestAnswerExcerpt || !isBotNoReplyPlaceholder(card.latestAnswerExcerpt)) return card;
  const prior = previous?.kind === "bot" && previous.epoch === card.epoch && previous.botId === card.botId &&
    previous.latestAnswerExcerpt && !isBotNoReplyPlaceholder(previous.latestAnswerExcerpt) ? previous : undefined;
  return {
    ...card,
    latestAnswerExcerpt: prior?.latestAnswerExcerpt ?? "",
    lastActivityAt: prior?.lastActivityAt ?? prior?.createdAt ?? prior?.updatedAt ?? null,
    unread: card.needsYou || card.openAsks || card.openResends ? card.unread === true : prior?.unread === true && card.unread === true,
  };
}

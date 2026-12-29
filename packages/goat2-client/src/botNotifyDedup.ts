// Parity-Pair: crates/goat2-client-core/src/internal_delivery/turn_echo.rs
// Parity-Pair: crates/goat2-client-core/src/mobile_ui_contracts/feed_rules.rs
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
// Wrapping punctuation class; non-global so test() keeps no lastIndex, all BMP.
const NO_REPLY_WRAPPING_CHAR = /[\s()[\]<>*`~_"'.!…\-—–。]/u;
const NO_REPLY_LEADING_WRAPPING = /^[\s()[\]<>*`~_"'.!…\-—–。]+/u;
const NO_REPLY_ALL_WRAPPING = /^[\s()[\]<>*`~_"'.!…\-—–。]*$/u;
const NO_REPLY_NON_SEP_WRAPPING = /[()[\]<>*`~."'!…—–。]/u;
const NO_REPLY_TRAILING_SEP = /[\s_-]$/u;
const NO_REPLY_CORE_MAX_CODE_POINTS = Math.max(
  ...NO_REPLY_PHRASE_LIST.map((phrase) => Array.from(phrase.replace(/\s/gu, "")).length),
);

/** Upper bound on UTF-8 bytes held while an incomplete prefix could still become a bot no-reply placeholder. */
export const BOT_NO_REPLY_HOLD_MAX_BYTES = 64;

/** Early-exits once non-wrapping code points exceed any phrase length. */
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

// Brackets stay so [SILENT] keeps its own.
const MARKER_QUOTE_CHARS = new Set(['"', "'", "*", "~", "_", ">", "`", "\u201c", "\u201d", "\u2018", "\u2019"]);
const MARKER_CLOSING_CHARS = new Set([".", "!", "\u3002", "\u2026"]);
const QUOTED_MARKER_MAX_CHARS = 128;

function isSpace(char: string): boolean {
  return /\s/u.test(char);
}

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

function isSilentMarkerText(trimmed: string): boolean {
  if (trimmed.length <= SILENT_EXACT_MAX_LENGTH && isAscii(trimmed) && SILENT_EXACT.has(trimmed.toLowerCase())) {
    return true;
  }
  return trimmed === SILENT_PREFIX || /^\[SILENT\]\s/u.test(trimmed);
}

// Exact marker without a reason, so list items like "* [SILENT] Build failed." stay answers.
function isExactSilentMarker(text: string): boolean {
  return (
    text === SILENT_PREFIX ||
    (text.length <= SILENT_EXACT_MAX_LENGTH && isAscii(text) && SILENT_EXACT.has(text.toLowerCase()))
  );
}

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

// Prompt-template markers emitted when a model echoes its next-turn template after NO_REPLY.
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
const GOAT_WAKE_PREFIX = "[GOAT ";

function asciiEqualsLower(part: string, word: string): boolean {
  return part.length === word.length && isAscii(part) && part.toLowerCase() === word;
}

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

type TurnEcho = "no" | "pending" | "internal";

function templateTagName(rest: string): string | null {
  let end = 0;
  while (end < rest.length && rest.charAt(end) !== ">" && !isSpace(rest.charAt(end))) end += 1;
  if (end === rest.length) return null;
  const name = rest.slice(0, end);
  return TURN_ECHO_TAGS.some((tag) => asciiEqualsLower(name, tag)) ? name : null;
}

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

// openWithText is a block only when a closing tag follows; a space + prose after a tag is not.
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

// Start index of answer text after a closed envelope on the same line, or null.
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

function classifyTurnEcho(rest: string, streaming: boolean): TurnEcho {
  return classifyTurnEchoAt(rest, streaming)[0];
}

// Returns [classification, UTF-16 answer start index in rest].
function classifyTurnEchoAt(rest: string, streaming: boolean): readonly [TurnEcho, number | null] {
  let openBlock: string | null = null;
  let afterRole = false;
  let internal = false;
  let offset = 0;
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

const FIRST_UNIT_MAX_UTF16 = 256;

// Splits a leading line or whole fenced block (<= FIRST_UNIT_MAX_UTF16 UTF-16 units) from what follows.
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

/** True when the entire bot reply is a silent marker, no-reply phrase, or marker + leaked turn echo. */
export function isBotNoReplyPlaceholder(raw: string): boolean {
  const cleaned = stripLeafDirectives(raw);
  if (!cleaned.trim() && raw.trim()) return true;
  const text = stripInlineMarks(cleaned);
  if (isWholeNoReplyPlaceholder(text)) return true;
  const split = firstUnitAndRest(text);
  return split !== null && isWholeNoReplyPlaceholder(split[0]) && classifyTurnEcho(split[1], false) === "internal";
}

/** UTF-16 index where the visible answer starts after a leading placeholder + leaked turn echo, or 0. */
export function botNoReplyEchoAnswerStart(text: string): number {
  const split = firstUnitAndRest(text);
  if (split === null || !isWholeNoReplyPlaceholder(stripInlineMarks(split[0]))) return 0;
  const [kind, at] = classifyTurnEchoAt(split[1], true);
  return kind === "no" && at !== null ? text.length - split[1].length + at : 0;
}

export function stripLeadingNoReplyEcho(text: string): string {
  const start = botNoReplyEchoAnswerStart(text);
  return start === 0 ? text : text.slice(start);
}

// Held without byte cap until non-internal text arrives or the reply ends.
function couldBeMarkerThenEchoPrefix(text: string): boolean {
  const split = firstUnitAndRest(text);
  if (split === null || !isWholeNoReplyPlaceholder(split[0])) return false;
  return classifyTurnEcho(split[1], true) !== "no";
}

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

/** True while a streaming bot prefix could still become a no-reply placeholder (held to prevent chat flash). */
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
 * Tracks per-run person inputs vs session results; once every bound input has a result,
 * subsequent assistant_message items on that run are closing chatter and hidden.
 */
export interface BotResultWatermarks {
  observe(line: LogLine): void;
  hides(runId: string | null): boolean;
  resultAt(runId: string | null): string | null;
  hiddenRunIds(): Set<string>;
  snapshot(): BotResultWatermarkSeed;
}

/** Watermark state carried across thread_reset checkpoint replays. */
export interface BotResultWatermarkSeed {
  readonly runs: ReadonlyArray<{
    readonly runId: string;
    readonly known: boolean;
    readonly inputs: readonly string[];
    readonly answered: readonly string[];
    readonly results: readonly string[];
    readonly at: string | null;
    readonly hiddenRanges?: ReadonlyArray<readonly [number, number | null]> | undefined;
  }>;
  readonly notPerson: readonly string[];
  readonly throughSeq: number;
}

const SEED_RUNS_KEPT = 32;
const SEED_NOT_PERSON_KEPT = 256;
export const BOT_RESULT_SEED_RANGES_KEPT = 64;

interface RunAnswers {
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
  // Seed joins once replay seq passes throughSeq so log order is preserved.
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

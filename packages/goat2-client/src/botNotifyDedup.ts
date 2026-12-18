// Shared pure helpers for bot thread `user.notified` multi-bubble dedup and user request message ids.
// Lives in @goat2/client so both GOAT 2 (`bot-home/`) and the v1 seam (`projectThread.ts`)
// share identical logic without going through the web surfaces barrel.
import type { LogLine } from "@goat2/contracts-rs";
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
const SILENT_EXACT_LIST = ["nothing_to_do", "[nothing_to_do]", "no_report", "no_reply"] as const;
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
// Brackets, emphasis, quotes and closing punctuation; never backticks (a marker quoted as code is ordinary text).
// One character of that class; non-global, so `test` keeps no lastIndex. Every member is one BMP unit.
const NO_REPLY_WRAPPING_CHAR = /[\s()[\]<>*_"'.!…\-—–。]/u;
const NO_REPLY_LEADING_WRAPPING = /^[\s()[\]<>*_"'.!…\-—–。]+/u;
const NO_REPLY_ALL_WRAPPING = /^[\s()[\]<>*_"'.!…\-—–。]*$/u;
const NO_REPLY_NON_SEP_WRAPPING = /[()[\]<>*."'!…—–。]/u;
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

/**
 * Whether a bot's whole message says nothing for the person: a silent marker (`NO_REPLY`, `[SILENT]`,
 * `nothing_to_do`, inline `` `NO_REPLY` ``, or fenced ```` ```\nNO_REPLY\n``` ````) or a placeholder such as
 * "No response." or "(no reply)" that a model told to end its turn silently writes instead of nothing.
 * On a bot thread such a message is never a bubble. Only the whole reply matches ("No response from the server yet."
 * is an answer). Host twin: goat2-host-kit `push::silence::is_no_reply_placeholder`.
 */
export function isBotNoReplyPlaceholder(text: string): boolean {
  const rawTrimmed = text.trim();
  if (rawTrimmed.length === 0) return false;
  const trimmed = unwrapWholeCodeMarker(rawTrimmed);
  if (trimmed.length === 0) return false;
  if (trimmed.length <= SILENT_EXACT_MAX_LENGTH && isAscii(trimmed) && SILENT_EXACT.has(trimmed.toLowerCase())) {
    return true;
  }
  if (trimmed === SILENT_PREFIX || /^\[SILENT\]\s/u.test(trimmed)) return true;
  if (exceedsNoReplyCoreBudget(trimmed)) return false;
  return NO_REPLY_PHRASES.has(noReplyCore(stripNoReplyWrapping(trimmed)));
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
      return isBotNoReplyPlaceholder(rest.slice(0, closeIdx));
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
  if (!isBotNoReplyPlaceholder(firstLine)) return false;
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
export function couldBeBotNoReplyPlaceholderPrefix(text: string): boolean {
  if (isBotNoReplyPlaceholder(text)) return true;
  if (utf8ByteLength(text, BOT_NO_REPLY_HOLD_MAX_BYTES) > BOT_NO_REPLY_HOLD_MAX_BYTES) return false;
  return couldBeSilentPrefix(text) || couldBeNoReplyPhrasePrefix(text) || couldBeCodeWrappedNoReplyPrefix(text);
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
 * matter and is dropped; this cap only bounds a run that steers again and again with no checkpoint between (same in
 * client-runtime).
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
          if (line.runId !== null && line.kind === "result" && line.source === "session" && line.text.trim().length > 0) {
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

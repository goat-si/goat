import type { Fold, LogLine } from "@goat2/contracts-rs";
import { isBotNoReplyPlaceholder } from "@goat2/client/bot-notify-dedup";
import type * as DateTime from "effect/DateTime";

export interface Goat2UserNotifiedDraft {
  readonly seq: number;
  readonly runId: string | null;
  readonly kind: string;
  readonly source?: string;
  readonly text: string;
  readonly at: DateTime.Utc;
  /** A session result that leaves the run nothing more to answer (createGoat2ResultWatermarks). */
  readonly answersRun?: boolean;
  /** goat2_p7_host_events S2: the stalled worker a watchdog notice is about (Stop / Keep waiting act on it). */
  readonly stall?: { readonly threadId: string; readonly runId: string; readonly lastActivityAt: string };
}

/** The host's own notice on a bot thread (S2 watchdog stall, S3 missed routine firing): a quiet system notice in the
 * conversation, never the bot's reply (the web timeline's rule, apps/web projectThread.ts). */
export function isHostNotice(entry: Pick<Goat2UserNotifiedDraft, "kind" | "source">): boolean {
  return entry.kind === "notice" && (entry.source === "watchdog" || entry.source === "routine");
}

const SENTENCE_END = /[.!?…。！？]$/u;

/**
 * Bot threads: the host owes a run one result per person's message it carries (its start inputs and accepted steers,
 * `guards::bind`), each session result (`goat_send_to_user` kind "result", source "session") answering the oldest one
 * still owed (`guards::sent`), and once every one is answered it owes nothing more and writes no last_answer
 * mirror (`guards::run_finished`, `crates/goat2-host-core/src/bot/guards.rs`). From then on any assistant_message of the run is
 * the model closing its turn ("전송했습니다.", "Sent.") and never a bubble. An ack never counts; a message steered in
 * after a result is owed its own answer, so the run's words show again until that one is sent. Same rule as web
 * `apps/web/src/host/botNotifyDedup.ts`. Observe every line in log order; `hides(runId)` answers at that point.
 */
export interface Goat2ResultWatermarks {
  /**
   * What earlier watermarks learned from lines no longer retained (`snapshot`): a trimmed log, or the history before a
   * `thread_reset`, whose replay starts at a checkpoint and so may lack the run's result. It joins in once the observed
   * lines pass `seed.throughSeq` (or at `settle`), so a replay that repeats the seed's own lines keeps log order and
   * counts each result once.
   */
  readonly restore: (seed: Goat2ResultWatermarkSeed) => void;
  /** Joins a restored seed the observed lines have not passed yet; call after the last line. */
  readonly settle: () => void;
  /** The runs and inputs observed so far (settled), JSON-safe, to carry past a trim or reset (`restore`). */
  readonly snapshot: () => Goat2ResultWatermarkSeed;
  /**
   * The state before the retained lines (a trimmed log's fold, or the checkpoint a subscription starts from): the
   * active run and the messages it carries. A run whose start is in neither is never hidden, since its messages and
   * which of them a result answered are unknown.
   */
  readonly seedFold: (fold: Fold) => void;
  readonly observe: (line: LogLine) => void;
  readonly hides: (runId: string | null) => boolean;
  /** Runs answered in full, after every line observed so far. */
  readonly hiddenRunIds: () => Set<string>;
}

/**
 * The watermarks' state carried past lines that are gone. Fold checkpoints say nothing about results, so without it a
 * checkpoint replay after a delivered result would show the run's closing words ("전송했습니다.") again.
 */
export interface Goat2ResultWatermarkSeed {
  readonly runs: ReadonlyArray<{
    readonly runId: string;
    readonly known: boolean;
    readonly inputs: ReadonlyArray<string>;
    readonly answered: ReadonlyArray<string>;
    /** The run's session results, each by its time and text, so a replayed result is never counted twice. */
    readonly results: ReadonlyArray<string>;
    /**
     * Log seq intervals [start, end) during which the run was answered in full (end null: still is), started by the
     * seq of the result that answered it and ended by a message steered in after it. A replay that repeats the seed's
     * own lines asks them before the seed joins, so a closing line met after a result stays hidden without counting
     * the replayed result or steers twice. Spans that ended before the latest checkpoint seen are dropped.
     */
    readonly hiddenRanges?: ReadonlyArray<readonly [number, number | null]> | undefined;
  }>;
  readonly notPerson: ReadonlyArray<string>;
  /** The last log seq the seed covers; lines up to it may come again in a replay. */
  readonly throughSeq: number;
}

/** A seed keeps the newest runs and non-person inputs only: older runs get no more messages. */
const SEED_RUNS_KEPT = 32;
const SEED_NOT_PERSON_KEPT = 256;
/**
 * A replay starts at a checkpoint no older than the latest one the seed saw, so a span that ended before it can never
 * matter and is dropped; this cap only bounds a run that steers again and again with no checkpoint between (same in
 * web botNotifyDedup.ts).
 */
export const SEED_RANGES_KEPT = 64;

interface RunAnswers {
  /** The person's messages the run carries, in the order they joined it. */
  readonly inputs: Array<string>;
  readonly answered: Set<string>;
  readonly results: Set<string>;
  readonly hiddenRanges: Array<[number, number | null]>;
}

type SeqRange = readonly [number, number | null];

function mergeRanges(a: ReadonlyArray<SeqRange>, b: ReadonlyArray<SeqRange>): Array<[number, number | null]> {
  const out: Array<[number, number | null]> = [];
  for (const [start, end] of [...a, ...b].sort((x, y) => x[0] - y[0])) {
    const prev = out.at(-1);
    if (prev !== undefined && (prev[1] === null || start <= prev[1])) {
      prev[1] = prev[1] === null || end === null ? null : Math.max(prev[1], end);
    } else {
      out.push([start, end]);
    }
  }
  return out;
}

export function createGoat2ResultWatermarks(): Goat2ResultWatermarks {
  // Inputs that are not a person's message (a child's report, a system wake, an agent's send) are owed nothing.
  const notPerson = new Set<string>();
  const runs = new Map<string, RunAnswers>();
  // Runs whose start (and so every message they carry) is in view.
  const known = new Set<string>();
  const run = (runId: string): RunAnswers => {
    let entry = runs.get(runId);
    if (entry === undefined) {
      entry = { inputs: [], answered: new Set(), results: new Set(), hiddenRanges: [] };
      runs.set(runId, entry);
    }
    return entry;
  };
  const isAnswered = (runId: string, entry: RunAnswers): boolean =>
    known.has(runId) && entry.results.size > 0 && entry.inputs.every((id) => entry.answered.has(id));
  // Opens a range at the seq that answers the run in full and closes it at the seq that owes it a message again.
  const syncRange = (runId: string, seq: number) => {
    const entry = runs.get(runId);
    if (entry === undefined) return;
    const last = entry.hiddenRanges.at(-1);
    if (isAnswered(runId, entry)) {
      if (last === undefined || last[1] !== null) entry.hiddenRanges.push([seq, null]);
    } else if (last !== undefined && last[1] === null) {
      last[1] = seq;
    }
  };
  const bind = (runId: string, inputId: string, seq: number | null) => {
    if (notPerson.has(inputId)) return;
    const entry = run(runId);
    if (!entry.inputs.includes(inputId)) entry.inputs.push(inputId);
    if (seq !== null) syncRange(runId, seq);
  };
  const learn = (inputId: string, person: boolean) => {
    if (person) notPerson.delete(inputId);
    else notPerson.add(inputId);
  };
  const answered = (runId: string | null): boolean => {
    if (runId === null || !known.has(runId)) return false;
    const entry = runs.get(runId);
    return entry !== undefined && isAnswered(runId, entry);
  };
  let pending: Goat2ResultWatermarkSeed | null = null;
  let throughSeq = 0;
  let lastObservedSeq: number | null = null;
  let lastCheckpointSeq = 0;
  // Union: what both the seed and the replayed lines saw counts once.
  const settle = () => {
    const seed = pending;
    if (seed === null) return;
    pending = null;
    throughSeq = Math.max(throughSeq, seed.throughSeq);
    for (const id of seed.notPerson) notPerson.add(id);
    for (const saved of seed.runs) {
      const entry = run(saved.runId);
      for (const id of saved.inputs) if (!entry.inputs.includes(id)) entry.inputs.push(id);
      for (const id of saved.answered) entry.answered.add(id);
      for (const key of saved.results) entry.results.add(key);
      if (saved.hiddenRanges !== undefined) {
        entry.hiddenRanges.splice(0, entry.hiddenRanges.length, ...mergeRanges(saved.hiddenRanges, entry.hiddenRanges));
      }
      if (saved.known) known.add(saved.runId);
    }
  };
  // Before the seed joins: the run was answered in full at this seq of the log the seed saw, and the replayed lines
  // have not bound a message the seed never knew that is still owed its answer.
  const hiddenByPending = (runId: string, seq: number): boolean => {
    const saved = pending?.runs.find((candidate) => candidate.runId === runId);
    if (saved === undefined || saved.hiddenRanges === undefined) return false;
    if (!saved.hiddenRanges.some(([start, end]) => seq >= start && (end === null || seq < end))) return false;
    const live = runs.get(runId);
    return live === undefined || !live.inputs.some((id) => !saved.inputs.includes(id) && !live.answered.has(id));
  };
  const seedFold = (fold: Fold) => {
    for (const q of [...fold.queuedInputs, ...(fold.steeredInputs ?? [])]) {
      learn(q.inputId, q.source.kind === "user" && q.createdBy !== "agent");
    }
    if (fold.activeRunId === null) return;
    known.add(fold.activeRunId);
    for (const id of fold.activeRunInputIds) bind(fold.activeRunId, id, lastObservedSeq);
    for (const q of fold.steeredInputs ?? []) bind(fold.activeRunId, q.inputId, lastObservedSeq);
  };
  return {
    restore: (seed) => {
      settle();
      pending = seed;
    },
    settle,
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
            ...((ranges) => (ranges.length > 0 ? { hiddenRanges: ranges } : {}))(
              entry.hiddenRanges
                .filter(([, end]) => end === null || end > lastCheckpointSeq)
                .slice(-SEED_RANGES_KEPT)
                .map(([start, end]): readonly [number, number | null] => [start, end]),
            ),
          })),
        notPerson: [...notPerson].slice(-SEED_NOT_PERSON_KEPT),
        throughSeq,
      };
    },
    seedFold,
    observe: (line) => {
      if (pending !== null && line.seq > pending.throughSeq) settle();
      lastObservedSeq = line.seq;
      throughSeq = Math.max(throughSeq, line.seq);
      switch (line.type) {
        case "input.accepted":
          learn(line.inputId, line.from.kind === "user" && line.createdBy !== "agent");
          return;
        case "checkpoint":
          lastCheckpointSeq = Math.max(lastCheckpointSeq, line.seq);
          seedFold(line.fold);
          return;
        case "run.started":
          known.add(line.runId);
          for (const id of line.inputIds) bind(line.runId, id, line.seq);
          return;
        case "input.delivered": {
          if (line.outcome === "accepted") {
            bind(line.runId, line.inputId, line.seq);
            return;
          }
          const entry = runs.get(line.runId);
          if (entry === undefined) return;
          const index = entry.inputs.indexOf(line.inputId);
          if (index >= 0) entry.inputs.splice(index, 1);
          entry.answered.delete(line.inputId);
          syncRange(line.runId, line.seq);
          return;
        }
        case "user.notified": {
          if (line.runId === null || !isSessionResult(line)) return;
          const entry = run(line.runId);
          const key = line.at + "\u0000" + line.text.trim();
          if (entry.results.has(key)) return;
          entry.results.add(key);
          const owed = entry.inputs.find((id) => !entry.answered.has(id));
          if (owed !== undefined) entry.answered.add(owed);
          syncRange(line.runId, line.seq);
          return;
        }
        default:
          return;
      }
    },
    hides: (runId) => {
      if (answered(runId)) return true;
      return runId !== null && pending !== null && lastObservedSeq !== null && hiddenByPending(runId, lastObservedSeq);
    },
    hiddenRunIds: () => {
      settle();
      return new Set([...runs.keys()].filter(answered));
    },
  };
}

export function isSessionResult(entry: {
  readonly kind: string;
  readonly source?: string | undefined;
  readonly text: string;
}): boolean {
  return entry.kind === "result" && entry.source === "session" && entry.text.trim().length > 0;
}

const postResultRunsByLines = new WeakMap<
  ReadonlyArray<LogLine>,
  { readonly fold: Fold | null; readonly seed: Goat2ResultWatermarkSeed | undefined; readonly runs: ReadonlySet<string> }
>();

/** The runs a bot thread's log says are answered in full (see `createGoat2ResultWatermarks`). */
export function goat2PostResultRunIds(
  lines: ReadonlyArray<LogLine>,
  fold: Fold | null = null,
  seed?: Goat2ResultWatermarkSeed,
): ReadonlySet<string> {
  const cached = postResultRunsByLines.get(lines);
  if (cached !== undefined && cached.fold === fold && cached.seed === seed) return cached.runs;
  const watermarks = createGoat2ResultWatermarks();
  if (seed !== undefined) watermarks.restore(seed);
  if (fold !== null) watermarks.seedFold(fold);
  for (const line of lines) watermarks.observe(line);
  const runs = watermarks.hiddenRunIds();
  postResultRunsByLines.set(lines, { fold, seed, runs });
  return runs;
}

/**
 * The seed to carry past lines that leave the retained log: the previous seed and fold, then the leaving lines in
 * order. `thread_reset` passes every retained line; a trim passes the evicted ones.
 */
export function goat2ResultWatermarkSeed(
  previous: Goat2ResultWatermarkSeed | undefined,
  fold: Fold | null,
  leaving: ReadonlyArray<LogLine>,
): Goat2ResultWatermarkSeed | undefined {
  if (previous === undefined && leaving.length === 0) return undefined;
  const watermarks = createGoat2ResultWatermarks();
  if (previous !== undefined) watermarks.restore(previous);
  if (fold !== null) watermarks.seedFold(fold);
  for (const line of leaving) watermarks.observe(line);
  return watermarks.snapshot();
}

/**
 * Matches `guards::final_text` (`crates/goat2-host-core/src/bot/guards.rs:355`):
 * when `run_finished` strips a repeated ack prefix from `last_answer`, the emitted
 * `user.notified` (`kind: "result"`, `source: "session"`) is the trimmed suffix of
 * the run's completed `assistant_message`.
 */
function isFinalTextMirror(assistantText: string, notifiedText: string): boolean {
  if (assistantText === notifiedText) return true;
  if (assistantText.length <= notifiedText.length) return false;
  if (!assistantText.endsWith(notifiedText)) return false;
  const prefixRaw = assistantText.slice(0, assistantText.length - notifiedText.length);
  if (!/\s$/u.test(prefixRaw)) return false;
  const prefix = prefixRaw.trim();
  return prefix.length > 0 && SENTENCE_END.test(prefix);
}

/**
 * Selects `user.notified` lines to project as synthetic `assistant_message` items on bot
 * threads: preserves every distinct `user.notified` log event (including host-written
 * `fixed`/`fallback` receipts and null-run notices), skipping only `source === "session"`
 * events that demonstrably mirror an unconsumed completed or live-streaming `assistant_message`
 * of the same non-null `runId` (each assistant item consumes at most one mirror match).
 */
export function selectProjectedUserNotified(input: {
  readonly lines: ReadonlyArray<Goat2UserNotifiedDraft>;
  readonly completedAssistantTextsByRun: ReadonlyMap<string, ReadonlyArray<string>>;
  readonly activeRunId: string | null;
  readonly activeStreamingTexts: ReadonlyArray<string>;
}): Array<Goat2UserNotifiedDraft> {
  if (input.lines.length === 0) return [];
  const remainingByRun = new Map<string, Array<string>>();
  for (const [runId, texts] of input.completedAssistantTextsByRun) {
    remainingByRun.set(runId, [...texts]);
  }
  const remainingStreaming = [...input.activeStreamingTexts];
  const selected: Array<Goat2UserNotifiedDraft> = [];

  for (const entry of input.lines) {
    const trimmed = entry.text.trim();
    if (trimmed.length === 0) continue;
    // A placeholder result ("NO_REPLY", "No response.") an older host sent as the bot's reply says nothing: no bubble.
    if (entry.kind === "result" && isBotNoReplyPlaceholder(trimmed)) continue;
    if (entry.runId !== null && entry.source === "session") {
      const completed = remainingByRun.get(entry.runId);
      if (completed !== undefined && completed.length > 0) {
        const allowSuffixMirror = entry.kind === "result";
        const matchIdx = completed.findIndex((text) =>
          allowSuffixMirror ? isFinalTextMirror(text, trimmed) : text === trimmed,
        );
        if (matchIdx >= 0) {
          completed.splice(matchIdx, 1);
          continue;
        }
      }
      if (entry.runId === input.activeRunId && remainingStreaming.length > 0) {
        const streamIdx = remainingStreaming.indexOf(trimmed);
        if (streamIdx >= 0) {
          remainingStreaming.splice(streamIdx, 1);
          continue;
        }
      }
    }
    selected.push({ ...entry, text: trimmed });
  }
  return selected;
}

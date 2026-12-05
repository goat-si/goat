import type { Fold, LogLine } from "@goat2/contracts-rs";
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

interface RunAnswers {
  /** The person's messages the run carries, in the order they joined it. */
  readonly inputs: Array<string>;
  readonly answered: Set<string>;
  results: number;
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
      entry = { inputs: [], answered: new Set(), results: 0 };
      runs.set(runId, entry);
    }
    return entry;
  };
  const bind = (runId: string, inputId: string) => {
    if (notPerson.has(inputId)) return;
    const entry = run(runId);
    if (!entry.inputs.includes(inputId)) entry.inputs.push(inputId);
  };
  const learn = (inputId: string, person: boolean) => {
    if (person) notPerson.delete(inputId);
    else notPerson.add(inputId);
  };
  const answered = (runId: string | null): boolean => {
    if (runId === null || !known.has(runId)) return false;
    const entry = runs.get(runId);
    return entry !== undefined && entry.results > 0 && entry.inputs.every((id) => entry.answered.has(id));
  };
  const seedFold = (fold: Fold) => {
    for (const q of [...fold.queuedInputs, ...(fold.steeredInputs ?? [])]) {
      learn(q.inputId, q.source.kind === "user" && q.createdBy !== "agent");
    }
    if (fold.activeRunId === null) return;
    known.add(fold.activeRunId);
    for (const id of fold.activeRunInputIds) bind(fold.activeRunId, id);
    for (const q of fold.steeredInputs ?? []) bind(fold.activeRunId, q.inputId);
  };
  return {
    seedFold,
    observe: (line) => {
      switch (line.type) {
        case "input.accepted":
          learn(line.inputId, line.from.kind === "user" && line.createdBy !== "agent");
          return;
        case "checkpoint":
          seedFold(line.fold);
          return;
        case "run.started":
          known.add(line.runId);
          for (const id of line.inputIds) bind(line.runId, id);
          return;
        case "input.delivered": {
          if (line.outcome === "accepted") {
            bind(line.runId, line.inputId);
            return;
          }
          const entry = runs.get(line.runId);
          if (entry === undefined) return;
          const index = entry.inputs.indexOf(line.inputId);
          if (index >= 0) entry.inputs.splice(index, 1);
          entry.answered.delete(line.inputId);
          return;
        }
        case "user.notified": {
          if (line.runId === null || !isSessionResult(line)) return;
          const entry = run(line.runId);
          entry.results += 1;
          const owed = entry.inputs.find((id) => !entry.answered.has(id));
          if (owed !== undefined) entry.answered.add(owed);
          return;
        }
        default:
          return;
      }
    },
    hides: answered,
    hiddenRunIds: () => new Set([...runs.keys()].filter(answered)),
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
  { readonly fold: Fold | null; readonly runs: ReadonlySet<string> }
>();

/** The runs a bot thread's log says are answered in full (see `createGoat2ResultWatermarks`). */
export function goat2PostResultRunIds(
  lines: ReadonlyArray<LogLine>,
  fold: Fold | null = null,
): ReadonlySet<string> {
  const cached = postResultRunsByLines.get(lines);
  if (cached !== undefined && cached.fold === fold) return cached.runs;
  const watermarks = createGoat2ResultWatermarks();
  if (fold !== null) watermarks.seedFold(fold);
  for (const line of lines) watermarks.observe(line);
  const runs = watermarks.hiddenRunIds();
  postResultRunsByLines.set(lines, { fold, runs });
  return runs;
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

// Shared pure helpers for bot thread `user.notified` multi-bubble dedup and user request message ids.
// Lives under `src/host/` (outside `src/v1/`) so both GOAT 2 (`bot-home/`) and the v1 seam (`projectThread.ts`)
// share identical logic without crossing the `@v1/surfaces` compiler boundary.
import type { LogLine } from "./wire.ts";

export const USER_REQUEST_MESSAGE_ID_PREFIX = "req:";

/** Namespaces clientRequestId so user message ids never collide with engine item ids (e.g. "c1"). */
export function userMessageIdForRequest(clientRequestId: string): string {
  return `${USER_REQUEST_MESSAGE_ID_PREFIX}${clientRequestId}`;
}

export function normalizeBotBubbleText(text: string): string {
  return text.trim().replace(/\r\n?/g, "\n").replace(/\s+/g, " ");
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
  }>;
  readonly notPerson: readonly string[];
  /** The last log seq the seed covers; a replay may repeat lines up to it. */
  readonly throughSeq: number;
}

/** A seed keeps the newest runs and non-person inputs only: older runs get no more messages. */
const SEED_RUNS_KEPT = 32;
const SEED_NOT_PERSON_KEPT = 256;

interface RunAnswers {
  /** The person's messages the run carries, in the order they joined it. */
  readonly inputs: string[];
  readonly answered: Set<string>;
  readonly results: Set<string>;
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
      entry = { inputs: [], answered: new Set(), results: new Set(), at: null };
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
  const answered = (runId: string | null) => {
    if (runId === null || !known.has(runId)) return null;
    const entry = runs.get(runId);
    return entry && entry.results.size > 0 && entry.inputs.every((id) => entry.answered.has(id)) ? entry : null;
  };
  // The seed joins once the lines pass what it covers (or after the last line), so a replay that repeats its lines
  // keeps log order; the join is a union, so what both saw counts once.
  let pending: BotResultWatermarkSeed | null = seed ?? null;
  let throughSeq = 0;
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
      if (one.at !== null && (entry.at === null || one.at > entry.at)) entry.at = one.at;
      if (one.known) known.add(one.runId);
    }
  };
  return {
    observe(line) {
      if (pending !== null && line.seq > pending.throughSeq) settle();
      throughSeq = Math.max(throughSeq, line.seq);
      switch (line.type) {
        case "input.accepted":
          learn(line.inputId, line.from.kind === "user" && line.createdBy !== "agent");
          break;
        case "checkpoint":
          for (const q of [...line.fold.queuedInputs, ...(line.fold.steeredInputs ?? [])]) {
            learn(q.inputId, q.source.kind === "user" && q.createdBy !== "agent");
          }
          if (line.fold.activeRunId !== null) {
            known.add(line.fold.activeRunId);
            for (const id of line.fold.activeRunInputIds) bind(line.fold.activeRunId, id);
            for (const q of line.fold.steeredInputs ?? []) bind(line.fold.activeRunId, q.inputId);
          }
          break;
        case "run.started":
          known.add(line.runId);
          for (const id of line.inputIds) bind(line.runId, id);
          break;
        case "input.delivered":
          if (line.outcome === "accepted") bind(line.runId, line.inputId);
          else {
            const entry = runs.get(line.runId);
            const index = entry ? entry.inputs.indexOf(line.inputId) : -1;
            if (entry && index >= 0) entry.inputs.splice(index, 1);
            entry?.answered.delete(line.inputId);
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
          }
          break;
        default:
          break;
      }
    },
    hides: (runId) => answered(runId) !== null,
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

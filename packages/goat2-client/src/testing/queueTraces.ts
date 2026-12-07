// Seeded random GOAT 2 thread logs for differential tests of the client queue fold: plausible host behaviour (inputs
// accepted, edited, steered, delivered, runs started and finished, resend requests) plus some out-of-order noise
// (deliveries for stale runs, finishes for runs that are not active), with checkpoints carrying the fold so far.
import type { Fold, LogLine, QueuedInput } from "@goat2/contracts-rs";
import { applyQueueFoldLine, emptyFold } from "../queueFold.ts";

/** mulberry32: a small deterministic PRNG so a failing seed reproduces. */
export function seededRandom(seed: number): () => number {
  let a = seed >>> 0;
  return () => {
    a = (a + 0x6d2b79f5) >>> 0;
    let t = a;
    t = Math.imul(t ^ (t >>> 15), t | 1);
    t ^= t + Math.imul(t ^ (t >>> 7), t | 61);
    return ((t ^ (t >>> 14)) >>> 0) / 4294967296;
  };
}

export interface QueueTrace {
  /** The lines a client holds, in seq order (may start with a checkpoint when replay began mid-log). */
  readonly lines: LogLine[];
  /** The fold a client got with its subscription (the checkpoint it replays from), or null for a full log. */
  readonly checkpointFold: Fold | null;
  /** The seq that fold is as of (the last line it covers), or null. */
  readonly checkpointFoldSeq: number | null;
  /** Every line of the log from seq 1 (what the host folded). */
  readonly fullLines: LogLine[];
}

type Body = Record<string, unknown> & { readonly type: string };

const INPUT_MODES = ["followup", "followup", "steer", "collect"] as const;
const SOURCES = [{ kind: "user" }, { kind: "user" }, { kind: "system" }, { kind: "child", threadId: "thr_child" }] as const;

// The common fields of a completed TurnItem, as the host writes them.
const itemBase = (id: string, runId: string, step: number) => ({
  id, threadId: "thr", runId, providerThreadId: null, providerTurnId: null, nativeItemRef: null, parentItemId: null,
  ordinal: step, status: "completed", title: null, startedAt: null, completedAt: null, updatedAt: "2026-12-01T00:00:00.000Z",
});

/** One seeded trace of 'steps' lines. */
export function generateQueueTrace(seed: number, steps = 40): QueueTrace {
  const rnd = seededRandom(seed);
  const pick = <T>(items: readonly T[]): T => items[Math.floor(rnd() * items.length)] as T;
  const chance = (p: number) => rnd() < p;
  const all: LogLine[] = [];
  let fold = emptyFold();
  let seq = 0;
  let clock = Date.parse("2026-12-01T00:00:00.000Z");
  let nextInput = 1;
  let nextRun = 1;
  const inputIds: string[] = [];
  const runIds: string[] = [];
  const openRequestIds = new Set<string>();

  const emit = (body: Body) => {
    seq += 1;
    clock += 1000 + Math.floor(rnd() * 1000);
    const line = { v: 1, seq, at: new Date(clock).toISOString(), ...body } as unknown as LogLine;
    all.push(line);
    fold = applyQueueFoldLine(fold, line);
    if (line.type === "request.opened") openRequestIds.add(line.requestId);
    if (line.type === "request.resolved") openRequestIds.delete(line.requestId);
  };
  const someInput = (): string | undefined => {
    const queued = fold.queuedInputs.map((q: QueuedInput) => q.inputId);
    const pending = (fold.pendingSteers ?? []).map((q: QueuedInput) => q.inputId);
    const steered = (fold.steeredInputs ?? []).map((q: QueuedInput) => q.inputId);
    const pool = chance(0.8) ? [...queued, ...pending, ...steered, ...fold.activeRunInputIds] : inputIds;
    return pool.length > 0 ? pick(pool) : inputIds.length > 0 ? pick(inputIds) : undefined;
  };
  const someRun = (): string => {
    if (fold.activeRunId !== null && chance(0.85)) return fold.activeRunId;
    return runIds.length > 0 ? pick(runIds) : "run-0";
  };

  for (let step = 0; step < steps; step++) {
    const r = rnd();
    if (r < 0.2 || inputIds.length === 0) {
      const inputId = "in-" + nextInput++;
      inputIds.push(inputId);
      const mode = pick(INPUT_MODES);
      const startsRun = fold.activeRunId === null ? chance(0.5) : chance(0.15);
      emit({
        type: "input.accepted",
        inputId,
        from: pick(SOURCES),
        mode,
        text: "text of " + inputId,
        clientRequestId: chance(0.85) ? "req-" + inputId : "",
        ...(startsRun ? { startsRun: true } : {}),
      });
    } else if (r < 0.28) {
      const inputId = someInput();
      if (inputId === undefined) continue;
      const kind = rnd();
      emit({
        type: "input.changed",
        inputId,
        ...(kind < 0.2 ? { cancelled: true } : {}),
        ...(kind >= 0.2 && kind < 0.45 ? { position: Math.floor(rnd() * 4) } : {}),
        ...(kind >= 0.45 && kind < 0.6 ? { text: "edited " + inputId + " " + step } : {}),
        ...(kind >= 0.6 && kind < 0.75 ? { mode: "steer" } : {}),
        ...(kind >= 0.75 ? { startsRun: false } : {}),
      });
    } else if (r < 0.36) {
      const inputId = someInput();
      if (inputId === undefined) continue;
      emit({ type: "input.steering", inputId, runId: someRun() });
    } else if (r < 0.39) {
      const inputId = someInput();
      if (inputId === undefined) continue;
      emit({ type: "input.steer_read", inputId, runId: someRun() });
    } else if (r < 0.52) {
      const inputId = someInput();
      if (inputId === undefined) continue;
      emit({
        type: "input.delivered",
        inputId,
        runId: someRun(),
        as: chance(0.5) ? "steer" : "turn",
        outcome: pick(["accepted", "accepted", "declined", "refused", "unknown"] as const),
      });
    } else if (r < 0.64) {
      if (fold.activeRunId !== null && chance(0.8)) continue;
      const runId = "run-" + nextRun++;
      runIds.push(runId);
      const front = fold.queuedInputs.slice(0, 1 + Math.floor(rnd() * 2)).map((q: QueuedInput) => q.inputId);
      const ids = chance(0.9) ? front : chance(0.5) && inputIds.length > 0 ? [pick(inputIds)] : [];
      emit({ type: "run.started", runId, inputIds: ids, generation: 1, engineRef: null });
    } else if (r < 0.68) {
      emit({ type: "run.accepted", runId: someRun(), engineTurnRef: { driver: "codex", id: "turn-" + step } });
    } else if (r < 0.76) {
      const runId = someRun();
      if (chance(0.3) && inputIds.length > 0) {
        const inputId = pick(inputIds);
        emit({
          type: "item.completed",
          runId,
          engineLocator: null,
          item: { ...itemBase("item-user-" + inputId, runId, step), type: "user_message", createdBy: "user", creationSource: "web", inputIntent: "turn_start", messageId: inputId, text: "text of " + inputId, attachments: [] },
        });
      } else {
        emit({
          type: "item.completed",
          runId,
          engineLocator: null,
          item: { ...itemBase("item-" + step, runId, step), type: "assistant_message", messageId: "msg-" + step, text: "answer " + step, streaming: false },
        });
      }
    } else if (r < 0.82) {
      const runId = someRun();
      const resend = chance(0.5);
      emit({
        type: "request.opened",
        requestId: resend ? "resend:" + runId : "req-" + step,
        runId: chance(0.9) ? runId : null,
        itemId: null,
        kind: resend ? "resend" : "approval",
        summary: resend ? "Run " + runId + " may not have reached the engine. Resend or drop it." : "Approve?",
      });
    } else if (r < 0.88) {
      const held = fold.heldInputs.map((h) => h.requestId);
      const pool = [...new Set([...openRequestIds, ...held])];
      if (pool.length === 0) continue;
      emit({ type: "request.resolved", requestId: pick(pool), outcome: pick(["resend", "dropped", "accept"] as const) });
    } else if (r < 0.97) {
      if (fold.activeRunId === null && chance(0.7)) continue;
      emit({ type: "run.finished", runId: someRun(), outcome: pick(["completed", "completed", "failed", "interrupted", "unknown"] as const) });
    } else {
      emit({ type: "checkpoint", fold: JSON.parse(JSON.stringify(fold)) as Fold });
    }
  }

  // A client that subscribed mid-log replays from a checkpoint: the lines before it are not held.
  if (all.length > 6 && chance(0.35)) {
    const cut = 1 + Math.floor(rnd() * (all.length - 3));
    const cutLine = all[cut - 1];
    if (cutLine !== undefined) {
      const prefixFold = all.slice(0, cut).reduce(applyQueueFoldLine, emptyFold());
      const tail = all.slice(cut);
      if (chance(0.5)) {
        const checkpoint = { v: 1, seq: cutLine.seq, at: cutLine.at, type: "checkpoint", fold: prefixFold } as unknown as LogLine;
        return { lines: [checkpoint, ...tail], checkpointFold: prefixFold, checkpointFoldSeq: cutLine.seq, fullLines: all };
      }
      return { lines: tail, checkpointFold: prefixFold, checkpointFoldSeq: cutLine.seq, fullLines: all };
    }
  }
  return { lines: all, checkpointFold: null, checkpointFoldSeq: null, fullLines: all };
}

/** FNV-1a over a string, as 8 hex digits: a compact fingerprint of a long replay record. */
export function fnv1a(text: string): string {
  let h = 0x811c9dc5;
  for (let i = 0; i < text.length; i++) {
    h ^= text.charCodeAt(i);
    h = Math.imul(h, 0x01000193) >>> 0;
  }
  return h.toString(16).padStart(8, "0");
}

/** The queue fields a tracker replay record shows of a draft. */
export interface TraceDraft<At> {
  readonly inputId: string;
  readonly text: string;
  readonly isChildWake: boolean;
  readonly cancelled: boolean;
  readonly held: boolean;
  readonly runId: string | null;
  readonly readAt: At | null;
  readonly deliveredAs?: "turn" | "steer";
}

/** One implementation of the id-level queue tracker, as a trace replay drives it (the platform's own time type). */
export interface TrackerUnderTest<T, At, D extends TraceDraft<At>> {
  readonly create: () => T;
  readonly seed: (tracker: T, fold: Fold, inputs: Map<string, D>, at: At) => void;
  readonly apply: (
    tracker: T,
    line: LogLine,
    inputs: Map<string, D>,
    currentRunId: string | null,
    hasPendingRequest: (requestId: string) => boolean,
    at: At,
  ) => void;
  readonly collect: (tracker: T, inputs: Map<string, D>) => string[];
  readonly time: (iso: string) => At;
  readonly showTime: (at: At) => string;
}

const showTracker = (tracker: unknown): string =>
  JSON.stringify(tracker, (_key, value: unknown) => (value instanceof Set ? [...value] : value instanceof Map ? [...value] : value));

/**
 * Replays seeded traces through a tracker the way the phone's projection does (caught-up fold seeded first, the run in
 * progress tracked from run.started/run.finished, resend requests from request.opened/resolved) and fingerprints the
 * tracker, every draft and the pending queue ids after every line.
 */
export function trackerReplayDigest<T, At, D extends TraceDraft<At>>(
  impl: TrackerUnderTest<T, At, D>,
  seeds: Iterable<number>,
  steps = 40,
): string {
  const parts: string[] = [];
  for (const seed of seeds) {
    const trace = generateQueueTrace(seed, steps);
    const tracker = impl.create();
    const inputs = new Map<string, D>();
    const open = new Set<string>();
    let current: string | null = null;
    const seededFold = trace.checkpointFold !== null && trace.lines[0]?.type !== "checkpoint" ? trace.checkpointFold : null;
    if (seededFold !== null) {
      impl.seed(tracker, seededFold, inputs, impl.time("2026-01-01T00:00:00.000Z"));
      current = seededFold.activeRunId;
      for (const r of seededFold.openRequests) open.add(r.requestId);
    }
    const record: string[] = [];
    for (const line of trace.lines) {
      if (line.type === "checkpoint") {
        current = line.fold.activeRunId;
        open.clear();
        for (const r of line.fold.openRequests) open.add(r.requestId);
      } else if (line.type === "request.opened") open.add(line.requestId);
      else if (line.type === "request.resolved") open.delete(line.requestId);
      const previous = current;
      if (line.type === "run.started") current = line.runId;
      impl.apply(tracker, line, inputs, line.type === "run.finished" ? previous : current, (id) => open.has(id), impl.time(line.at));
      if (line.type === "run.finished" && current === line.runId) current = null;
      const drafts = [...inputs.values()].map((d) => [d.inputId, d.text, d.cancelled, d.held, d.runId, d.readAt === null ? null : impl.showTime(d.readAt), d.deliveredAs ?? null]);
      record.push(showTracker(tracker) + JSON.stringify(drafts) + JSON.stringify(impl.collect(tracker, inputs)));
    }
    parts.push(fnv1a(record.join("\n")));
  }
  return fnv1a(parts.join(","));
}

/** Fingerprints the Fold after every line of each seeded trace, folded from an empty Fold. */
export function foldReplayDigest(apply: (fold: Fold, line: LogLine) => Fold, empty: () => Fold, seeds: Iterable<number>, steps = 40): string {
  const parts: string[] = [];
  for (const seed of seeds) {
    let fold = empty();
    const record: string[] = [];
    for (const line of generateQueueTrace(seed, steps).lines) {
      fold = apply(fold, line);
      record.push(JSON.stringify(fold));
    }
    parts.push(fnv1a(record.join("\n")));
  }
  return fnv1a(parts.join(","));
}

/** 1..n */
export const seedRange = (n: number): number[] => Array.from({ length: n }, (_, i) => i + 1);

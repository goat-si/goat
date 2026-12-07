// The fold.rs oracle's shared definitions: the trace lines fold_oracle.rs replays and the per-trace digest of its folds
// (oracle/cli.ts writes foldOracleDigests.json with them; queue.test.ts replays the client fold against it).
// Digests cover the queue fields only (queueProjection), in a key-sorted form both serializations reach.
import type { Fold, LogLine } from "@goat2/contracts-rs";
import { fnv1a, generateQueueTrace } from "./queueTraces.ts";

/** Steps per oracle trace (the committed digests were made with this). */
export const ORACLE_STEPS = 40;

/** A trace's lines as fold.rs replays them: the full log, without checkpoint lines (the store never restores from them). */
export function oracleLines(seed: number): LogLine[] {
  return generateQueueTrace(seed, ORACLE_STEPS).fullLines.filter((line) => line.type !== "checkpoint");
}

function canonical(value: unknown): unknown {
  if (Array.isArray(value)) return value.map(canonical);
  if (value !== null && typeof value === "object") {
    const out: Record<string, unknown> = {};
    for (const key of Object.keys(value).sort()) {
      const field = (value as Record<string, unknown>)[key];
      // Absent, None and empty lists serialize alike (serde skip_serializing_if / ts optional fields).
      if (field === undefined || (Array.isArray(field) && field.length === 0)) continue;
      out[key] = canonical(field);
    }
    return out;
  }
  return value;
}

/** The queue fields of a fold, in one canonical string. */
export function queueProjection(fold: Fold): string {
  return JSON.stringify(
    canonical([
      fold.activeRunId,
      fold.activeRunStartedAt ?? null,
      [...fold.activeRunInputIds],
      fold.activeRunReachedEngine,
      fold.queuedInputs,
      fold.heldInputs,
      fold.steeredInputs ?? [],
      fold.pendingSteers ?? [],
      fold.startingInputIds ?? [],
      fold.openRequests,
      fold.lastRunOutcome,
      fold.counters,
    ]),
  );
}

/** Digest of the folds after every line of one trace. */
export const traceDigest = (folds: ReadonlyArray<Fold>): string => fnv1a(folds.map(queueProjection).join("\n"));

/** Hand-written traces for what random traces never produce: line times fold.rs must accept or reject (iso) and
 * run ids long enough for the resend summary clamp. */
export function oracleFixedTraces(): LogLine[][] {
  const at = (seq: number, time: string, body: Record<string, unknown>) => ({ v: 1, seq, at: time, ...body }) as unknown as LogLine;
  const accept = at(1, "2026-12-01T00:00:00Z", { type: "input.accepted", inputId: "a", from: { kind: "user" }, mode: "followup", text: "a", clientRequestId: "c" });
  const startAt = (time: string): LogLine[] => [accept, at(2, time, { type: "run.started", runId: "r", inputIds: ["a"], generation: 1, engineRef: null })];
  const times = [
    "2026-12-01T00:00:00Z", "2026-12-01T00:00:00.123456789Z", "2026-12-01T00:00:00+09:00", "2016-12-31T23:59:60Z",
    "2024-02-29T00:00:00Z", "2026-02-29T00:00:00Z", "2026-02-30T00:00:00Z", "2026-12-01t00:00:00z", "2026-12-01T00:00:00",
    "2026-12-01T24:00:00Z", "2026-12-01T00:00:00+24:00", "2026-12-01T00:00:00.Z", "2026-13-01T00:00:00Z", "yesterday",
    "2026-12-01T00:00:00Z\u00e9", "\uff12\uff10\uff12\uff16-12-01T00:00:00Z",
  ];
  const longRun = "run-" + "\u00e9".repeat(260);
  return [
    ...times.map(startAt),
    [
      accept,
      at(2, "2026-12-01T00:00:01Z", { type: "run.started", runId: longRun, inputIds: ["a"], generation: 1, engineRef: null }),
      at(3, "2026-12-01T00:00:02Z", { type: "run.finished", runId: longRun, outcome: "unknown" }),
    ],
  ];
}

/** The committed digests: one per seed, 1..count, then one per fixed trace. */
export interface OracleDigests {
  readonly foldRsCommit: string;
  readonly steps: number;
  readonly digests: ReadonlyArray<string>;
  readonly fixedDigests: ReadonlyArray<string>;
}

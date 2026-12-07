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

/** The committed digests: one per seed, 1..count. */
export interface OracleDigests {
  readonly foldRsCommit: string;
  readonly steps: number;
  readonly digests: ReadonlyArray<string>;
}

// Parity-Pair: crates/goat2-client-core/src/stream.rs
// Live in-memory line window for a thread view (100-machine scale): bounded memory without dropping the latest turn.
import type { LogLine } from "@goat2/contracts-rs";

/** Live in-memory line window per thread (trims oldest lines at a checkpoint boundary and marks hasOlder). */
export const MAX_LIVE_THREAD_LINES = 1_500;

/** Trims older live lines when a thread grows past MAX_LIVE_THREAD_LINES, strictly at a checkpoint boundary
 * (`0 < cut <= maxCut`) BEFORE the newest turn's `run.started` and its `input.accepted` lines (G28), so neither an
 * in-flight run nor the latest completed turn's question and final answer can ever be dropped. */
export function trimLiveLines(lines: LogLine[]): { lines: LogLine[]; trimmed: boolean } {
  if (lines.length <= MAX_LIVE_THREAD_LINES) return { lines, trimmed: false };
  // Never cut at or after the newest run's start (or any of its accepted inputs) — keeps the latest turn whole (G28).
  let maxCut = lines.length - 2;
  let newestRunIdx = -1;
  let newestInputIds: Set<string> | null = null;
  for (let i = lines.length - 1; i >= 0; i--) {
    const l = lines[i];
    if (l?.type === "run.started") {
      newestRunIdx = i;
      if (l.inputIds.length > 0) newestInputIds = new Set(l.inputIds);
      break;
    }
  }
  if (newestRunIdx >= 0) {
    maxCut = Math.min(maxCut, newestRunIdx - 1);
    if (newestInputIds) {
      for (let i = newestRunIdx - 1; i >= 0; i--) {
        const l = lines[i];
        if (l?.type === "input.accepted" && newestInputIds.has(l.inputId)) {
          maxCut = Math.min(maxCut, i - 1);
        }
      }
    }
  }
  if (maxCut <= 0) return { lines, trimmed: false };

  const minKeepStart = lines.length - MAX_LIVE_THREAD_LINES;
  let cut = -1;
  if (minKeepStart <= maxCut) {
    for (let i = minKeepStart; i <= maxCut; i++) {
      if (lines[i]?.type === "checkpoint") {
        cut = i;
        break;
      }
    }
  }
  if (cut === -1) {
    const start = Math.min(minKeepStart - 1, maxCut);
    for (let i = start; i > 0; i--) {
      if (lines[i]?.type === "checkpoint") {
        cut = i;
        break;
      }
    }
  }
  if (cut > 0) return { lines: lines.slice(cut), trimmed: true };
  return { lines, trimmed: false };
}

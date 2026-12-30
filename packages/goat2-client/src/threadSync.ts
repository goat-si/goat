// Parity-Pair: crates/goat2-client-core/src/stream.rs
// Parity-Pair: crates/goat2-client-core/src/cursor.rs
// Parity-Pair: crates/goat2-client-core/src/feed_projection/pagination.rs
import {
  COMMAND_OUTPUT_TAIL_UTF16,
  isKnownTurnItem,
  type ClientFrame,
  type ContentStreamKind,
  type FoldedTurnDigest,
  type LogLine,
  type MachineRef,
  type ReplayGap,
  type ThreadCursor,
  type TurnItem,
} from "@goat2/contracts-rs";
import { threadKeyParts } from "./threadIdentity.ts";

export interface StreamBuffer {
  readonly base: number;
  readonly text: string;
}

export type ToolOutputKind = Extract<ContentStreamKind, "command_output" | "file_change_output">;

export interface ToolOutput {
  readonly kind: ToolOutputKind;
  readonly text: string;
  readonly base?: number;
  readonly rev?: number;
  readonly finishedRunId?: string;
}

export const FINISHED_OUTPUTS_KEPT = 64;

export function isToolOutputKind(kind: ContentStreamKind | null | undefined): kind is ToolOutputKind {
  return kind === "command_output" || kind === "file_change_output";
}

export function appendStream(
  held: StreamBuffer | null,
  frame: { readonly offset: number; readonly text: string; readonly replace?: boolean | undefined },
): StreamBuffer | "same" | "resync" {
  if (frame.replace === true) return { base: frame.offset, text: frame.text };
  if (frame.offset === 0) {
    // Guard duplicate/replayed offset-0 chunks (without replace: true): never truncate an already-received longer stream.
    if (held !== null) {
      if (held.base === 0) {
        if (frame.text.length <= held.text.length && held.text.startsWith(frame.text)) return "same";
      } else {
        if (frame.text.length <= held.base) return "same";
        if (
          frame.text.length <= held.base + held.text.length &&
          held.text.startsWith(frame.text.slice(held.base))
        ) {
          return "same";
        }
      }
    }
    return { base: 0, text: frame.text };
  }
  const base = held?.base ?? 0;
  const text = held?.text ?? "";
  const end = base + text.length;
  if (frame.offset > end) return "resync";
  if (frame.offset + frame.text.length <= base) return "same";
  const from = Math.max(frame.offset, base);
  const shared = Math.min(end, frame.offset + frame.text.length);
  if (frame.text.slice(from - frame.offset, shared - frame.offset) !== text.slice(from - base, shared - base)) {
    return "resync";
  }
  if (frame.offset + frame.text.length <= end) return "same";
  return { base, text: text + frame.text.slice(end - frame.offset) };
}

// Cuts to the last `max` UTF-16 units without splitting a surrogate pair.
export function keepTail(stream: StreamBuffer, max: number): StreamBuffer {
  if (stream.text.length <= max) return stream;
  let cut = stream.text.length - max;
  const unit = stream.text.charCodeAt(cut);
  if (unit >= 0xdc00 && unit <= 0xdfff) cut += 1;
  return { base: stream.base + cut, text: stream.text.slice(cut) };
}

function isStrictlyAscendingBySeq(lines: ReadonlyArray<LogLine>): boolean {
  for (let i = 1; i < lines.length; i += 1) {
    if ((lines[i] as LogLine).seq <= (lines[i - 1] as LogLine).seq) return false;
  }
  return true;
}

export function mergeLines(a: ReadonlyArray<LogLine>, b: ReadonlyArray<LogLine>): LogLine[] {
  if (a.length === 0 && b.length === 0) return [];
  if (isStrictlyAscendingBySeq(a) && isStrictlyAscendingBySeq(b)) {
    const out: LogLine[] = [];
    let i = 0;
    let j = 0;
    while (i < a.length && j < b.length) {
      const la = a[i] as LogLine;
      const lb = b[j] as LogLine;
      if (la.seq < lb.seq) {
        out.push(la);
        i += 1;
      } else if (lb.seq < la.seq) {
        out.push(lb);
        j += 1;
      } else {
        out.push(lb);
        i += 1;
        j += 1;
      }
    }
    while (i < a.length) out.push(a[i++] as LogLine);
    while (j < b.length) out.push(b[j++] as LogLine);
    return out;
  }
  const bySeq = new Map<number, LogLine>();
  for (const line of a) bySeq.set(line.seq, line);
  for (const line of b) bySeq.set(line.seq, line);
  return [...bySeq.values()].sort((x, y) => x.seq - y.seq);
}

export function newestRunId(lines: ReadonlyArray<LogLine>): string | null {
  for (let i = lines.length - 1; i >= 0; i--) {
    const line = lines[i];
    if (line !== undefined && line.type === "run.started") return line.runId;
  }
  return null;
}

export function completedInNewestRun(lines: ReadonlyArray<LogLine>, itemId: string): boolean {
  for (let i = lines.length - 1; i >= 0; i--) {
    const line = lines[i];
    if (line === undefined) continue;
    if (line.type === "item.completed" && line.item.id === itemId) return true;
    if (line.type === "run.started") return false;
  }
  return false;
}

export function hasCompletedItem(
  lines: ReadonlyArray<LogLine>,
  itemId: string,
  runId: string | null,
): boolean {
  for (let i = lines.length - 1; i >= 0; i--) {
    const line = lines[i];
    if (line === undefined) continue;
    if (line.type === "item.completed" && line.item.id === itemId && (runId === null || line.runId === runId)) {
      return true;
    }
    if (runId !== null && line.type === "run.started" && line.runId === runId) return false;
  }
  return false;
}

export function reopenedNative(item: TurnItem, lines: ReadonlyArray<LogLine>): boolean {
  if (
    !isKnownTurnItem(item) ||
    item.type !== "subagent" ||
    item.origin !== "provider_native" ||
    item.status !== "running"
  ) {
    return false;
  }
  for (let i = lines.length - 1; i >= 0; i--) {
    const line = lines[i];
    if (line === undefined || line.type !== "item.completed" || line.item.id !== item.id) continue;
    if (
      !isKnownTurnItem(line.item) ||
      line.item.type !== "subagent" ||
      line.item.origin !== "provider_native" ||
      line.item.runId !== item.runId ||
      line.item.driver !== item.driver ||
      line.item.subagentId !== item.subagentId
    ) {
      return false;
    }
    return Date.parse(item.updatedAt) > Date.parse(line.item.updatedAt);
  }
  return false;
}

export function outputPersisted(line: { readonly item: TurnItem; readonly blob?: unknown }): boolean {
  return typeof (line.item as { readonly output?: unknown }).output === "string" || line.blob != null;
}

export function finishToolOutputMap<T extends ToolOutput>(
  outputs: Readonly<Record<string, T>>,
  runId: string,
  itemId?: string,
): Readonly<Record<string, T>> {
  if (itemId !== undefined) {
    const cur = outputs[itemId];
    if (cur === undefined || cur.finishedRunId !== undefined) return outputs;
    const next: Record<string, T> = { ...outputs, [itemId]: { ...cur, finishedRunId: runId } };
    pruneFinishedEntries(next);
    return next;
  }
  let anyUnfinished = false;
  for (const id in outputs) {
    const cur = outputs[id];
    if (cur !== undefined && cur.finishedRunId === undefined) {
      anyUnfinished = true;
      break;
    }
  }
  if (!anyUnfinished) return outputs;
  const next: Record<string, T> = { ...outputs };
  for (const id in next) {
    const cur = next[id];
    if (cur !== undefined && cur.finishedRunId === undefined) {
      next[id] = { ...cur, finishedRunId: runId };
    }
  }
  pruneFinishedEntries(next);
  return next;
}

function pruneFinishedEntries<T extends ToolOutput>(items: Record<string, T>): void {
  const finished: string[] = [];
  for (const id in items) {
    if (items[id]?.finishedRunId !== undefined) finished.push(id);
  }
  const excess = finished.length - FINISHED_OUTPUTS_KEPT;
  for (let i = 0; i < excess; i++) {
    const id = finished[i];
    if (id !== undefined) delete items[id];
  }
}

export interface TextAppendFrameInput {
  readonly itemId: string;
  readonly offset: number;
  readonly text: string;
  readonly replace?: boolean | undefined;
  readonly streamKind?: ContentStreamKind | undefined;
}

export type TextAppendUpdate =
  | { readonly kind: "noop" }
  | { readonly kind: "resync" }
  | { readonly kind: "tool_output"; readonly itemId: string; readonly value: ToolOutput }
  | {
      readonly kind: "streaming";
      readonly itemId: string;
      readonly text: string;
      readonly streamKind: ContentStreamKind;
      readonly streamKindChanged: boolean;
      readonly isFirstDelta: boolean;
    };

export function applyTextAppendUpdate(
  state: {
    readonly lines: ReadonlyArray<LogLine>;
    readonly streaming: Readonly<Record<string, string>>;
    readonly streamKinds: Readonly<Record<string, ContentStreamKind>>;
    readonly toolOutput: Readonly<Record<string, ToolOutput>> | undefined;
  },
  frame: TextAppendFrameInput,
): TextAppendUpdate {
  let output = state.toolOutput?.[frame.itemId];
  if (output?.finishedRunId !== undefined) {
    // A finished output is never written again; a stream for its id belongs to a later run (reused id).
    if (newestRunId(state.lines) === output.finishedRunId || completedInNewestRun(state.lines, frame.itemId)) {
      return { kind: "noop" };
    }
    output = undefined;
  }
  if (output !== undefined || isToolOutputKind(frame.streamKind)) {
    if (output === undefined && completedInNewestRun(state.lines, frame.itemId)) {
      return { kind: "noop" };
    }
    const next = appendStream(output !== undefined ? { base: output.base ?? 0, text: output.text } : null, frame);
    if (next === "resync") return { kind: "resync" };
    if (next === "same") return { kind: "noop" };
    const kind: ToolOutputKind =
      output?.kind ?? (isToolOutputKind(frame.streamKind) ? frame.streamKind : "command_output");
    const kept = kind === "command_output" ? keepTail(next, COMMAND_OUTPUT_TAIL_UTF16) : next;
    const replaced = output !== undefined && (frame.replace === true || frame.offset === 0);
    const rev = (output?.rev ?? 0) + (replaced ? 1 : 0);
    const value: ToolOutput = {
      kind,
      text: kept.text,
      ...(kept.base > 0 ? { base: kept.base } : {}),
      ...(rev > 0 ? { rev } : {}),
    };
    return { kind: "tool_output", itemId: frame.itemId, value };
  }
  const have = state.streaming[frame.itemId];
  if (have === undefined && completedInNewestRun(state.lines, frame.itemId)) {
    return { kind: "noop" };
  }
  const next = appendStream(have === undefined ? null : { base: 0, text: have }, {
    text: frame.text,
    replace: frame.replace,
    offset: frame.replace === true ? 0 : frame.offset,
  });
  if (next === "resync") return { kind: "resync" };
  if (next === "same") return { kind: "noop" };
  const existingKind = state.streamKinds[frame.itemId];
  const streamKind: ContentStreamKind = existingKind ?? frame.streamKind ?? "assistant_text";
  return {
    kind: "streaming",
    itemId: frame.itemId,
    text: next.text,
    streamKind,
    streamKindChanged: existingKind !== streamKind,
    isFirstDelta: have === undefined,
  };
}

export function threadCursorEquals(a: ThreadCursor | null, b: ThreadCursor | null): boolean {
  return a === b || (a !== null && b !== null && a.epoch === b.epoch && a.seq === b.seq);
}

export const FOLDED_TURN_PAGE_LINES = 500;

export interface FoldPage {
  readonly reqId: string | null;
  readonly base: string;
  readonly before: number;
  readonly error?: string;
}

// `reqId` must stay <= 256 chars (host limit) and unique per page.
export function foldedTurnReadPage(input: {
  readonly threadKey: string;
  readonly machine: MachineRef | undefined;
  readonly digest: Pick<FoldedTurnDigest, "runId" | "fromSeq">;
  readonly before: number;
  readonly reqId: string;
}): Extract<ClientFrame, { type: "read_page" }> | null {
  const { threadKey, machine, digest, before, reqId } = input;
  if (before <= digest.fromSeq) return null;
  const parts = threadKeyParts(threadKey);
  return {
    type: "read_page", reqId, threadId: parts?.threadId ?? threadKey, before,
    limit: Math.min(before - digest.fromSeq, FOLDED_TURN_PAGE_LINES),
    ...(parts && machine ? { machine } : {}),
  };
}

export function nextFoldedTurnBefore(
  digest: Pick<FoldedTurnDigest, "fromSeq">,
  lines: ReadonlyArray<{ readonly seq: number }>,
  hasMore: boolean,
): number | null {
  let lowest = Infinity;
  for (const line of lines) lowest = Math.min(lowest, line.seq);
  return hasMore && Number.isFinite(lowest) && lowest > digest.fromSeq ? lowest : null;
}

export function foldedTurnsFrom<D extends Pick<FoldedTurnDigest, "toSeq">>(
  digests: ReadonlyArray<D> | undefined,
  firstSeq: number,
): D[] | undefined {
  const kept = digests?.filter((digest) => digest.toSeq >= firstSeq);
  return kept && kept.length > 0 ? kept : undefined;
}

// Internal gaps are inspected only on branched threads (sparse active-branch replays); `clearedGapBefores` prevents scroll-back loops.
export function newestSeqGapBefore(
  lines: ReadonlyArray<{ readonly seq: number; readonly type?: string }>,
  foldedTurns?: ReadonlyArray<Pick<FoldedTurnDigest, "fromSeq" | "toSeq">> | undefined,
  clearedGapBefores?: ReadonlyArray<number> | undefined,
): number | null {
  if (lines.length === 0) return null;
  const first = lines[0];
  if (first && first.seq > 1 && !(clearedGapBefores?.includes(first.seq) ?? false)) return first.seq;
  if (!lines.some((line) => line.type === "branch.switched")) return null;
  for (let i = lines.length - 1; i >= 1; i--) {
    const cur = lines[i];
    const prev = lines[i - 1];
    if (!cur || !prev || cur.seq <= prev.seq + 1) continue;
    if (clearedGapBefores?.includes(cur.seq)) continue;
    const gapStart = prev.seq + 1;
    const gapEnd = cur.seq - 1;
    const insideFold = foldedTurns?.some((d) => gapStart >= d.fromSeq && gapEnd <= d.toSeq) ?? false;
    if (!insideFold) return cur.seq;
  }
  return null;
}

// Record unfillable seq gaps (skipped unknown tags or truncated start) so scroll-back advances monotonically; run before local window eviction.
export function recordResolvedGapBefore(
  merged: ReadonlyArray<{ readonly seq: number }>,
  beforeSeq: number | undefined,
  existing: ReadonlyArray<number> | undefined,
  hasMore = true,
): ReadonlyArray<number> | undefined {
  if (beforeSeq === undefined || beforeSeq <= 1) return existing;
  const first = merged[0]?.seq;
  const cleared = !hasMore && first !== undefined && first > 1 && first < beforeSeq && !existing?.includes(first)
    ? [...(existing ?? []), first]
    : existing;
  if (cleared?.includes(beforeSeq)) return cleared;
  const idx = merged.findIndex((line) => line.seq === beforeSeq);
  if (idx < 0) return cleared;
  const prev = idx > 0 ? merged[idx - 1] : undefined;
  if (prev && prev.seq === beforeSeq - 1) return cleared;
  return [...(cleared ?? []), beforeSeq];
}

// Union same-epoch ReplayGaps so consecutive over-budget reconnects never orphan an earlier internal gap.
export function mergeReplayGap(
  prev: ReplayGap | null | undefined,
  next: ReplayGap | null | undefined,
): ReplayGap | null {
  if (!next) return prev ?? null;
  if (!prev || prev.cursor.epoch !== next.cursor.epoch) return next;
  const fromSeq = Math.min(prev.fromSeq, next.fromSeq);
  const toSeq = Math.max(prev.toSeq, next.toSeq);
  return {
    fromSeq,
    toSeq,
    omittedCount: toSeq - fromSeq + 1,
    cursor: { epoch: next.cursor.epoch, seq: toSeq },
  };
}

export function advanceReplayGap(
  gap: ReplayGap | null | undefined,
  lines: ReadonlyArray<{ readonly seq: number }>,
  hasMore: boolean,
  nextBeforeSeq?: number | undefined,
): ReplayGap | null {
  if (!gap || !hasMore) return null;
  let upperExclusive = nextBeforeSeq;
  if (upperExclusive === undefined) {
    let lowest = Infinity;
    for (const line of lines) lowest = Math.min(lowest, line.seq);
    if (!Number.isFinite(lowest)) return null;
    upperExclusive = lowest;
  }
  const nextTo = upperExclusive - 1;
  if (nextTo < gap.fromSeq || nextTo >= gap.toSeq) return null;
  return {
    fromSeq: gap.fromSeq,
    toSeq: nextTo,
    omittedCount: nextTo - gap.fromSeq + 1,
    cursor: { epoch: gap.cursor.epoch, seq: nextTo },
  };
}

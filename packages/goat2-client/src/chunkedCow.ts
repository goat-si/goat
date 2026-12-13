// Chunked Copy-on-Write (CoW) immutable map and streaming delta coalescer for @goat2/client (Zone A pure TS).
// - ChunkedCowMap partitions keys into fixed power-of-2 buckets so single-key and batched updates copy only touched
//   chunks while preserving exact `===` identity of untouched chunks.
// - StreamingDeltaDraft buffers high-frequency `text_append` chunks as `string[]` arrays and materializes one
//   strictly immutable CoW HostState per flush (zero intermediate spine churn, zero O(k^2) string concat, and zero
//   in-place mutation of any observed snapshot).
import {
  COMMAND_OUTPUT_TAIL_UTF16,
  itemSeenKey,
  withFirstSeen,
  type ContentStreamKind,
  type HostFrame,
} from "@goat2/contracts-rs";
import type { HostState, ThreadView, ToolOutput } from "./hostStore.ts";
import {
  appendStream,
  completedInNewestRun,
  isToolOutputKind,
  keepTail,
  newestRunId,
  type ToolOutputKind,
} from "./threadSync.ts";

export interface ChunkedCowWrite<V> {
  readonly key: string;
  readonly value: V | undefined;
}

export interface ChunkedCowMap<V> {
  readonly chunkCount: number;
  readonly size: number;
  get(key: string): V | undefined;
  has(key: string): boolean;
  chunk(index: number): Readonly<Record<string, V>>;
  changedChunksSince(previous: ChunkedCowMap<V>): readonly number[];
  set(key: string, value: V): ChunkedCowMap<V>;
  delete(key: string): ChunkedCowMap<V>;
  applyBatch(writes: ReadonlyArray<ChunkedCowWrite<V>>): ChunkedCowMap<V>;
  toRecord(): Record<string, V>;
}

const DEFAULT_CHUNK_COUNT = 16;
const MAX_CHUNK_COUNT = 256;

function setOwn<V>(obj: Record<string, V>, key: string, value: V): void {
  if (key === "__proto__") {
    Object.defineProperty(obj, key, { value, writable: true, enumerable: true, configurable: true });
  } else {
    obj[key] = value;
  }
}

function normalizeChunkCount(requested?: number): number {
  const target = requested ?? DEFAULT_CHUNK_COUNT;
  if (!Number.isFinite(target) || target <= 1) return 1;
  let count = 1;
  while (count < target && count < MAX_CHUNK_COUNT) count <<= 1;
  return count;
}

/** Deterministic FNV-1a 32-bit hash for stable chunk bucket assignment. */
function chunkIndexOf(key: string, mask: number): number {
  let hash = 0x811c9dc5;
  for (let i = 0; i < key.length; i++) {
    hash ^= key.charCodeAt(i);
    hash = Math.imul(hash, 0x01000193);
  }
  return hash & mask;
}

class ChunkedCowMapImpl<V> implements ChunkedCowMap<V> {
  readonly chunkCount: number;
  readonly size: number;
  private readonly mask: number;
  private readonly chunks: ReadonlyArray<Readonly<Record<string, V>>>;

  constructor(chunks: ReadonlyArray<Readonly<Record<string, V>>>, size: number) {
    this.chunks = chunks;
    this.chunkCount = chunks.length;
    this.mask = chunks.length - 1;
    this.size = size;
  }

  get(key: string): V | undefined {
    const bucket = this.chunks[chunkIndexOf(key, this.mask)];
    return bucket !== undefined && Object.prototype.hasOwnProperty.call(bucket, key) ? bucket[key] : undefined;
  }

  has(key: string): boolean {
    const bucket = this.chunks[chunkIndexOf(key, this.mask)];
    return bucket !== undefined && Object.prototype.hasOwnProperty.call(bucket, key);
  }

  chunk(index: number): Readonly<Record<string, V>> {
    return this.chunks[index] ?? EMPTY_BUCKET;
  }

  changedChunksSince(previous: ChunkedCowMap<V>): readonly number[] {
    if (previous === this) return EMPTY_INDICES;
    const changed: number[] = [];
    const max = Math.max(this.chunkCount, previous.chunkCount);
    for (let i = 0; i < max; i++) {
      if (this.chunk(i) !== previous.chunk(i)) changed.push(i);
    }
    return changed;
  }

  set(key: string, value: V): ChunkedCowMap<V> {
    const idx = chunkIndexOf(key, this.mask);
    const prevBucket = this.chunks[idx] ?? EMPTY_BUCKET;
    const existed = Object.prototype.hasOwnProperty.call(prevBucket, key);
    if (existed && Object.is(prevBucket[key], value)) return this;
    const nextBucket: Record<string, V> = { ...prevBucket, [key]: value };
    const nextChunks = this.chunks.slice();
    nextChunks[idx] = nextBucket;
    return new ChunkedCowMapImpl(nextChunks, existed ? this.size : this.size + 1);
  }

  delete(key: string): ChunkedCowMap<V> {
    const idx = chunkIndexOf(key, this.mask);
    const prevBucket = this.chunks[idx] ?? EMPTY_BUCKET;
    if (!Object.prototype.hasOwnProperty.call(prevBucket, key)) return this;
    const { [key]: _removed, ...nextBucket } = prevBucket;
    const nextChunks = this.chunks.slice();
    nextChunks[idx] = nextBucket;
    return new ChunkedCowMapImpl(nextChunks, this.size - 1);
  }

  applyBatch(writes: ReadonlyArray<ChunkedCowWrite<V>>): ChunkedCowMap<V> {
    if (writes.length === 0) return this;
    let nextChunks: Array<Record<string, V> | Readonly<Record<string, V>>> | null = null;
    let clonedMask: Set<number> | null = null;
    let nextSize = this.size;

    for (const write of writes) {
      const idx = chunkIndexOf(write.key, this.mask);
      const currentBucket = (nextChunks ?? this.chunks)[idx] ?? EMPTY_BUCKET;
      const existed = Object.prototype.hasOwnProperty.call(currentBucket, write.key);
      if (write.value === undefined) {
        if (!existed) continue;
        if (nextChunks === null) {
          nextChunks = this.chunks.slice();
        }
        if (clonedMask === null) {
          clonedMask = new Set<number>();
        }
        let target: Record<string, V>;
        if (!clonedMask.has(idx)) {
          target = { ...currentBucket };
          nextChunks[idx] = target;
          clonedMask.add(idx);
        } else {
          target = currentBucket as Record<string, V>;
        }
        delete target[write.key];
        nextSize -= 1;
      } else {
        if (existed && Object.is(currentBucket[write.key], write.value)) continue;
        if (nextChunks === null) {
          nextChunks = this.chunks.slice();
        }
        if (clonedMask === null) {
          clonedMask = new Set<number>();
        }
        let target: Record<string, V>;
        if (!clonedMask.has(idx)) {
          target = { ...currentBucket };
          nextChunks[idx] = target;
          clonedMask.add(idx);
        } else {
          target = currentBucket as Record<string, V>;
        }
        setOwn(target, write.key, write.value);
        if (!existed) nextSize += 1;
      }
    }

    return nextChunks === null ? this : new ChunkedCowMapImpl(nextChunks, nextSize);
  }

  toRecord(): Record<string, V> {
    const out: Record<string, V> = {};
    for (const bucket of this.chunks) {
      for (const [key, value] of Object.entries(bucket)) {
        setOwn(out, key, value);
      }
    }
    return out;
  }
}

const EMPTY_BUCKET: Readonly<Record<string, never>> = Object.freeze({});
const EMPTY_INDICES: readonly number[] = Object.freeze([]);
const EMPTY_SET: ReadonlySet<string> = new Set();

export function createChunkedCowMap<V>(options?: {
  readonly chunkCount?: number;
  readonly initial?: Readonly<Record<string, V>>;
}): ChunkedCowMap<V> {
  const count = normalizeChunkCount(options?.chunkCount);
  const chunks: Array<Record<string, V>> = new Array(count);
  for (let i = 0; i < count; i++) chunks[i] = {};
  const mask = count - 1;
  let size = 0;
  const initial = options?.initial;
  if (initial !== undefined) {
    for (const [key, value] of Object.entries(initial)) {
      const bucket = chunks[chunkIndexOf(key, mask)];
      if (bucket !== undefined) {
        setOwn(bucket, key, value);
        size += 1;
      }
    }
  }
  return new ChunkedCowMapImpl(chunks, size);
}

// ---------------------------------------------------------------------------
// Chunked CoW Streaming Delta Draft (`text_append` coalescer)
// ---------------------------------------------------------------------------

export type TextAppendHostFrame = Extract<HostFrame, { type: "text_append" }>;
export type StageTextAppendResult = "noop" | "resync" | "streaming" | "tool_output";

export interface FlushedStreamState {
  readonly state: HostState;
  readonly changedThreads: ReadonlySet<string>;
  readonly changedToolOutputs: ReadonlySet<string>;
}

interface BufferedStreamEntry {
  readonly chunks: string[];
  length: number;
  streamKind: ContentStreamKind;
  streamKindChanged: boolean;
  isFirstDelta: boolean;
}

interface BufferedToolOutputEntry {
  kind: ToolOutputKind;
  base: number;
  chunks: string[];
  length: number;
  rev: number;
}

export interface StreamingDeltaDraft {
  stage(state: HostState, frame: TextAppendHostFrame): StageTextAppendResult;
  hasPending(): boolean;
  hasPendingStreaming(): boolean;
  hasPendingToolOutput(): boolean;
  hasToolOutput(threadId: string, itemId: string): boolean;
  flush(state: HostState): FlushedStreamState;
  discardThread(threadId: string): void;
  clear(): void;
}

function joinChunks(chunks: readonly string[]): string {
  return chunks.length === 1 ? (chunks[0] ?? "") : chunks.join("");
}

export function createStreamingDeltaDraft(): StreamingDeltaDraft {
  const streams = new Map<string, Map<string, BufferedStreamEntry>>();
  const toolOutputs = new Map<string, Map<string, BufferedToolOutputEntry>>();

  return {
    stage(state, frame) {
      const t = state.threads[frame.threadId];
      if (!t || t.subId !== frame.subId) return "noop";

      const threadToolMap = toolOutputs.get(frame.threadId);
      const stagedTool = threadToolMap?.get(frame.itemId);

      // Run the exact finishedRunId check (threadSync.ts:273-280) before routing on state.toolOutput so a new run
      // reusing an old itemId as assistant_text is never misrouted into toolOutput.
      let existingOutput = stagedTool === undefined ? state.toolOutput[frame.threadId]?.[frame.itemId] : undefined;
      if (existingOutput?.finishedRunId !== undefined) {
        if (newestRunId(t.lines) === existingOutput.finishedRunId || completedInNewestRun(t.lines, frame.itemId)) {
          return "noop";
        }
        existingOutput = undefined;
      }

      if (stagedTool !== undefined || existingOutput !== undefined || isToolOutputKind(frame.streamKind)) {
        if (stagedTool === undefined && existingOutput === undefined && completedInNewestRun(t.lines, frame.itemId)) {
          return "noop";
        }
        if (
          stagedTool !== undefined &&
          frame.replace !== true &&
          frame.offset !== 0 &&
          frame.offset === stagedTool.base + stagedTool.length
        ) {
          if (frame.text.length === 0) return "noop";
          stagedTool.chunks.push(frame.text);
          stagedTool.length += frame.text.length;
          if (stagedTool.kind === "command_output" && stagedTool.length > COMMAND_OUTPUT_TAIL_UTF16 * 2) {
            const kept = keepTail({ base: stagedTool.base, text: joinChunks(stagedTool.chunks) }, COMMAND_OUTPUT_TAIL_UTF16);
            stagedTool.base = kept.base;
            stagedTool.chunks = [kept.text];
            stagedTool.length = kept.text.length;
          }
          return "tool_output";
        }

        const held =
          stagedTool !== undefined
            ? { base: stagedTool.base, text: joinChunks(stagedTool.chunks) }
            : existingOutput !== undefined
              ? { base: existingOutput.base ?? 0, text: existingOutput.text }
              : null;
        const next = appendStream(held, frame);
        if (next === "resync") return "resync";
        if (next === "same") return "noop";
        const kind: ToolOutputKind =
          stagedTool?.kind ?? existingOutput?.kind ?? (isToolOutputKind(frame.streamKind) ? frame.streamKind : "command_output");
        const kept = kind === "command_output" ? keepTail(next, COMMAND_OUTPUT_TAIL_UTF16) : next;
        const replaced = (stagedTool !== undefined || existingOutput !== undefined) && (frame.replace === true || frame.offset === 0);
        const rev = (stagedTool?.rev ?? existingOutput?.rev ?? 0) + (replaced ? 1 : 0);

        let targetMap = threadToolMap;
        if (!targetMap) {
          targetMap = new Map<string, BufferedToolOutputEntry>();
          toolOutputs.set(frame.threadId, targetMap);
        }
        targetMap.set(frame.itemId, {
          kind,
          base: kept.base,
          chunks: [kept.text],
          length: kept.text.length,
          rev,
        });
        return "tool_output";
      }

      const threadStreamMap = streams.get(frame.threadId);
      const staged = threadStreamMap?.get(frame.itemId);
      const existingText = staged === undefined ? t.streaming[frame.itemId] : undefined;
      if (staged === undefined && existingText === undefined && completedInNewestRun(t.lines, frame.itemId)) {
        return "noop";
      }

      if (
        staged !== undefined &&
        frame.replace !== true &&
        frame.offset !== 0 &&
        frame.offset === staged.length
      ) {
        if (frame.text.length === 0) return "noop";
        staged.chunks.push(frame.text);
        staged.length += frame.text.length;
        return "streaming";
      }

      const heldText = staged !== undefined ? joinChunks(staged.chunks) : existingText;
      const next = appendStream(heldText === undefined ? null : { base: 0, text: heldText }, {
        text: frame.text,
        replace: frame.replace,
        offset: frame.replace === true ? 0 : frame.offset,
      });
      if (next === "resync") return "resync";
      if (next === "same") return "noop";

      const existingKind = staged?.streamKind ?? t.streamKinds[frame.itemId];
      const streamKind: ContentStreamKind = existingKind ?? frame.streamKind ?? "assistant_text";
      const streamKindChanged = staged !== undefined ? staged.streamKindChanged : t.streamKinds[frame.itemId] !== streamKind;
      const isFirstDelta = staged !== undefined ? staged.isFirstDelta : existingText === undefined;

      let targetMap = threadStreamMap;
      if (!targetMap) {
        targetMap = new Map<string, BufferedStreamEntry>();
        streams.set(frame.threadId, targetMap);
      }
      targetMap.set(frame.itemId, {
        chunks: [next.text],
        length: next.text.length,
        streamKind,
        streamKindChanged,
        isFirstDelta,
      });
      return "streaming";
    },

    hasPending() {
      return streams.size > 0 || toolOutputs.size > 0;
    },

    hasPendingStreaming() {
      return streams.size > 0;
    },

    hasPendingToolOutput() {
      return toolOutputs.size > 0;
    },

    hasToolOutput(threadId, itemId) {
      return toolOutputs.get(threadId)?.has(itemId) === true;
    },

    flush(state) {
      if (streams.size === 0 && toolOutputs.size === 0) {
        return { state, changedThreads: EMPTY_SET, changedToolOutputs: EMPTY_SET };
      }

      let nextThreads: Record<string, ThreadView> | null = null;
      const changedThreads = new Set<string>();
      for (const [threadId, items] of streams) {
        const view = state.threads[threadId];
        if (!view || items.size === 0) continue;
        const nextStreaming: Record<string, string> = { ...view.streaming };
        let nextStreamKinds: Record<string, ContentStreamKind> | null = null;
        let runIdForFirstSeen: string | null | undefined;
        let updatedView: ThreadView = view;
        for (const [itemId, entry] of items) {
          nextStreaming[itemId] = joinChunks(entry.chunks);
          if (entry.streamKindChanged) {
            if (nextStreamKinds === null) nextStreamKinds = { ...view.streamKinds };
            nextStreamKinds[itemId] = entry.streamKind;
          }
          if (entry.isFirstDelta) {
            if (runIdForFirstSeen === undefined) runIdForFirstSeen = newestRunId(view.lines);
            updatedView = withFirstSeen(updatedView, itemSeenKey(runIdForFirstSeen, itemId));
          }
        }
        updatedView = {
          ...updatedView,
          streaming: nextStreaming,
          streamKinds: nextStreamKinds ?? view.streamKinds,
        };
        if (nextThreads === null) nextThreads = { ...state.threads };
        nextThreads[threadId] = updatedView;
        changedThreads.add(threadId);
      }
      streams.clear();

      let nextToolOutput: Record<string, Record<string, ToolOutput>> | null = null;
      const changedToolOutputs = new Set<string>();
      for (const [threadId, items] of toolOutputs) {
        if (items.size === 0) continue;
        if (state.threads[threadId] === undefined) continue;
        const prevMap = state.toolOutput[threadId];
        const nextMap: Record<string, ToolOutput> = { ...prevMap };
        for (const [itemId, entry] of items) {
          const text = joinChunks(entry.chunks);
          const kept =
            entry.kind === "command_output"
              ? keepTail({ base: entry.base, text }, COMMAND_OUTPUT_TAIL_UTF16)
              : { base: entry.base, text };
          nextMap[itemId] = {
            kind: entry.kind,
            text: kept.text,
            ...(kept.base > 0 ? { base: kept.base } : {}),
            ...(entry.rev > 0 ? { rev: entry.rev } : {}),
          };
        }
        if (nextToolOutput === null) nextToolOutput = { ...state.toolOutput };
        nextToolOutput[threadId] = nextMap;
        changedToolOutputs.add(threadId);
      }
      toolOutputs.clear();

      if (nextThreads === null && nextToolOutput === null) {
        return { state, changedThreads: EMPTY_SET, changedToolOutputs: EMPTY_SET };
      }

      const nextState: HostState = {
        ...state,
        ...(nextThreads !== null ? { threads: nextThreads } : {}),
        ...(nextToolOutput !== null ? { toolOutput: nextToolOutput } : {}),
      };
      return { state: nextState, changedThreads, changedToolOutputs };
    },

    discardThread(threadId) {
      streams.delete(threadId);
      toolOutputs.delete(threadId);
    },

    clear() {
      streams.clear();
      toolOutputs.clear();
    },
  };
}

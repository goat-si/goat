import {
  retainedTerminalHistory,
  TERMINAL_SEQUENCE_GROUND,
} from "@goat2/contracts";

export interface TerminalOutputChunk {
  readonly startOffset: number;
  readonly bytes: Uint8Array;
  readonly byteLength: number;
}

export interface TerminalOutputState {
  readonly generation: number;
  readonly chunks: ReadonlyArray<TerminalOutputChunk>;
  readonly retainedBytes: number;
  readonly resetVersion: number;
  readonly nextOffset: number;
  // The terminal parser's state at the first retained byte. Trimming can cut a control
  // sequence, and a replay has to skip the rest of it instead of printing it.
  readonly sequenceState: number;
  /** Chunks before this byte offset are replayed to emulators but are no longer displayed text. */
  readonly textStartOffset: number;
}

export interface TerminalOutputCursor {
  readonly generation: number;
  readonly resetVersion: number;
  readonly offset: number;
  // The cut control sequence still open at `offset`, which the reader's terminal never entered.
  readonly sequenceState: number;
}

export const INITIAL_TERMINAL_OUTPUT_CURSOR = Object.freeze<TerminalOutputCursor>({
  generation: -1,
  resetVersion: -1,
  offset: 0,
  sequenceState: TERMINAL_SEQUENCE_GROUND,
});

export type TerminalOutputUpdate =
  | {
      readonly type: "none";
      readonly cursor: TerminalOutputCursor;
    }
  | {
      readonly type: "reset";
      readonly data: string;
      readonly cursor: TerminalOutputCursor;
    }
  | {
      readonly type: "append";
      readonly cursor: TerminalOutputCursor;
      readonly data: string;
    };

export type TerminalOutputBytesUpdate =
  | {
      readonly type: "none";
      readonly cursor: TerminalOutputCursor;
    }
  | {
      readonly type: "reset";
      readonly bytes: Uint8Array;
      readonly cursor: TerminalOutputCursor;
    }
  | {
      readonly type: "append";
      readonly cursor: TerminalOutputCursor;
      readonly bytes: Uint8Array;
    };

const DEFAULT_TERMINAL_CHUNK_BYTES = 16 * 1024;
const MAX_TERMINAL_OUTPUT_CHUNKS = 1_024;
const EMPTY_BYTES = new Uint8Array(0);
const textEncoder = new TextEncoder();
// A BOM at a retained chunk boundary is terminal data, not an encoding marker.
const textDecoder = new TextDecoder("utf-8", { ignoreBOM: true });

// Mirror of Rust `crates/goat2-host-terminal/src/terminal/history.rs` and
// `@goat2/contracts` `nextTerminalSequenceState`, operating directly on UTF-8 bytes.
const SEQUENCE_ESCAPE = 1;
const SEQUENCE_ESCAPE_INTERMEDIATE = 2;
const SEQUENCE_CSI = 3;
const SEQUENCE_DCS = 4;
const SEQUENCE_SOS_PM_APC = 5;
const SEQUENCE_OSC = 6;

function nextTerminalSequenceStateByte(
  state: number,
  byte: number,
  onC1ReturnToGround?: (byte: number) => void,
): number {
  if (byte === 0x1b) return SEQUENCE_ESCAPE;
  if (state === TERMINAL_SEQUENCE_GROUND || byte === 0x18 || byte === 0x1a) {
    return TERMINAL_SEQUENCE_GROUND;
  }
  const mode = state & 7;
  if (byte < 0x80) {
    switch (mode) {
      case SEQUENCE_ESCAPE:
        if (byte < 0x20 || byte === 0x7f) return mode;
        if (byte < 0x30) return SEQUENCE_ESCAPE_INTERMEDIATE;
        if (byte === 0x5b) return SEQUENCE_CSI;
        if (byte === 0x5d) return SEQUENCE_OSC;
        if (byte === 0x50) return SEQUENCE_DCS;
        return byte === 0x58 || byte === 0x5e || byte === 0x5f
          ? SEQUENCE_SOS_PM_APC
          : TERMINAL_SEQUENCE_GROUND;
      case SEQUENCE_ESCAPE_INTERMEDIATE:
        return byte >= 0x30 && byte !== 0x7f ? TERMINAL_SEQUENCE_GROUND : mode;
      case SEQUENCE_CSI:
        return byte >= 0x40 && byte !== 0x7f ? TERMINAL_SEQUENCE_GROUND : mode;
      case SEQUENCE_OSC:
        return byte === 0x07 ? TERMINAL_SEQUENCE_GROUND : mode;
      default:
        return mode;
    }
  }
  if (mode === SEQUENCE_OSC || byte >= 0xa0) return mode;
  if (byte === 0x9d) return SEQUENCE_OSC;
  if (byte === 0x90) return SEQUENCE_DCS;
  if (byte === 0x9b) return SEQUENCE_CSI;
  if (byte === 0x98 || byte >= 0x9e) return SEQUENCE_SOS_PM_APC;
  onC1ReturnToGround?.(byte);
  return TERMINAL_SEQUENCE_GROUND;
}

function terminalSequenceStateAfterBytes(
  state: number,
  bytes: Uint8Array,
  start = 0,
  end = bytes.byteLength,
): number {
  if (end <= start) return state;
  let escape = -1;
  for (let i = end - 1; i >= start; i -= 1) {
    if (bytes[i] === 0x1b) {
      escape = i;
      break;
    }
  }
  if (escape >= start) {
    state = SEQUENCE_ESCAPE;
    start = escape + 1;
  }
  for (let i = start; i < end && state !== TERMINAL_SEQUENCE_GROUND; i += 1) {
    state = nextTerminalSequenceStateByte(state, bytes[i] ?? 0);
  }
  return state;
}

function terminalSequenceEndBytes(state: number, bytes: Uint8Array): number {
  let index = 0;
  while (state !== TERMINAL_SEQUENCE_GROUND && index < bytes.byteLength) {
    state = nextTerminalSequenceStateByte(state, bytes[index] ?? 0);
    index += 1;
  }
  return index;
}

function retainedTerminalHistoryBytes(bytes: Uint8Array, maxBytes: number): Uint8Array {
  if (maxBytes <= 0 || bytes.byteLength === 0) return EMPTY_BYTES;
  if (bytes.byteLength <= maxBytes) return bytes;

  let start = bytes.byteLength - maxBytes;
  while (start < bytes.byteLength && ((bytes[start] ?? 0) & 0xc0) === 0x80) {
    start += 1;
  }
  const retained = bytes.subarray(start);
  let state = terminalSequenceStateAfterBytes(TERMINAL_SEQUENCE_GROUND, bytes, 0, start);
  if (state === TERMINAL_SEQUENCE_GROUND) return retained;

  let controlByte: number | null = null;
  let end = 0;
  while (state !== TERMINAL_SEQUENCE_GROUND && end < retained.byteLength) {
    state = nextTerminalSequenceStateByte(state, retained[end] ?? 0, (c1) => {
      if (c1 === 0x84 || c1 === 0x85 || c1 === 0x88 || c1 === 0x8d) {
        controlByte = c1;
      }
    });
    end += 1;
  }
  const tail = retained.subarray(end);
  if (controlByte === null || tail.byteLength + 2 > maxBytes) {
    return tail;
  }
  const out = new Uint8Array(2 + tail.byteLength);
  out[0] = 0x1b;
  out[1] = controlByte - 0x40;
  out.set(tail, 2);
  return out;
}

export const EMPTY_TERMINAL_OUTPUT_STATE = Object.freeze<TerminalOutputState>({
  generation: 0,
  chunks: Object.freeze([]),
  retainedBytes: 0,
  resetVersion: 0,
  nextOffset: 0,
  sequenceState: TERMINAL_SEQUENCE_GROUND,
  textStartOffset: 0,
});

function concatByteSlices(slices: ReadonlyArray<Uint8Array>): Uint8Array {
  const [first] = slices;
  if (first === undefined) return EMPTY_BYTES;
  if (slices.length === 1) return first;
  let total = 0;
  for (const slice of slices) total += slice.byteLength;
  if (total === 0) return EMPTY_BYTES;
  const merged = new Uint8Array(total);
  let offset = 0;
  for (const slice of slices) {
    merged.set(slice, offset);
    offset += slice.byteLength;
  }
  return merged;
}

function concatChunkBytes(chunks: ReadonlyArray<TerminalOutputChunk>): Uint8Array {
  const [first] = chunks;
  if (first === undefined) return EMPTY_BYTES;
  if (chunks.length === 1) return first.bytes;
  let total = 0;
  for (const chunk of chunks) total += chunk.byteLength;
  if (total === 0) return EMPTY_BYTES;
  const merged = new Uint8Array(total);
  let offset = 0;
  for (const chunk of chunks) {
    merged.set(chunk.bytes, offset);
    offset += chunk.byteLength;
  }
  return merged;
}

function splitByteChunks(
  bytes: Uint8Array,
  firstOffset: number,
  maxChunkBytes = DEFAULT_TERMINAL_CHUNK_BYTES,
): {
  readonly chunks: ReadonlyArray<TerminalOutputChunk>;
  readonly nextOffset: number;
  readonly byteLength: number;
} {
  if (bytes.byteLength === 0) {
    return { chunks: [], nextOffset: firstOffset, byteLength: 0 };
  }
  if (bytes.byteLength <= maxChunkBytes) {
    return {
      chunks: [{ startOffset: firstOffset, bytes, byteLength: bytes.byteLength }],
      nextOffset: firstOffset + bytes.byteLength,
      byteLength: bytes.byteLength,
    };
  }

  const chunks: TerminalOutputChunk[] = [];
  let offset = 0;
  while (offset < bytes.byteLength) {
    let end = Math.min(offset + maxChunkBytes, bytes.byteLength);
    while (end < bytes.byteLength && ((bytes[end] ?? 0) & 0xc0) === 0x80) {
      end -= 1;
    }
    // A degenerate budget smaller than one code point still has to advance:
    // include the whole code point rather than looping forever.
    if (end <= offset) {
      end = Math.min(offset + maxChunkBytes, bytes.byteLength);
      while (end < bytes.byteLength && ((bytes[end] ?? 0) & 0xc0) === 0x80) {
        end += 1;
      }
    }
    const slice = bytes.subarray(offset, end);
    chunks.push({
      startOffset: firstOffset + offset,
      bytes: slice,
      byteLength: slice.byteLength,
    });
    offset = end;
  }

  return {
    chunks,
    nextOffset: firstOffset + bytes.byteLength,
    byteLength: bytes.byteLength,
  };
}

function compactRetainedChunks(chunks: ReadonlyArray<TerminalOutputChunk>): TerminalOutputChunk[] {
  const compacted: TerminalOutputChunk[] = [];
  for (const chunk of chunks) {
    const previous = compacted.at(-1);
    if (
      previous !== undefined &&
      previous.startOffset + previous.byteLength === chunk.startOffset &&
      previous.byteLength + chunk.byteLength <= DEFAULT_TERMINAL_CHUNK_BYTES
    ) {
      const merged = new Uint8Array(previous.byteLength + chunk.byteLength);
      merged.set(previous.bytes, 0);
      merged.set(chunk.bytes, previous.byteLength);
      compacted[compacted.length - 1] = {
        startOffset: previous.startOffset,
        bytes: merged,
        byteLength: merged.byteLength,
      };
    } else {
      compacted.push(chunk);
    }
  }
  return compacted;
}

function trimOutputChunkStart(
  chunk: TerminalOutputChunk,
  bytesToDrop: number,
): TerminalOutputChunk {
  let offset = Math.min(bytesToDrop, chunk.byteLength);
  while (offset < chunk.byteLength && ((chunk.bytes[offset] ?? 0) & 0xc0) === 0x80) {
    offset += 1;
  }
  const bytes = chunk.bytes.subarray(offset);
  return {
    startOffset: chunk.startOffset + offset,
    bytes,
    byteLength: bytes.byteLength,
  };
}

function appendOutputBytes(
  current: TerminalOutputState,
  bytes: Uint8Array,
  maxBufferBytes: number,
): TerminalOutputState {
  if (bytes.byteLength === 0) return current;
  if (maxBufferBytes <= 0) {
    return {
      generation: current.generation,
      chunks: [],
      retainedBytes: 0,
      resetVersion: current.resetVersion + 1,
      nextOffset: current.nextOffset + bytes.byteLength,
      sequenceState: TERMINAL_SEQUENCE_GROUND,
      textStartOffset: current.textStartOffset,
    };
  }
  const appended = splitByteChunks(
    bytes,
    current.nextOffset,
    Math.min(DEFAULT_TERMINAL_CHUNK_BYTES, Math.max(1, maxBufferBytes)),
  );

  const chunks = [...current.chunks, ...appended.chunks];
  let retainedBytes = current.retainedBytes + appended.byteLength;
  let sequenceState = current.sequenceState;
  let firstRetainedIndex = 0;
  let evictedAny = false;
  while (retainedBytes > maxBufferBytes) {
    const first = chunks[firstRetainedIndex];
    if (first === undefined) break;
    evictedAny = true;
    const bytesToDrop = retainedBytes - maxBufferBytes;
    if (bytesToDrop < first.byteLength) {
      const trimmed = trimOutputChunkStart(first, bytesToDrop);
      const dropped = first.byteLength - trimmed.byteLength;
      sequenceState = terminalSequenceStateAfterBytes(sequenceState, first.bytes, 0, dropped);
      retainedBytes -= dropped;
      if (trimmed.byteLength > 0) {
        chunks[firstRetainedIndex] = trimmed;
      } else {
        firstRetainedIndex += 1;
      }
      break;
    }
    sequenceState = terminalSequenceStateAfterBytes(sequenceState, first.bytes);
    retainedBytes -= first.byteLength;
    firstRetainedIndex += 1;
  }

  // If eviction stopped right after a chunk that ended mid-UTF-8-character, drop any
  // orphaned leading continuation bytes in the following chunk so retention starts on a boundary.
  if (evictedAny) {
    for (;;) {
      const first = chunks[firstRetainedIndex];
      if (first === undefined) break;
      let drop = 0;
      while (drop < first.byteLength && ((first.bytes[drop] ?? 0) & 0xc0) === 0x80) {
        drop += 1;
      }
      if (drop === 0) break;
      sequenceState = terminalSequenceStateAfterBytes(sequenceState, first.bytes, 0, drop);
      retainedBytes -= drop;
      if (drop >= first.byteLength) {
        firstRetainedIndex += 1;
      } else {
        const rest = first.bytes.subarray(drop);
        chunks[firstRetainedIndex] = {
          startOffset: first.startOffset + drop,
          bytes: rest,
          byteLength: rest.byteLength,
        };
        break;
      }
    }
  }

  let retainedChunks = firstRetainedIndex === 0 ? chunks : chunks.slice(firstRetainedIndex);
  if (retainedChunks.length > MAX_TERMINAL_OUTPUT_CHUNKS) {
    retainedChunks = compactRetainedChunks(retainedChunks);
    const excessChunks = retainedChunks.length - MAX_TERMINAL_OUTPUT_CHUNKS;
    if (excessChunks > 0) {
      for (const chunk of retainedChunks.slice(0, excessChunks)) {
        sequenceState = terminalSequenceStateAfterBytes(sequenceState, chunk.bytes);
        retainedBytes -= chunk.byteLength;
      }
      retainedChunks = retainedChunks.slice(excessChunks);
    }
  }

  return {
    generation: current.generation,
    chunks: retainedChunks,
    retainedBytes,
    resetVersion: current.resetVersion,
    nextOffset: appended.nextOffset,
    sequenceState,
    textStartOffset: current.textStartOffset,
  };
}

function appendOutput(
  current: TerminalOutputState,
  data: string,
  maxBufferBytes: number,
): TerminalOutputState {
  if (data.length === 0) return current;
  return appendOutputBytes(current, textEncoder.encode(data), maxBufferBytes);
}

function resetOutputBytes(
  current: TerminalOutputState,
  bytes: Uint8Array,
  maxBufferBytes: number,
): TerminalOutputState {
  const retained = retainedTerminalHistoryBytes(bytes, maxBufferBytes);
  const reset = splitByteChunks(
    retained,
    0,
    Math.min(DEFAULT_TERMINAL_CHUNK_BYTES, Math.max(1, maxBufferBytes)),
  );
  return {
    generation: current.generation,
    chunks: reset.chunks,
    retainedBytes: reset.byteLength,
    resetVersion: current.resetVersion + 1,
    nextOffset: reset.nextOffset,
    sequenceState: TERMINAL_SEQUENCE_GROUND,
    textStartOffset: 0,
  };
}

function resetOutput(
  current: TerminalOutputState,
  data: string,
  maxBufferBytes: number,
): TerminalOutputState {
  const retained = retainedTerminalHistory(data, maxBufferBytes);
  const encoded = retained.length === 0 ? EMPTY_BYTES : textEncoder.encode(retained);
  const reset = splitByteChunks(
    encoded,
    0,
    Math.min(DEFAULT_TERMINAL_CHUNK_BYTES, Math.max(1, maxBufferBytes)),
  );
  return {
    generation: current.generation,
    chunks: reset.chunks,
    retainedBytes: reset.byteLength,
    resetVersion: current.resetVersion + 1,
    nextOffset: reset.nextOffset,
    sequenceState: TERMINAL_SEQUENCE_GROUND,
    textStartOffset: 0,
  };
}

// Erases the screen and scrollback only. A full emulator reset would drop the
// screen and input modes the still-running program negotiated.
const CLEAR_TERMINAL_BYTES = textEncoder.encode("\u001b[H\u001b[2J\u001b[3J");

/** Earlier output stays retained so a replay from the start restores those modes. */
function clearOutput(current: TerminalOutputState, maxBufferBytes: number): TerminalOutputState {
  // The erase rides over the budget: trimming here would evict the output that set those modes.
  const cleared = appendOutputBytes(
    current,
    CLEAR_TERMINAL_BYTES,
    maxBufferBytes <= 0
      ? maxBufferBytes
      : Math.max(maxBufferBytes, current.retainedBytes + CLEAR_TERMINAL_BYTES.byteLength),
  );
  return { ...cleared, textStartOffset: cleared.nextOffset };
}

/** Everything a fresh emulator replays: retained output from outside any control sequence. */
export function terminalOutputReplay(output: TerminalOutputState): string {
  const bytes = concatChunkBytes(output.chunks);
  const start = terminalSequenceEndBytes(output.sequenceState, bytes);
  return textDecoder.decode(start === 0 ? bytes : bytes.subarray(start));
}

/** The output as plain text, for surfaces that do not interpret escape sequences. */
export function terminalOutputText(output: TerminalOutputState): string {
  const bytes = concatChunkBytes(output.chunks);
  const firstOffset = output.chunks[0]?.startOffset ?? output.nextOffset;
  const start = Math.max(
    terminalSequenceEndBytes(output.sequenceState, bytes),
    output.textStartOffset - firstOffset,
  );
  if (start >= bytes.byteLength) return "";
  return textDecoder.decode(start <= 0 ? bytes : bytes.subarray(start));
}

export function readTerminalOutputBytesUpdate(
  output: TerminalOutputState,
  cursor: TerminalOutputCursor,
): TerminalOutputBytesUpdate {
  const position = {
    generation: output.generation,
    resetVersion: output.resetVersion,
    offset: output.nextOffset,
  };
  const firstChunk = output.chunks[0];
  if (
    cursor.generation !== output.generation ||
    cursor.resetVersion !== output.resetVersion ||
    cursor.offset < (firstChunk?.startOffset ?? output.nextOffset)
  ) {
    const bytes = concatChunkBytes(output.chunks);
    const start = terminalSequenceEndBytes(output.sequenceState, bytes);
    return {
      type: "reset",
      bytes: start === 0 ? bytes : bytes.subarray(start),
      cursor: {
        ...position,
        sequenceState: terminalSequenceStateAfterBytes(output.sequenceState, bytes, 0, start),
      },
    };
  }

  // Appends and compaction preserve offset order, so unread chunks form a suffix.
  let firstUnread = output.chunks.length;
  while (firstUnread > 0) {
    const chunk = output.chunks[firstUnread - 1];
    if (chunk === undefined || !(chunk.startOffset + chunk.byteLength > cursor.offset)) break;
    firstUnread -= 1;
  }
  const unreadSlices: Uint8Array[] = [];
  for (const chunk of output.chunks.slice(firstUnread)) {
    const sliceStart = Math.max(0, cursor.offset - chunk.startOffset);
    unreadSlices.push(sliceStart === 0 ? chunk.bytes : chunk.bytes.subarray(sliceStart));
  }
  const bytes = concatByteSlices(unreadSlices);
  const start = terminalSequenceEndBytes(cursor.sequenceState, bytes);
  const nextCursor = {
    ...position,
    sequenceState: terminalSequenceStateAfterBytes(cursor.sequenceState, bytes, 0, start),
  };
  if (start === bytes.byteLength) {
    return { type: "none", cursor: nextCursor };
  }
  return {
    type: "append",
    bytes: start === 0 ? bytes : bytes.subarray(start),
    cursor: nextCursor,
  };
}

export function readTerminalOutputUpdate(
  output: TerminalOutputState,
  cursor: TerminalOutputCursor,
): TerminalOutputUpdate {
  const update = readTerminalOutputBytesUpdate(output, cursor);
  if (update.type === "none") return update;
  return {
    type: update.type,
    data: textDecoder.decode(update.bytes),
    cursor: update.cursor,
  };
}

export { appendOutput, appendOutputBytes, clearOutput, resetOutput, resetOutputBytes };

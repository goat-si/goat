import type {
  EnvironmentId,
  TerminalAttachStreamEvent,
  TerminalMetadataStreamEvent,
  TerminalSessionSnapshot,
  TerminalSummary,
  ThreadId,
} from "@goat2/contracts";
import { DEFAULT_MAX_TERMINAL_BUFFER_BYTES } from "@goat2/contracts";
import {
  appendOutput,
  clearOutput,
  EMPTY_TERMINAL_OUTPUT_STATE,
  resetOutput,
  type TerminalOutputState,
} from "./terminalOutput.ts";

export {
  INITIAL_TERMINAL_OUTPUT_CURSOR,
  readTerminalOutputUpdate,
  terminalOutputReplay,
  terminalOutputText,
  type TerminalOutputCursor,
  type TerminalOutputState,
  type TerminalOutputUpdate,
} from "./terminalOutput.ts";
export { DEFAULT_MAX_TERMINAL_BUFFER_BYTES } from "@goat2/contracts";

/** The PTY grid every renderer of a shared terminal draws. */
export interface TerminalGrid {
  readonly cols: number;
  readonly rows: number;
}

/**
 * Optional OSC 7501 structured terminal program state (T3 wire contract, backward-compatible when absent).
 */
export interface TerminalProgramState {
  readonly state: "idle" | "working" | "done" | "blocked" | "error";
  readonly blockedKind?: "permission" | "question" | "auth" | undefined;
  readonly title?: string | undefined;
  readonly message?: string | undefined;
  readonly progress?: number | undefined;
  readonly revision?: number | undefined;
}

export interface TerminalSessionState {
  readonly summary: TerminalSummary | null;
  readonly output: TerminalOutputState;
  /** Null when the server predates shared terminal geometry. */
  readonly grid: TerminalGrid | null;
  readonly status: TerminalSessionSnapshot["status"] | "closed";
  readonly error: string | null;
  readonly hasRunningSubprocess: boolean;
  readonly updatedAt: string | null;
  readonly version: number;
  readonly lifecycleVersion: number;
  /** Increments on terminal restart or replacement by a different host PTY; used to invalidate pending input. */
  readonly restartVersion: number;
  /** Increments when the host confirms live continuity on the current PTY (terminal_resume / live output). */
  readonly resumeConfirmedVersion: number;
  /** Host PTY identifier when known; changing from one live PTY to another invalidates queued input. */
  readonly hostTerminalId?: string | undefined;
  /** Host cursor epoch when known; changing epoch on the same hostTerminalId indicates a fresh PTY attach/restart. */
  readonly cursorEpoch?: number | undefined;
  /** Monotonic UTF-8 byte offset received in this attachment for cursor-based wake/resume probes. */
  readonly byteCursor: number;
  /** Optional OSC 7501 program state; undefined when absent or cleared. */
  readonly programState?: TerminalProgramState | undefined;
  /** Optional shared-size leadership flag from host resize events (`false` when another viewer leads). */
  readonly leads?: boolean | undefined;
}

export interface TerminalBufferState {
  readonly output: TerminalOutputState;
  readonly grid: TerminalGrid | null;
  readonly status: TerminalSessionSnapshot["status"] | "closed";
  readonly error: string | null;
  readonly updatedAt: string | null;
  readonly version: number;
  readonly lifecycleVersion: number;
  /** Increments on terminal restart or replacement by a different host PTY; used to invalidate pending input. */
  readonly restartVersion: number;
  /** Increments when the host confirms live continuity on the current PTY (terminal_resume / live output). */
  readonly resumeConfirmedVersion: number;
  /** Host PTY identifier when known; changing from one live PTY to another invalidates queued input. */
  readonly hostTerminalId?: string | undefined;
  /** Host cursor epoch when known; changing epoch on the same hostTerminalId indicates a fresh PTY attach/restart. */
  readonly cursorEpoch?: number | undefined;
  /** Monotonic UTF-8 byte offset received in this attachment for cursor-based wake/resume probes. */
  readonly byteCursor: number;
  /** Optional OSC 7501 program state; undefined when absent or cleared. */
  readonly programState?: TerminalProgramState | undefined;
  /** Optional shared-size leadership flag from host resize events (`false` when another viewer leads). */
  readonly leads?: boolean | undefined;
}

export interface KnownTerminalSessionTarget {
  readonly environmentId: EnvironmentId;
  readonly threadId: ThreadId;
  readonly terminalId: string;
}

export interface KnownTerminalSession {
  readonly target: KnownTerminalSessionTarget;
  readonly state: TerminalSessionState;
}

export function selectRunningSubprocessTerminalIds(
  sessions: ReadonlyArray<KnownTerminalSession>,
): ReadonlyArray<string> {
  return sessions
    .filter((session) => session.state.hasRunningSubprocess)
    .map((session) => session.target.terminalId);
}

export const EMPTY_TERMINAL_BUFFER_STATE = Object.freeze<TerminalBufferState>({
  output: EMPTY_TERMINAL_OUTPUT_STATE,
  grid: null,
  status: "closed",
  error: null,
  updatedAt: null,
  version: 0,
  lifecycleVersion: 0,
  restartVersion: 0,
  resumeConfirmedVersion: 0,
  byteCursor: 0,
});

export const EMPTY_TERMINAL_SESSION_STATE = Object.freeze<TerminalSessionState>({
  summary: null,
  output: EMPTY_TERMINAL_OUTPUT_STATE,
  grid: null,
  status: "closed",
  error: null,
  hasRunningSubprocess: false,
  updatedAt: null,
  version: 0,
  lifecycleVersion: 0,
  restartVersion: 0,
  resumeConfirmedVersion: 0,
  byteCursor: 0,
});

const utf8ByteCounter = new TextEncoder();

export function terminalUtf8ByteLength(text: string): number {
  return text.length === 0 ? 0 : utf8ByteCounter.encode(text).byteLength;
}

function readOptionalProgramState(source: unknown): TerminalProgramState | undefined {
  if (typeof source !== "object" || source === null || !("programState" in source)) {
    return undefined;
  }
  const candidate = (source as { readonly programState?: unknown }).programState;
  if (typeof candidate !== "object" || candidate === null) return undefined;
  const state = (candidate as { readonly state?: unknown }).state;
  if (
    state !== "idle" &&
    state !== "working" &&
    state !== "done" &&
    state !== "blocked" &&
    state !== "error"
  ) {
    return undefined;
  }
  return candidate as TerminalProgramState;
}

function readOptionalLeads(source: unknown): boolean | undefined {
  if (typeof source !== "object" || source === null || !("leads" in source)) {
    return undefined;
  }
  const leads = (source as { readonly leads?: unknown }).leads;
  return typeof leads === "boolean" ? leads : undefined;
}

function readOptionalHostTerminalId(source: unknown): string | undefined {
  if (typeof source !== "object" || source === null || !("hostTerminalId" in source)) {
    return undefined;
  }
  const value = (source as { readonly hostTerminalId?: unknown }).hostTerminalId;
  return typeof value === "string" && value.length > 0 ? value : undefined;
}

function readOptionalCursorEpoch(source: unknown): number | undefined {
  if (typeof source !== "object" || source === null || !("cursorEpoch" in source)) {
    return undefined;
  }
  const value = (source as { readonly cursorEpoch?: unknown }).cursorEpoch;
  return typeof value === "number" && Number.isFinite(value) && value >= 0 ? Math.floor(value) : undefined;
}

function readOptionalResumed(source: unknown): boolean | undefined {
  if (typeof source !== "object" || source === null || !("resumed" in source)) {
    return undefined;
  }
  const value = (source as { readonly resumed?: unknown }).resumed;
  return typeof value === "boolean" ? value : undefined;
}

function readOptionalByteCursor(source: unknown, fallback: number): number {
  if (typeof source !== "object" || source === null) return fallback;
  const raw =
    "byteOffset" in source
      ? (source as { readonly byteOffset?: unknown }).byteOffset
      : "after" in source
        ? (source as { readonly after?: unknown }).after
        : undefined;
  return typeof raw === "number" && Number.isFinite(raw) && raw >= 0 ? Math.floor(raw) : fallback;
}

let terminalAttachGeneration = 0;

/** A reinstalled attach stream must not reuse an old renderer's output cursor. */
export function nextTerminalAttachSeedState(): TerminalBufferState {
  return {
    ...EMPTY_TERMINAL_BUFFER_STATE,
    output: {
      ...EMPTY_TERMINAL_OUTPUT_STATE,
      generation: ++terminalAttachGeneration,
    },
  };
}

function terminalBufferStateFromSnapshot(
  snapshot: TerminalSessionSnapshot,
  maxBufferBytes: number,
  current: TerminalBufferState = EMPTY_TERMINAL_BUFFER_STATE,
): TerminalBufferState {
  const output = resetOutput(current.output, snapshot.history, maxBufferBytes);
  const programState = readOptionalProgramState(snapshot);
  const leads = readOptionalLeads(snapshot);
  const nextHostTerminalId = readOptionalHostTerminalId(snapshot) ?? current.hostTerminalId;
  const nextCursorEpoch = readOptionalCursorEpoch(snapshot) ?? current.cursorEpoch;
  const hostReplaced =
    current.hostTerminalId !== undefined &&
    nextHostTerminalId !== undefined &&
    current.hostTerminalId !== nextHostTerminalId;
  const epochChanged =
    current.cursorEpoch !== undefined &&
    nextCursorEpoch !== undefined &&
    current.cursorEpoch !== nextCursorEpoch;
  const ptyChanged = hostReplaced || epochChanged;
  return {
    output,
    grid: nextGrid(current.grid, snapshot),
    status: snapshot.status,
    error: null,
    updatedAt: snapshot.updatedAt,
    version: current.version + 1,
    lifecycleVersion: current.lifecycleVersion,
    restartVersion: ptyChanged ? current.restartVersion + 1 : current.restartVersion,
    resumeConfirmedVersion:
      current.version > 0 && !ptyChanged && snapshot.status === "running"
        ? current.resumeConfirmedVersion + 1
        : current.resumeConfirmedVersion,
    ...(nextHostTerminalId !== undefined ? { hostTerminalId: nextHostTerminalId } : {}),
    ...(nextCursorEpoch !== undefined ? { cursorEpoch: nextCursorEpoch } : {}),
    byteCursor: readOptionalByteCursor(snapshot, output.retainedBytes),
    ...(programState !== undefined ? { programState } : {}),
    ...(leads !== undefined ? { leads } : {}),
  };
}

function nextGrid(
  current: TerminalGrid | null,
  source: { readonly cols?: number | undefined; readonly rows?: number | undefined },
): TerminalGrid | null {
  if (source.cols === undefined || source.rows === undefined) return current;
  return current?.cols === source.cols && current.rows === source.rows
    ? current
    : { cols: source.cols, rows: source.rows };
}

function latestTimestamp(left: string | null, right: string | null): string | null {
  if (left === null) return right;
  if (right === null) return left;
  return Date.parse(left) >= Date.parse(right) ? left : right;
}

export function combineTerminalSessionState(
  summary: TerminalSummary | null,
  buffer: TerminalBufferState,
): TerminalSessionState {
  const programState = buffer.programState ?? readOptionalProgramState(summary);
  return {
    summary,
    output: buffer.output,
    grid: buffer.grid,
    status: buffer.version > 0 ? buffer.status : (summary?.status ?? buffer.status),
    error: buffer.error,
    hasRunningSubprocess: summary?.hasRunningSubprocess ?? false,
    updatedAt: latestTimestamp(summary?.updatedAt ?? null, buffer.updatedAt),
    version: buffer.version,
    lifecycleVersion: buffer.lifecycleVersion,
    restartVersion: buffer.restartVersion,
    resumeConfirmedVersion: buffer.resumeConfirmedVersion,
    ...(buffer.hostTerminalId !== undefined ? { hostTerminalId: buffer.hostTerminalId } : {}),
    ...(buffer.cursorEpoch !== undefined ? { cursorEpoch: buffer.cursorEpoch } : {}),
    byteCursor: buffer.byteCursor,
    ...(programState !== undefined ? { programState } : {}),
    ...(buffer.leads !== undefined ? { leads: buffer.leads } : {}),
  };
}

export function applyTerminalAttachStreamEvent(
  current: TerminalBufferState,
  event: TerminalAttachStreamEvent,
  maxBufferBytes = DEFAULT_MAX_TERMINAL_BUFFER_BYTES,
): TerminalBufferState {
  switch (event.type) {
    case "snapshot": {
      if (current.version === 0) {
        return terminalBufferStateFromSnapshot(event.snapshot, maxBufferBytes, current);
      }
      // A later snapshot is a new server attachment, as after a socket reconnect. It starts a
      // new generation because viewers replay their measured grid once per generation.
      const reattached = {
        ...current,
        output: { ...current.output, generation: ++terminalAttachGeneration },
      };
      return {
        ...terminalBufferStateFromSnapshot(event.snapshot, maxBufferBytes, reattached),
        lifecycleVersion: current.lifecycleVersion + 1,
      };
    }
    case "restarted":
      return {
        ...terminalBufferStateFromSnapshot(event.snapshot, maxBufferBytes, current),
        lifecycleVersion: current.lifecycleVersion + 1,
        restartVersion: current.restartVersion + 1,
      };
    case "output": {
      const nextHostTerminalId = readOptionalHostTerminalId(event) ?? current.hostTerminalId;
      const nextCursorEpoch = readOptionalCursorEpoch(event) ?? current.cursorEpoch;
      const hostReplaced =
        current.hostTerminalId !== undefined &&
        nextHostTerminalId !== undefined &&
        current.hostTerminalId !== nextHostTerminalId;
      const epochChanged =
        current.cursorEpoch !== undefined &&
        nextCursorEpoch !== undefined &&
        current.cursorEpoch !== nextCursorEpoch;
      const ptyChanged = hostReplaced || epochChanged;
      return {
        ...current,
        output: appendOutput(current.output, event.data, maxBufferBytes),
        status: current.status === "closed" ? "running" : current.status,
        error: null,
        version: current.version + 1,
        restartVersion: ptyChanged ? current.restartVersion + 1 : current.restartVersion,
        resumeConfirmedVersion: ptyChanged
          ? current.resumeConfirmedVersion
          : current.resumeConfirmedVersion + 1,
        ...(nextHostTerminalId !== undefined ? { hostTerminalId: nextHostTerminalId } : {}),
        ...(nextCursorEpoch !== undefined ? { cursorEpoch: nextCursorEpoch } : {}),
        byteCursor: readOptionalByteCursor(
          event,
          current.byteCursor + terminalUtf8ByteLength(event.data),
        ),
      };
    }
    case "cleared":
      return {
        ...current,
        output: clearOutput(current.output, maxBufferBytes),
        error: null,
        version: current.version + 1,
      };
    case "exited":
      return {
        ...current,
        status: "exited",
        error: null,
        version: current.version + 1,
      };
    case "closed":
      return {
        ...current,
        status: "closed",
        error: null,
        version: current.version + 1,
      };
    case "error":
      return {
        ...current,
        status: "error",
        error: event.message,
        version: current.version + 1,
      };
    case "activity": {
      const grid = nextGrid(current.grid, event);
      const hasProgramStateKey = "programState" in event;
      const nextProgramState = hasProgramStateKey
        ? readOptionalProgramState(event)
        : current.programState;
      const nextLeads = readOptionalLeads(event) ?? current.leads;
      const nextHostTerminalId = readOptionalHostTerminalId(event) ?? current.hostTerminalId;
      const nextCursorEpoch = readOptionalCursorEpoch(event) ?? current.cursorEpoch;
      const resumed = readOptionalResumed(event);
      const hostReplaced =
        current.hostTerminalId !== undefined &&
        nextHostTerminalId !== undefined &&
        current.hostTerminalId !== nextHostTerminalId;
      const epochChanged =
        current.cursorEpoch !== undefined &&
        nextCursorEpoch !== undefined &&
        current.cursorEpoch !== nextCursorEpoch;
      const ptyChanged = hostReplaced || epochChanged;
      const nextRestartVersion = ptyChanged ? current.restartVersion + 1 : current.restartVersion;
      const nextResumeConfirmedVersion =
        resumed === true && !ptyChanged
          ? current.resumeConfirmedVersion + 1
          : current.resumeConfirmedVersion;
      if (
        grid === current.grid &&
        nextProgramState === current.programState &&
        nextLeads === current.leads &&
        nextHostTerminalId === current.hostTerminalId &&
        nextCursorEpoch === current.cursorEpoch &&
        nextRestartVersion === current.restartVersion &&
        nextResumeConfirmedVersion === current.resumeConfirmedVersion
      ) {
        return current;
      }
      const next: TerminalBufferState = {
        output: current.output,
        grid,
        status: resumed === true && current.status === "closed" ? "running" : current.status,
        error: current.error,
        updatedAt: current.updatedAt,
        version: current.version,
        lifecycleVersion: current.lifecycleVersion,
        restartVersion: nextRestartVersion,
        resumeConfirmedVersion: nextResumeConfirmedVersion,
        ...(nextHostTerminalId !== undefined ? { hostTerminalId: nextHostTerminalId } : {}),
        ...(nextCursorEpoch !== undefined ? { cursorEpoch: nextCursorEpoch } : {}),
        byteCursor: current.byteCursor,
        ...(nextProgramState !== undefined ? { programState: nextProgramState } : {}),
        ...(nextLeads !== undefined ? { leads: nextLeads } : {}),
      };
      return next;
    }
  }
}

export const TERMINAL_WAKE_POLL_INTERVAL_MS = 2_000;
export const TERMINAL_WAKE_JUMP_THRESHOLD_MS = 10_000;

export interface TerminalWakeEvent {
  readonly gapMs: number;
  readonly reason: "clock-jump" | "foreground";
}

export interface TerminalWakeDetector {
  /** Evaluates a 2-second poll tick and returns a wake event if the wall-clock jumped > threshold. */
  readonly tick: (nowMs: number) => TerminalWakeEvent | null;
  /** Marks that the mobile app entered background or inactive state. */
  readonly markBackground: (nowMs: number) => void;
  /** Evaluates returning to active foreground; fires immediately after background or a sleep gap. */
  readonly onForeground: (nowMs: number) => TerminalWakeEvent | null;
  /** Resets the baseline timestamp. */
  readonly reset: (nowMs: number) => void;
}

export function createTerminalWakeDetector(options: {
  readonly initialNowMs: number;
  readonly jumpThresholdMs?: number;
}): TerminalWakeDetector {
  const jumpThresholdMs = options.jumpThresholdMs ?? TERMINAL_WAKE_JUMP_THRESHOLD_MS;
  let lastSeenMs = options.initialNowMs;
  let backgrounded = false;

  return {
    tick(nowMs) {
      const gapMs = nowMs - lastSeenMs;
      lastSeenMs = nowMs;
      if (gapMs > jumpThresholdMs) {
        backgrounded = false;
        return { gapMs, reason: "clock-jump" };
      }
      return null;
    },
    markBackground(nowMs) {
      backgrounded = true;
      lastSeenMs = nowMs;
    },
    onForeground(nowMs) {
      const gapMs = Math.max(0, nowMs - lastSeenMs);
      const wasBackgrounded = backgrounded;
      backgrounded = false;
      lastSeenMs = nowMs;
      if (wasBackgrounded || gapMs > jumpThresholdMs) {
        return { gapMs, reason: "foreground" };
      }
      return null;
    },
    reset(nowMs) {
      backgrounded = false;
      lastSeenMs = nowMs;
    },
  };
}

export const DEFAULT_MAX_PENDING_TERMINAL_INPUT_ENTRIES = 64;
export const DEFAULT_MAX_PENDING_TERMINAL_INPUT_BYTES = 16_384;

export interface TerminalPendingInputSnapshot {
  readonly holding: boolean;
  readonly flushing: boolean;
  readonly pendingCount: number;
  readonly pendingBytes: number;
  readonly droppedCount: number;
}

export interface TerminalPendingInputQueue {
  /** Hold subsequent keystrokes during brief link verification/re-attach. Never re-enqueues in-flight writes. */
  readonly hold: () => void;
  /** Queue a keystroke while holding; returns false if empty or over the bounded FIFO capacity. */
  readonly enqueue: (data: string) => boolean;
  /** Drain queued keystrokes strictly in FIFO order. Halts without retrying an ambiguous failed write. */
  readonly flush: (
    write: (data: string) => Promise<boolean>,
  ) => Promise<{ readonly flushedCount: number; readonly haltedOnAmbiguousFailure: boolean }>;
  /** Release hold without flushing (e.g. verification passed with empty queue) or discard everything. */
  readonly release: () => void;
  /** Discard all queued keystrokes and exit holding mode (on terminal exit, close, or switch). */
  readonly clear: () => void;
  readonly getSnapshot: () => TerminalPendingInputSnapshot;
}

export function createTerminalPendingInputQueue(options?: {
  readonly maxEntries?: number;
  readonly maxBytes?: number;
  readonly onChange?: (snapshot: TerminalPendingInputSnapshot) => void;
}): TerminalPendingInputQueue {
  const maxEntries = options?.maxEntries ?? DEFAULT_MAX_PENDING_TERMINAL_INPUT_ENTRIES;
  const maxBytes = options?.maxBytes ?? DEFAULT_MAX_PENDING_TERMINAL_INPUT_BYTES;
  const entries: Array<{ readonly data: string; readonly bytes: number }> = [];
  let holding = false;
  let flushing = false;
  let inFlight = false;
  let pendingBytes = 0;
  let droppedCount = 0;
  let holdGeneration = 0;
  let activeDrainPromise: Promise<{
    readonly flushedCount: number;
    readonly haltedOnAmbiguousFailure: boolean;
  }> | null = null;
  let queuedFlushWriter: ((data: string) => Promise<boolean>) | null = null;

  const snapshot = (): TerminalPendingInputSnapshot => ({
    holding,
    flushing: flushing || inFlight,
    pendingCount: entries.length,
    pendingBytes,
    droppedCount,
  });

  const notify = () => {
    options?.onChange?.(snapshot());
  };

  return {
    hold() {
      holdGeneration += 1;
      queuedFlushWriter = null;
      if (holding && !flushing) return;
      holding = true;
      // Preserve `inFlight` so an already outstanding write can never be overlapped by a second flush().
      flushing = false;
      notify();
    },

    enqueue(data) {
      if (data.length === 0) return false;
      const bytes = terminalUtf8ByteLength(data);
      if (entries.length >= maxEntries || pendingBytes + bytes > maxBytes) {
        droppedCount += 1;
        notify();
        return false;
      }
      entries.push({ data, bytes });
      pendingBytes += bytes;
      notify();
      return true;
    },

    async flush(write) {
      if (inFlight && activeDrainPromise !== null) {
        // Strict single-flight: wait for the outstanding write to settle before starting any subsequent write.
        holding = false;
        queuedFlushWriter = write;
        notify();
        const prior = await activeDrainPromise;
        if (prior.haltedOnAmbiguousFailure || holding || queuedFlushWriter !== write) {
          return { flushedCount: 0, haltedOnAmbiguousFailure: prior.haltedOnAmbiguousFailure };
        }
        queuedFlushWriter = null;
      }
      const runGeneration = ++holdGeneration;
      holding = false;
      if (entries.length === 0) {
        notify();
        return { flushedCount: 0, haltedOnAmbiguousFailure: false };
      }
      flushing = true;
      inFlight = true;
      notify();

      let drain: Promise<{
        readonly flushedCount: number;
        readonly haltedOnAmbiguousFailure: boolean;
      }> | null = null;
      drain = (async () => {
        let flushedCount = 0;
        let haltedOnAmbiguousFailure = false;
        try {
          while (entries.length > 0 && runGeneration === holdGeneration) {
            // Dequeue BEFORE sending: if the link breaks mid-write, delivery to the PTY is ambiguous
            // so this entry must never be re-sent automatically.
            const next = entries.shift()!;
            pendingBytes = Math.max(0, pendingBytes - next.bytes);
            notify();
            let ok = false;
            try {
              ok = await write(next.data);
            } catch {
              ok = false;
            }
            if (!ok) {
              haltedOnAmbiguousFailure = true;
              holding = true;
              flushing = false;
              queuedFlushWriter = null;
              notify();
              return { flushedCount, haltedOnAmbiguousFailure };
            }
            flushedCount += 1;
          }
          if (runGeneration === holdGeneration) {
            flushing = false;
            notify();
          }
          return { flushedCount, haltedOnAmbiguousFailure };
        } finally {
          inFlight = false;
          if (activeDrainPromise === drain) {
            activeDrainPromise = null;
          }
          if (flushing && runGeneration === holdGeneration) {
            flushing = false;
          }
          notify();
        }
      })();

      activeDrainPromise = drain;
      return drain;
    },

    release() {
      if (!holding && !flushing && queuedFlushWriter === null) return;
      holdGeneration += 1;
      queuedFlushWriter = null;
      holding = false;
      flushing = false;
      notify();
    },

    clear() {
      holdGeneration += 1;
      queuedFlushWriter = null;
      entries.length = 0;
      pendingBytes = 0;
      droppedCount = 0;
      holding = false;
      flushing = false;
      notify();
    },

    getSnapshot: snapshot,
  };
}

export function applyTerminalMetadataStreamEvent(
  current: ReadonlyArray<TerminalSummary>,
  event: TerminalMetadataStreamEvent,
): ReadonlyArray<TerminalSummary> {
  if (event.type === "snapshot") {
    return event.terminals;
  }
  if (event.type === "remove") {
    return current.filter(
      (terminal) =>
        terminal.threadId !== event.threadId || terminal.terminalId !== event.terminalId,
    );
  }
  const next = current.filter(
    (terminal) =>
      terminal.threadId !== event.terminal.threadId ||
      terminal.terminalId !== event.terminal.terminalId,
  );
  return [...next, event.terminal];
}

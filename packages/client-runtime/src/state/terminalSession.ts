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
  appendOutputBytes,
  clearOutput,
  EMPTY_TERMINAL_OUTPUT_STATE,
  resetOutput,
  resetOutputBytes,
  type TerminalOutputState,
} from "./terminalOutput.ts";

export {
  INITIAL_TERMINAL_OUTPUT_CURSOR,
  readTerminalOutputBytesUpdate,
  readTerminalOutputUpdate,
  terminalOutputReplay,
  terminalOutputText,
  type TerminalOutputBytesUpdate,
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

type OptionalRecord = Readonly<Record<string, unknown>>;
const asRecord = (source: unknown): OptionalRecord | null =>
  typeof source === "object" && source !== null ? (source as OptionalRecord) : null;

const PROGRAM_STATES = new Set(["idle", "working", "done", "blocked", "error"]);

function readOptionalProgramState(source: unknown): TerminalProgramState | undefined {
  const candidate = asRecord(asRecord(source)?.programState);
  return candidate !== null && typeof candidate.state === "string" && PROGRAM_STATES.has(candidate.state)
    ? (candidate as unknown as TerminalProgramState)
    : undefined;
}

const readOptionalBool = (source: unknown, key: string): boolean | undefined => {
  const value = asRecord(source)?.[key];
  return typeof value === "boolean" ? value : undefined;
};

const readOptionalNonNegInt = (source: unknown, key: string): number | undefined => {
  const value = asRecord(source)?.[key];
  return typeof value === "number" && Number.isFinite(value) && value >= 0 ? Math.floor(value) : undefined;
};

const readOptionalString = (source: unknown, key: string): string | undefined => {
  const value = asRecord(source)?.[key];
  return typeof value === "string" && value.length > 0 ? value : undefined;
};

function resolvePtyIdentity(current: TerminalBufferState, source: unknown) {
  const hostTerminalId = readOptionalString(source, "hostTerminalId") ?? current.hostTerminalId;
  const cursorEpoch = readOptionalNonNegInt(source, "cursorEpoch") ?? current.cursorEpoch;
  const ptyChanged =
    (current.hostTerminalId !== undefined &&
      hostTerminalId !== undefined &&
      current.hostTerminalId !== hostTerminalId) ||
    (current.cursorEpoch !== undefined &&
      cursorEpoch !== undefined &&
      current.cursorEpoch !== cursorEpoch);
  return { hostTerminalId, cursorEpoch, ptyChanged };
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
  return terminalBufferStateWithOutput(snapshot, output, current);
}

function terminalBufferStateFromSnapshotBytes(
  snapshot: Omit<TerminalSessionSnapshot, "history">,
  historyBytes: Uint8Array,
  maxBufferBytes: number,
  current: TerminalBufferState = EMPTY_TERMINAL_BUFFER_STATE,
): TerminalBufferState {
  const output = resetOutputBytes(current.output, historyBytes, maxBufferBytes);
  return terminalBufferStateWithOutput(snapshot, output, current);
}

function terminalBufferStateWithOutput(
  snapshot: Omit<TerminalSessionSnapshot, "history">,
  output: TerminalOutputState,
  current: TerminalBufferState,
): TerminalBufferState {
  const programState = readOptionalProgramState(snapshot);
  const leads = readOptionalBool(snapshot, "leads");
  const { hostTerminalId, cursorEpoch, ptyChanged } = resolvePtyIdentity(current, snapshot);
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
    ...(hostTerminalId !== undefined ? { hostTerminalId } : {}),
    ...(cursorEpoch !== undefined ? { cursorEpoch } : {}),
    byteCursor:
      readOptionalNonNegInt(snapshot, "byteOffset") ??
      readOptionalNonNegInt(snapshot, "after") ??
      output.retainedBytes,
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

export function applyTerminalSnapshotBytes(
  current: TerminalBufferState,
  snapshot: Omit<TerminalSessionSnapshot, "history">,
  historyBytes: Uint8Array,
  maxBufferBytes = DEFAULT_MAX_TERMINAL_BUFFER_BYTES,
): TerminalBufferState {
  if (current.version === 0) {
    return terminalBufferStateFromSnapshotBytes(snapshot, historyBytes, maxBufferBytes, current);
  }
  const reattached = {
    ...current,
    output: { ...current.output, generation: ++terminalAttachGeneration },
  };
  return {
    ...terminalBufferStateFromSnapshotBytes(snapshot, historyBytes, maxBufferBytes, reattached),
    lifecycleVersion: current.lifecycleVersion + 1,
  };
}

export function applyTerminalOutputBytes(
  current: TerminalBufferState,
  event: {
    readonly threadId: string;
    readonly terminalId: string;
    readonly bytes: Uint8Array;
    readonly hostTerminalId?: string | undefined;
    readonly cursorEpoch?: number | undefined;
    readonly byteOffset?: number | undefined;
    readonly after?: number | undefined;
  },
  maxBufferBytes = DEFAULT_MAX_TERMINAL_BUFFER_BYTES,
): TerminalBufferState {
  const { hostTerminalId, cursorEpoch, ptyChanged } = resolvePtyIdentity(current, event);
  return {
    ...current,
    output: appendOutputBytes(current.output, event.bytes, maxBufferBytes),
    status: current.status === "closed" ? "running" : current.status,
    error: null,
    version: current.version + 1,
    restartVersion: ptyChanged ? current.restartVersion + 1 : current.restartVersion,
    resumeConfirmedVersion: ptyChanged
      ? current.resumeConfirmedVersion
      : current.resumeConfirmedVersion + 1,
    ...(hostTerminalId !== undefined ? { hostTerminalId } : {}),
    ...(cursorEpoch !== undefined ? { cursorEpoch } : {}),
    byteCursor:
      readOptionalNonNegInt(event, "byteOffset") ??
      readOptionalNonNegInt(event, "after") ??
      current.byteCursor + event.bytes.byteLength,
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
      const { hostTerminalId, cursorEpoch, ptyChanged } = resolvePtyIdentity(current, event);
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
        ...(hostTerminalId !== undefined ? { hostTerminalId } : {}),
        ...(cursorEpoch !== undefined ? { cursorEpoch } : {}),
        byteCursor:
          readOptionalNonNegInt(event, "byteOffset") ??
          readOptionalNonNegInt(event, "after") ??
          current.byteCursor + terminalUtf8ByteLength(event.data),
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
      const nextProgramState =
        "programState" in event ? readOptionalProgramState(event) : current.programState;
      const nextLeads = readOptionalBool(event, "leads") ?? current.leads;
      const { hostTerminalId, cursorEpoch, ptyChanged } = resolvePtyIdentity(current, event);
      const resumed = readOptionalBool(event, "resumed");
      const nextRestartVersion = ptyChanged ? current.restartVersion + 1 : current.restartVersion;
      const nextResumeConfirmedVersion =
        resumed === true && !ptyChanged
          ? current.resumeConfirmedVersion + 1
          : current.resumeConfirmedVersion;
      if (
        grid === current.grid &&
        nextProgramState === current.programState &&
        nextLeads === current.leads &&
        hostTerminalId === current.hostTerminalId &&
        cursorEpoch === current.cursorEpoch &&
        nextRestartVersion === current.restartVersion &&
        nextResumeConfirmedVersion === current.resumeConfirmedVersion
      ) {
        return current;
      }
      return {
        ...current,
        grid,
        status: resumed === true && current.status === "closed" ? "running" : current.status,
        restartVersion: nextRestartVersion,
        resumeConfirmedVersion: nextResumeConfirmedVersion,
        ...(hostTerminalId !== undefined ? { hostTerminalId } : {}),
        ...(cursorEpoch !== undefined ? { cursorEpoch } : {}),
        ...(nextProgramState !== undefined ? { programState: nextProgramState } : { programState: undefined }),
        ...(nextLeads !== undefined ? { leads: nextLeads } : {}),
      };
    }
  }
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

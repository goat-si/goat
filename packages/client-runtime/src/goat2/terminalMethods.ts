import {
  TerminalCwdNotDirectoryError,
  TerminalCwdNotFoundError,
  TerminalRequestError,
  TerminalSessionLookupError,
  WS_METHODS,
  type TerminalAttachInput,
  type TerminalAttachStreamEvent,
  type TerminalClearInput,
  type TerminalCloseInput,
  type TerminalError,
  type TerminalMetadataStreamEvent,
  type TerminalObserveInput,
  type TerminalOpenInput,
  type TerminalResizeInput,
  type TerminalRestartInput,
  type TerminalSessionSnapshot,
  type TerminalSummary as V1TerminalSummary,
  type TerminalWriteInput,
} from "@goat2/contracts";
import type { TerminalSummary } from "@goat2/contracts-rs";
import * as Effect from "effect/Effect";
import * as Queue from "effect/Queue";
import * as Stream from "effect/Stream";
import { decodeRemoteMachineThreadId } from "./remoteThreadIdentity.ts";
import { getGoat2KnownThreadIds } from "./threadRegistry.ts";
import {
  Goat2CommandError,
  Goat2ResultUnknownError,
  Goat2SubscriptionError,
  Goat2WireClosedError,
  Goat2WireError,
  type makeGoat2Wire,
} from "./wire.ts";

type Wire = Effect.Success<ReturnType<typeof makeGoat2Wire>>;

const DEFAULT_COLS = 80;
const DEFAULT_ROWS = 24;
const MAX_TERMINAL_MAPPINGS_PER_ENV = 512;

// Persists (threadId, clientTerminalId) -> host-assigned terminalId per environmentId across reconnects.
const environmentTerminalRegistry = new Map<string, Map<string, string>>();
// Per-wire mirror so lookups stay consistent within an active connection.
const wireTerminalRegistry = new WeakMap<Wire, Map<string, string>>();
type TerminalMetadataListener = (event: TerminalMetadataStreamEvent) => void;
const wireTerminalMetadataListeners = new WeakMap<Wire, Set<TerminalMetadataListener>>();
const wireTerminalSummaries = new WeakMap<Wire, Map<string, V1TerminalSummary>>();

function terminalSummariesFor(wire: Wire): Map<string, V1TerminalSummary> {
  let map = wireTerminalSummaries.get(wire);
  if (!map) {
    map = new Map();
    wireTerminalSummaries.set(wire, map);
  }
  return map;
}

function addTerminalMetadataListener(wire: Wire, listener: TerminalMetadataListener): () => void {
  let set = wireTerminalMetadataListeners.get(wire);
  if (!set) {
    set = new Set();
    wireTerminalMetadataListeners.set(wire, set);
  }
  set.add(listener);
  return () => {
    wireTerminalMetadataListeners.get(wire)?.delete(listener);
  };
}

function publishTerminalMetadata(wire: Wire, event: TerminalMetadataStreamEvent): void {
  const summaries = terminalSummariesFor(wire);
  if (event.type === "upsert") {
    summaries.set(keyOf(event.terminal.threadId, event.terminal.terminalId), event.terminal);
  } else if (event.type === "remove") {
    summaries.delete(keyOf(event.threadId, event.terminalId));
  }
  const listeners = wireTerminalMetadataListeners.get(wire);
  if (!listeners || listeners.size === 0) return;
  for (const listener of [...listeners]) {
    listener(event);
  }
}

function toV1TerminalSummary(
  summary: TerminalSummary,
  clientTerminalId: string,
  worktreePath?: string | null,
): V1TerminalSummary {
  const extra = summary as TerminalSummary & {
    readonly programState?: unknown;
    readonly needsYou?: unknown;
  };
  return {
    threadId: summary.threadId,
    terminalId: clientTerminalId,
    cwd: summary.cwd,
    worktreePath: worktreePath ?? null,
    status: summary.live ? "running" : "exited",
    pid: null,
    exitCode: null,
    exitSignal: null,
    hasRunningSubprocess: summary.live,
    label: summary.title.slice(0, 128),
    updatedAt: new Date().toISOString(),
    ...(extra.programState !== undefined ? { programState: extra.programState } : {}),
    ...(typeof extra.needsYou === "boolean" ? { needsYou: extra.needsYou } : {}),
  } as V1TerminalSummary;
}

function envRegistryFor(environmentId: string): Map<string, string> {
  let map = environmentTerminalRegistry.get(environmentId);
  if (!map) {
    map = new Map();
    environmentTerminalRegistry.set(environmentId, map);
  }
  return map;
}

function wireRegistryFor(wire: Wire): Map<string, string> {
  let map = wireTerminalRegistry.get(wire);
  if (!map) {
    map = new Map();
    wireTerminalRegistry.set(wire, map);
  }
  return map;
}

const keyOf = (threadId: string, clientTerminalId: string) => `${threadId}\0${clientTerminalId}`;

function setBounded(map: Map<string, string>, key: string, value: string): void {
  if (map.has(key)) {
    map.delete(key);
  } else if (map.size >= MAX_TERMINAL_MAPPINGS_PER_ENV) {
    const oldest = map.keys().next().value;
    if (oldest !== undefined) map.delete(oldest);
  }
  map.set(key, value);
}

function rememberTerminalId(
  wire: Wire,
  environmentId: string,
  threadId: string,
  clientTerminalId: string,
  hostTerminalId: string,
) {
  const key = keyOf(threadId, clientTerminalId);
  setBounded(envRegistryFor(environmentId), key, hostTerminalId);
  wireRegistryFor(wire).set(key, hostTerminalId);
}

function forgetTerminalId(
  wire: Wire,
  environmentId: string,
  threadId: string,
  clientTerminalId: string,
) {
  const key = keyOf(threadId, clientTerminalId);
  environmentTerminalRegistry.get(environmentId)?.delete(key);
  wireTerminalRegistry.get(wire)?.delete(key);
}

function forgetThreadTerminalIds(wire: Wire, environmentId: string, threadId: string) {
  const prefix = `${threadId}\0`;
  for (const map of [environmentTerminalRegistry.get(environmentId), wireTerminalRegistry.get(wire)]) {
    if (!map) continue;
    for (const key of map.keys()) {
      if (key.startsWith(prefix)) map.delete(key);
    }
  }
}

function lookupHostTerminalId(
  wire: Wire,
  environmentId: string,
  threadId: string,
  clientTerminalId: string,
): string | undefined {
  const key = keyOf(threadId, clientTerminalId);
  const hostId = envRegistryFor(environmentId).get(key) ?? wireRegistryFor(wire).get(key);
  if (hostId !== undefined) {
    wireRegistryFor(wire).set(key, hostId);
  }
  return hostId;
}

function resolveHostTerminalId(
  wire: Wire,
  environmentId: string,
  threadId: string,
  clientTerminalId: string,
): string {
  return lookupHostTerminalId(wire, environmentId, threadId, clientTerminalId) ?? clientTerminalId;
}

function hostIdsClaimedByOtherTabs(
  wire: Wire,
  environmentId: string,
  threadId: string,
  clientTerminalId: string,
): ReadonlySet<string> {
  const prefix = `${threadId}\0`;
  const selfKey = keyOf(threadId, clientTerminalId);
  const claimed = new Set<string>();
  for (const map of [environmentTerminalRegistry.get(environmentId), wireTerminalRegistry.get(wire)]) {
    if (!map) continue;
    for (const [key, hostId] of map.entries()) {
      if (key.startsWith(prefix) && key !== selfKey) {
        claimed.add(hostId);
      }
    }
  }
  return claimed;
}

function mapTerminalError(
  error: unknown,
  context: { readonly threadId: string; readonly terminalId?: string; readonly cwd?: string },
): TerminalError {
  if (error instanceof Goat2CommandError) {
    if (error.reason === "cwd_not_found" || error.reason === "folder_not_found") {
      return new TerminalCwdNotFoundError({ cwd: context.cwd ?? "" });
    }
    if (error.reason === "cwd_not_directory" || error.reason === "not_a_directory") {
      return new TerminalCwdNotDirectoryError({ cwd: context.cwd ?? "" });
    }
    if (error.code === "not_found" && context.terminalId) {
      return new TerminalSessionLookupError({
        threadId: context.threadId,
        terminalId: context.terminalId,
      });
    }
    return new TerminalRequestError({ message: error.message || error.reason || "Terminal command failed" });
  }
  if (error instanceof Goat2SubscriptionError) {
    if (error.code === "not_found" && context.terminalId) {
      return new TerminalSessionLookupError({
        threadId: context.threadId,
        terminalId: context.terminalId,
      });
    }
    return new TerminalRequestError({ message: error.message || "Terminal subscription failed" });
  }
  if (error instanceof Goat2WireClosedError || error instanceof Goat2ResultUnknownError) {
    return new TerminalRequestError({ message: error.reason || "GOAT 2 terminal connection closed" });
  }
  if (error instanceof Goat2WireError) {
    return new TerminalRequestError({ message: error.message || "GOAT 2 terminal wire error" });
  }
  if (error instanceof Error && error.message.trim().length > 0) {
    return new TerminalRequestError({ message: error.message.trim() });
  }
  return new TerminalRequestError({ message: "Terminal operation failed" });
}

const MAX_RETAINED_TERMINAL_CURSORS = 256;
const environmentTerminalCursors = new Map<string, { readonly epoch: number; readonly position: number }>();

function terminalCursorKey(environmentId: string, threadId: string, hostTerminalId: string): string {
  return `${environmentId}\0${threadId}\0${hostTerminalId}`;
}

function rememberTerminalCursor(
  environmentId: string,
  threadId: string,
  hostTerminalId: string,
  cursor: { readonly epoch: number; readonly position: number },
): void {
  const key = terminalCursorKey(environmentId, threadId, hostTerminalId);
  environmentTerminalCursors.delete(key);
  environmentTerminalCursors.set(key, cursor);
  while (environmentTerminalCursors.size > MAX_RETAINED_TERMINAL_CURSORS) {
    const oldest = environmentTerminalCursors.keys().next();
    if (oldest.done === true) break;
    environmentTerminalCursors.delete(oldest.value);
  }
}

function readTerminalCursor(
  environmentId: string,
  threadId: string,
  hostTerminalId: string,
): { readonly epoch: number; readonly position: number } | undefined {
  return environmentTerminalCursors.get(terminalCursorKey(environmentId, threadId, hostTerminalId));
}

function forgetTerminalCursor(
  environmentId: string,
  threadId: string,
  hostTerminalId: string,
): void {
  environmentTerminalCursors.delete(terminalCursorKey(environmentId, threadId, hostTerminalId));
}

function toSnapshot(
  summary: TerminalSummary,
  clientTerminalId: string,
  worktreePath?: string | null,
): TerminalSessionSnapshot {
  const extra = summary as TerminalSummary & {
    readonly programState?: unknown;
    readonly leads?: unknown;
  };
  return {
    threadId: summary.threadId,
    terminalId: clientTerminalId,
    cwd: summary.cwd,
    worktreePath: worktreePath ?? null,
    status: summary.live ? "running" : "exited",
    pid: null,
    history: "",
    exitCode: null,
    exitSignal: null,
    label: summary.title.slice(0, 128),
    updatedAt: new Date().toISOString(),
    cols: summary.cols,
    rows: summary.rows,
    hostTerminalId: summary.terminalId,
    ...(extra.programState !== undefined ? { programState: extra.programState } : {}),
    ...(typeof extra.leads === "boolean" ? { leads: extra.leads } : {}),
  } as TerminalSessionSnapshot;
}

export function openGoat2Terminal(
  wire: Wire,
  input: TerminalOpenInput,
): Effect.Effect<TerminalSessionSnapshot, TerminalError> {
  const cols = input.cols ?? DEFAULT_COLS;
  const rows = input.rows ?? DEFAULT_ROWS;
  return Effect.gen(function* () {
    const { environmentId } = yield* wire.hello;
    const value = yield* wire.command({
      type: "terminal_open",
      threadId: input.threadId,
      cwd: input.cwd,
      cols,
      rows,
    });
    const terminal = value?.terminal;
    if (!terminal) {
      return yield* Effect.fail(
        new TerminalRequestError({ message: "Host did not return a terminal summary" }),
      );
    }
    forgetTerminalCursor(environmentId, input.threadId, terminal.terminalId);
    rememberTerminalId(wire, environmentId, input.threadId, input.terminalId, terminal.terminalId);
    publishTerminalMetadata(wire, {
      type: "upsert",
      terminal: toV1TerminalSummary({ ...terminal, threadId: input.threadId }, input.terminalId, input.worktreePath),
    });
    return toSnapshot({ ...terminal, threadId: input.threadId }, input.terminalId, input.worktreePath);
  }).pipe(
    Effect.mapError((error) =>
      error instanceof TerminalRequestError
        ? error
        : mapTerminalError(error, {
            threadId: input.threadId,
            terminalId: input.terminalId,
            cwd: input.cwd,
          }),
    ),
  );
}

function subscribeTerminalStream(
  wire: Wire,
  input: {
    readonly environmentId: string;
    readonly threadId: string;
    readonly clientTerminalId: string;
    readonly hostTerminalId: string;
    readonly snapshot: TerminalSessionSnapshot;
    readonly cols: number;
    readonly rows: number;
    readonly resume?: boolean | undefined;
  },
): Stream.Stream<TerminalAttachStreamEvent, TerminalError> {
  // A replay keeps the shared grid the host last reported; the attach-time grid may be stale.
  let grid = { cols: input.snapshot.cols, rows: input.snapshot.rows };
  // A replay never revives a terminal: output does not turn an exited session running either.
  let status = input.snapshot.status;
  let lastProgramState = (input.snapshot as { readonly programState?: unknown }).programState;
  const resumeAfter =
    input.resume === true
      ? readTerminalCursor(input.environmentId, input.threadId, input.hostTerminalId)
      : undefined;
  const liveStream = wire
    .subscribe({
      type: "subscribe_terminal",
      ...(decodeRemoteMachineThreadId(input.threadId) ? { threadId: input.threadId } : {}),
      terminalId: input.hostTerminalId,
      ...(resumeAfter !== undefined ? { after: resumeAfter } : {}),
      cols: input.cols,
      rows: input.rows,
      // The host then says the shared grid (others' resizes too); an older host ignores this.
      resizeNotifications: true,
    })
    .pipe(
      Stream.flatMap((frame) => {
        if (frame.type === "terminal_output") {
          rememberTerminalCursor(
            input.environmentId,
            input.threadId,
            input.hostTerminalId,
            frame.cursor,
          );
          // An empty reset is a clear (the host's terminal_clear): erase in place, keeping the modes
          // the program negotiated and sending it no resize, as v1 publishes `cleared`.
          if (frame.reset && frame.data.length === 0) {
            return Stream.succeed<TerminalAttachStreamEvent>({
              type: "cleared",
              threadId: input.threadId,
              terminalId: input.clientTerminalId,
              sequence: frame.cursor.position,
            });
          }
          // A reset with data replays the terminal from the start of a new attach, and gap follows
          // bytes this reader lost: either way a renderer must start over from this data, as the web
          // drawer does (seam/state/terminal.ts). A later snapshot makes the output state report a
          // reset, so native views reset their emulator instead of appending a replay onto stale modes.
          if (frame.reset || (frame.gap === true && frame.data.length > 0)) {
            return Stream.succeed<TerminalAttachStreamEvent>({
              type: "snapshot",
              snapshot: {
                ...input.snapshot,
                ...grid,
                status,
                history: frame.data,
                updatedAt: new Date().toISOString(),
                hostTerminalId: input.hostTerminalId,
                byteOffset: frame.cursor.position,
                cursorEpoch: frame.cursor.epoch,
                ...(lastProgramState !== undefined ? { programState: lastProgramState } : {}),
              } as TerminalSessionSnapshot,
            });
          }
          if (frame.data.length === 0) return Stream.empty;
          return Stream.succeed<TerminalAttachStreamEvent>({
            type: "output",
            threadId: input.threadId,
            terminalId: input.clientTerminalId,
            data: frame.data,
            sequence: frame.cursor.position,
            byteOffset: frame.cursor.position,
            cursorEpoch: frame.cursor.epoch,
            hostTerminalId: input.hostTerminalId,
          } as TerminalAttachStreamEvent);
        }
        if (frame.type === "terminal_exited") {
          status = "exited";
          forgetTerminalCursor(input.environmentId, input.threadId, input.hostTerminalId);
          return Stream.succeed<TerminalAttachStreamEvent>({
            type: "exited",
            threadId: input.threadId,
            terminalId: input.clientTerminalId,
            exitCode: frame.exitCode ?? null,
            exitSignal: frame.signal ?? null,
          });
        }
        if (frame.type === "terminal_status") {
          const statusFrame = frame as typeof frame & { readonly programState?: unknown };
          lastProgramState = statusFrame.programState;
          if (frame.status === "exited") {
            status = "exited";
            forgetTerminalCursor(input.environmentId, input.threadId, input.hostTerminalId);
            return Stream.succeed<TerminalAttachStreamEvent>({
              type: "exited",
              threadId: input.threadId,
              terminalId: input.clientTerminalId,
              exitCode: frame.exitCode ?? null,
              exitSignal: frame.signal ?? null,
            });
          }
          if (frame.status === "error") {
            status = "error";
            return Stream.succeed<TerminalAttachStreamEvent>({
              type: "error",
              threadId: input.threadId,
              terminalId: input.clientTerminalId,
              message: "terminal status error",
            });
          }
          status = frame.status === "starting" ? "starting" : "running";
          return Stream.succeed<TerminalAttachStreamEvent>({
            type: "activity",
            threadId: input.threadId,
            terminalId: input.clientTerminalId,
            hasRunningSubprocess: status === "running",
            label: input.snapshot.label,
            programState: statusFrame.programState,
          } as TerminalAttachStreamEvent);
        }
        if (frame.type === "terminal_resume") {
          if (frame.resumed) {
            status = "running";
            rememberTerminalCursor(
              input.environmentId,
              input.threadId,
              input.hostTerminalId,
              frame.cursor,
            );
          }
          return Stream.succeed<TerminalAttachStreamEvent>({
            type: "activity",
            threadId: input.threadId,
            terminalId: input.clientTerminalId,
            hasRunningSubprocess: status === "running",
            label: input.snapshot.label,
            resumed: frame.resumed,
            hostTerminalId: input.hostTerminalId,
            cursorEpoch: frame.cursor.epoch,
          } as TerminalAttachStreamEvent);
        }
        if (frame.type === "terminal_resized") {
          const resizeFrame = frame as typeof frame & { readonly leads?: unknown };
          grid = { cols: frame.cols, rows: frame.rows };
          // v1 carries shared PTY grid changes on `activity` (contracts terminal.ts TerminalActivityEvent).
          return Stream.succeed<TerminalAttachStreamEvent>({
            type: "activity",
            threadId: input.threadId,
            terminalId: input.clientTerminalId,
            hasRunningSubprocess: true,
            label: "",
            cols: frame.cols,
            rows: frame.rows,
            ...(typeof resizeFrame.leads === "boolean" ? { leads: resizeFrame.leads } : {}),
          } as TerminalAttachStreamEvent);
        }
        return Stream.empty;
      }),
      Stream.mapError((error) =>
        mapTerminalError(error, { threadId: input.threadId, terminalId: input.clientTerminalId }),
      ),
    );
  // When resuming with a saved byte cursor, do NOT emit an empty snapshot upfront (that would wipe
  // already-buffered output). The host either confirms with `terminal_resume` + delta output or
  // sends `terminal_output { reset: true }` if a full replay is needed.
  if (resumeAfter !== undefined) {
    return Stream.concat(
      Stream.succeed<TerminalAttachStreamEvent>({
        type: "activity",
        threadId: input.threadId,
        terminalId: input.clientTerminalId,
        hasRunningSubprocess: status === "running",
        label: input.snapshot.label,
        ...(grid.cols !== undefined && grid.rows !== undefined
          ? { cols: grid.cols, rows: grid.rows }
          : {}),
        hostTerminalId: input.hostTerminalId,
        ...(lastProgramState !== undefined ? { programState: lastProgramState } : {}),
      } as TerminalAttachStreamEvent),
      liveStream,
    );
  }
  return Stream.concat(
    Stream.succeed<TerminalAttachStreamEvent>({ type: "snapshot", snapshot: input.snapshot }),
    liveStream,
  );
}

export function attachGoat2Terminal(
  wire: Wire,
  input: TerminalAttachInput,
): Stream.Stream<TerminalAttachStreamEvent, TerminalError> {
  const cols = input.cols ?? DEFAULT_COLS;
  const rows = input.rows ?? DEFAULT_ROWS;
  return Stream.unwrap(
    Effect.gen(function* () {
      const { environmentId } = yield* wire.hello;
      const existingHostId = lookupHostTerminalId(wire, environmentId, input.threadId, input.terminalId);
      const listed = yield* wire.command({ type: "terminal_list", threadId: input.threadId });
      const terminals = listed?.terminals ?? [];
      let summary: TerminalSummary | undefined =
        existingHostId !== undefined
          ? terminals.find((t) => t.terminalId === existingHostId)
          : terminals.find((t) => t.terminalId === input.terminalId);

      if (!summary && input.resume === true) {
        const claimedByOtherTabs = hostIdsClaimedByOtherTabs(
          wire,
          environmentId,
          input.threadId,
          input.terminalId,
        );
        const unclaimed = terminals.filter((t) => !claimedByOtherTabs.has(t.terminalId));
        summary = unclaimed.find((t) => t.live) ?? unclaimed[0];
      }

      if (summary && !summary.live && input.restartIfNotRunning === true) {
        const restarted = yield* wire.command({
          type: "terminal_restart",
          ...(decodeRemoteMachineThreadId(input.threadId) ? { threadId: input.threadId } : {}),
          terminalId: summary.terminalId,
          cols,
          rows,
        });
        summary = restarted?.terminal ?? summary;
      }

      if (!summary) {
        const opened = yield* wire.command({
          type: "terminal_open",
          threadId: input.threadId,
          ...(input.cwd !== undefined ? { cwd: input.cwd } : {}),
          cols,
          rows,
        });
        summary = opened?.terminal;
      }

      if (!summary) {
        return yield* Effect.fail(
          new TerminalRequestError({ message: "Host did not return a terminal for attach" }),
        );
      }

      rememberTerminalId(wire, environmentId, input.threadId, input.terminalId, summary.terminalId);
      publishTerminalMetadata(wire, {
        type: "upsert",
        terminal: toV1TerminalSummary({ ...summary, threadId: input.threadId }, input.terminalId, input.worktreePath),
      });
      return subscribeTerminalStream(wire, {
        environmentId,
        threadId: input.threadId,
        clientTerminalId: input.terminalId,
        hostTerminalId: summary.terminalId,
        snapshot: toSnapshot({ ...summary, threadId: input.threadId }, input.terminalId, input.worktreePath),
        cols,
        rows,
        resume: input.resume,
      });
    }).pipe(
      Effect.mapError((error) =>
        error instanceof TerminalRequestError
          ? error
          : mapTerminalError(error, {
              threadId: input.threadId,
              terminalId: input.terminalId,
              ...(input.cwd !== undefined ? { cwd: input.cwd } : {}),
            }),
      ),
    ),
  );
}

export function observeGoat2Terminal(
  wire: Wire,
  input: TerminalObserveInput,
): Stream.Stream<TerminalAttachStreamEvent, TerminalError> {
  return Stream.unwrap(
    Effect.gen(function* () {
      const { environmentId } = yield* wire.hello;
      const hostId = resolveHostTerminalId(wire, environmentId, input.threadId, input.terminalId);
      const listed = yield* wire.command({ type: "terminal_list", threadId: input.threadId });
      const summary = (listed?.terminals ?? []).find((t) => t.terminalId === hostId);
      if (!summary) {
        return yield* Effect.fail(
          new TerminalSessionLookupError({ threadId: input.threadId, terminalId: input.terminalId }),
        );
      }
      rememberTerminalId(wire, environmentId, input.threadId, input.terminalId, summary.terminalId);
      publishTerminalMetadata(wire, {
        type: "upsert",
        terminal: toV1TerminalSummary({ ...summary, threadId: input.threadId }, input.terminalId),
      });
      return subscribeTerminalStream(wire, {
        environmentId,
        threadId: input.threadId,
        clientTerminalId: input.terminalId,
        hostTerminalId: summary.terminalId,
        snapshot: toSnapshot({ ...summary, threadId: input.threadId }, input.terminalId),
        cols: summary.cols,
        rows: summary.rows,
      });
    }).pipe(
      Effect.mapError((error) =>
        error instanceof TerminalSessionLookupError
          ? error
          : mapTerminalError(error, { threadId: input.threadId, terminalId: input.terminalId }),
      ),
    ),
  );
}

export function writeGoat2Terminal(
  wire: Wire,
  input: TerminalWriteInput,
): Effect.Effect<void, TerminalError> {
  return Effect.gen(function* () {
    const { environmentId } = yield* wire.hello;
    const hostId = resolveHostTerminalId(wire, environmentId, input.threadId, input.terminalId);
    yield* wire.send({ type: "terminal_input", terminalId: hostId, data: input.data, ...(decodeRemoteMachineThreadId(input.threadId) ? { threadId: input.threadId } : {}) });
  }).pipe(
    Effect.mapError((error) =>
      mapTerminalError(error, { threadId: input.threadId, terminalId: input.terminalId }),
    ),
  );
}

export function resizeGoat2Terminal(
  wire: Wire,
  input: TerminalResizeInput,
): Effect.Effect<void, TerminalError> {
  return Effect.gen(function* () {
    const { environmentId } = yield* wire.hello;
    const hostId = resolveHostTerminalId(wire, environmentId, input.threadId, input.terminalId);
    yield* wire.send({ type: "terminal_resize", terminalId: hostId, cols: input.cols, rows: input.rows, ...(decodeRemoteMachineThreadId(input.threadId) ? { threadId: input.threadId } : {}) });
  }).pipe(
    Effect.mapError((error) =>
      mapTerminalError(error, { threadId: input.threadId, terminalId: input.terminalId }),
    ),
  );
}

export function clearGoat2Terminal(
  wire: Wire,
  input: TerminalClearInput,
): Effect.Effect<void, TerminalError> {
  return Effect.gen(function* () {
    const { environmentId } = yield* wire.hello;
    const hostId = resolveHostTerminalId(wire, environmentId, input.threadId, input.terminalId);
    yield* wire.command({ type: "terminal_clear", terminalId: hostId, ...(decodeRemoteMachineThreadId(input.threadId) ? { threadId: input.threadId } : {}) });
  }).pipe(
    Effect.mapError((error) =>
      mapTerminalError(error, { threadId: input.threadId, terminalId: input.terminalId }),
    ),
  );
}

export function restartGoat2Terminal(
  wire: Wire,
  input: TerminalRestartInput,
): Effect.Effect<TerminalSessionSnapshot, TerminalError> {
  return Effect.gen(function* () {
    const { environmentId } = yield* wire.hello;
    const hostId = resolveHostTerminalId(wire, environmentId, input.threadId, input.terminalId);
    const value = yield* wire.command({
      type: "terminal_restart",
      ...(decodeRemoteMachineThreadId(input.threadId) ? { threadId: input.threadId } : {}),
      terminalId: hostId,
      cols: input.cols,
      rows: input.rows,
    });
    const terminal = value?.terminal;
    if (!terminal) {
      return yield* Effect.fail(
        new TerminalRequestError({ message: "Host did not return a restarted terminal summary" }),
      );
    }
    forgetTerminalCursor(environmentId, input.threadId, hostId);
    forgetTerminalCursor(environmentId, input.threadId, terminal.terminalId);
    rememberTerminalId(wire, environmentId, input.threadId, input.terminalId, terminal.terminalId);
    publishTerminalMetadata(wire, {
      type: "upsert",
      terminal: toV1TerminalSummary({ ...terminal, threadId: input.threadId }, input.terminalId, input.worktreePath),
    });
    return toSnapshot({ ...terminal, threadId: input.threadId }, input.terminalId, input.worktreePath);
  }).pipe(
    Effect.mapError((error) =>
      error instanceof TerminalRequestError
        ? error
        : mapTerminalError(error, {
            threadId: input.threadId,
            terminalId: input.terminalId,
            cwd: input.cwd,
          }),
    ),
  );
}

export function closeGoat2Terminal(
  wire: Wire,
  input: TerminalCloseInput,
): Effect.Effect<void, TerminalError> {
  if (input.terminalId !== undefined) {
    const clientTerminalId = input.terminalId;
    return Effect.gen(function* () {
      const { environmentId } = yield* wire.hello;
      const hostId = resolveHostTerminalId(wire, environmentId, input.threadId, clientTerminalId);
      yield* wire.command({ type: "terminal_close", terminalId: hostId, ...(decodeRemoteMachineThreadId(input.threadId) ? { threadId: input.threadId } : {}) });
      forgetTerminalCursor(environmentId, input.threadId, hostId);
      forgetTerminalId(wire, environmentId, input.threadId, clientTerminalId);
      publishTerminalMetadata(wire, {
        type: "remove",
        threadId: input.threadId,
        terminalId: clientTerminalId,
      });
    }).pipe(
      Effect.mapError((error) =>
        mapTerminalError(error, { threadId: input.threadId, terminalId: clientTerminalId }),
      ),
    );
  }
  return Effect.gen(function* () {
    const { environmentId } = yield* wire.hello;
    const listed = yield* wire.command({ type: "terminal_list", threadId: input.threadId });
    for (const terminal of listed?.terminals ?? []) {
      yield* wire.command({ type: "terminal_close", terminalId: terminal.terminalId, ...(decodeRemoteMachineThreadId(input.threadId) ? { threadId: input.threadId } : {}) });
      publishTerminalMetadata(wire, {
        type: "remove",
        threadId: input.threadId,
        terminalId: terminal.terminalId,
      });
    }
    forgetThreadTerminalIds(wire, environmentId, input.threadId);
  }).pipe(Effect.mapError((error) => mapTerminalError(error, { threadId: input.threadId })));
}

export function subscribeGoat2TerminalMetadata(
  wire: Wire,
): Stream.Stream<TerminalMetadataStreamEvent, never> {
  return Stream.callback<TerminalMetadataStreamEvent, never>(
    (queue) =>
      Effect.gen(function* () {
        const summaries = terminalSummariesFor(wire);
        const threadIds = getGoat2KnownThreadIds(wire);
        for (const threadId of threadIds) {
          const listed = yield* wire
            .command({ type: "terminal_list", threadId })
            .pipe(Effect.catch(() => Effect.succeed(undefined)));
          for (const terminal of listed?.terminals ?? []) {
            const summary = toV1TerminalSummary({ ...terminal, threadId }, terminal.terminalId);
            summaries.set(keyOf(summary.threadId, summary.terminalId), summary);
          }
        }
        Queue.offerUnsafe(queue, { type: "snapshot", terminals: [...summaries.values()] });
        const unregister = yield* Effect.acquireRelease(
          Effect.sync(() =>
            addTerminalMetadataListener(wire, (event) => {
              Queue.offerUnsafe(queue, event);
            }),
          ),
          (release) => Effect.sync(release),
        );
        yield* Effect.forkScoped(
          wire.closed.pipe(
            Effect.catch(() =>
              Effect.sync(() => {
                unregister();
                Queue.endUnsafe(queue);
              }),
            ),
          ),
        );
      }),
    { bufferSize: Infinity },
  );
}

export const registerGoat2TerminalMethods = () => ({
  [WS_METHODS.terminalOpen]: (wire: Wire, input: unknown) =>
    openGoat2Terminal(wire, input as TerminalOpenInput),
  [WS_METHODS.terminalAttach]: (wire: Wire, input: unknown) =>
    attachGoat2Terminal(wire, input as TerminalAttachInput),
  [WS_METHODS.terminalObserve]: (wire: Wire, input: unknown) =>
    observeGoat2Terminal(wire, input as TerminalObserveInput),
  [WS_METHODS.terminalWrite]: (wire: Wire, input: unknown) =>
    writeGoat2Terminal(wire, input as TerminalWriteInput),
  [WS_METHODS.terminalResize]: (wire: Wire, input: unknown) =>
    resizeGoat2Terminal(wire, input as TerminalResizeInput),
  [WS_METHODS.terminalClear]: (wire: Wire, input: unknown) =>
    clearGoat2Terminal(wire, input as TerminalClearInput),
  [WS_METHODS.terminalRestart]: (wire: Wire, input: unknown) =>
    restartGoat2Terminal(wire, input as TerminalRestartInput),
  [WS_METHODS.terminalClose]: (wire: Wire, input: unknown) =>
    closeGoat2Terminal(wire, input as TerminalCloseInput),
  [WS_METHODS.subscribeTerminalMetadata]: (wire: Wire) => subscribeGoat2TerminalMetadata(wire),
});

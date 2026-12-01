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
  type TerminalObserveInput,
  type TerminalOpenInput,
  type TerminalResizeInput,
  type TerminalRestartInput,
  type TerminalSessionSnapshot,
  type TerminalWriteInput,
} from "@goat/contracts";
import type { TerminalSummary } from "@goat2/contracts-rs";
import * as Effect from "effect/Effect";
import * as Stream from "effect/Stream";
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

function toSnapshot(
  summary: TerminalSummary,
  clientTerminalId: string,
  worktreePath?: string | null,
): TerminalSessionSnapshot {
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
  };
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
    rememberTerminalId(wire, environmentId, input.threadId, input.terminalId, terminal.terminalId);
    return toSnapshot(terminal, input.terminalId, input.worktreePath);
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
    readonly threadId: string;
    readonly clientTerminalId: string;
    readonly hostTerminalId: string;
    readonly snapshot: TerminalSessionSnapshot;
    readonly cols: number;
    readonly rows: number;
  },
): Stream.Stream<TerminalAttachStreamEvent, TerminalError> {
  const liveStream = wire
    .subscribe({
      type: "subscribe_terminal",
      terminalId: input.hostTerminalId,
      cols: input.cols,
      rows: input.rows,
    })
    .pipe(
      Stream.flatMap((frame) => {
        if (frame.type === "terminal_output") {
          const events: Array<TerminalAttachStreamEvent> = [];
          if (frame.reset) {
            events.push({
              type: "cleared",
              threadId: input.threadId,
              terminalId: input.clientTerminalId,
              sequence: frame.cursor.position,
            });
          }
          if (frame.data.length > 0) {
            events.push({
              type: "output",
              threadId: input.threadId,
              terminalId: input.clientTerminalId,
              data: frame.data,
              sequence: frame.cursor.position,
            });
          }
          return Stream.fromIterable(events);
        }
        if (frame.type === "terminal_exited") {
          return Stream.succeed<TerminalAttachStreamEvent>({
            type: "exited",
            threadId: input.threadId,
            terminalId: input.clientTerminalId,
            exitCode: frame.exitCode ?? null,
            exitSignal: frame.signal ?? null,
          });
        }
        return Stream.empty;
      }),
      Stream.mapError((error) =>
        mapTerminalError(error, { threadId: input.threadId, terminalId: input.clientTerminalId }),
      ),
    );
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
      return subscribeTerminalStream(wire, {
        threadId: input.threadId,
        clientTerminalId: input.terminalId,
        hostTerminalId: summary.terminalId,
        snapshot: toSnapshot(summary, input.terminalId, input.worktreePath),
        cols,
        rows,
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
      return subscribeTerminalStream(wire, {
        threadId: input.threadId,
        clientTerminalId: input.terminalId,
        hostTerminalId: summary.terminalId,
        snapshot: toSnapshot(summary, input.terminalId),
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
    yield* wire.send({ type: "terminal_input", terminalId: hostId, data: input.data });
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
    yield* wire.send({ type: "terminal_resize", terminalId: hostId, cols: input.cols, rows: input.rows });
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
    yield* wire.command({ type: "terminal_clear", terminalId: hostId });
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
    rememberTerminalId(wire, environmentId, input.threadId, input.terminalId, terminal.terminalId);
    return toSnapshot(terminal, input.terminalId, input.worktreePath);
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
      yield* wire.command({ type: "terminal_close", terminalId: hostId });
      forgetTerminalId(wire, environmentId, input.threadId, clientTerminalId);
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
      yield* wire.command({ type: "terminal_close", terminalId: terminal.terminalId });
    }
    forgetThreadTerminalIds(wire, environmentId, input.threadId);
  }).pipe(Effect.mapError((error) => mapTerminalError(error, { threadId: input.threadId })));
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
});

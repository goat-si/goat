// GOAT 2 transport for the lifted v1 terminal atoms. Host cursors stay in HostClient.
// The terminal output buffer tracks render cursors in UTF-8 bytes so binary PTY chunks
// stream end-to-end without double UTF-8 encoding.
import { createStreamingUtf8Decoder } from "@goat2/client";
import type {
  EnvironmentId, TerminalAttachInput, TerminalResizeInput, TerminalSummary, TerminalWriteInput,
} from "@goat2/contracts";
import type { AtomCommand } from "~/lib/atomCommands.ts";
import {
  applyTerminalAttachStreamEvent,
  applyTerminalOutputBytes,
  applyTerminalSnapshotBytes,
  nextTerminalAttachSeedState,
  type TerminalBufferState,
} from "@goat2/client/runtime/state/terminalSession";
import * as Cause from "effect/Cause";
import { AsyncResult, Atom } from "effect/reactivity";
import type { HostClient } from "../host/client.ts";
import type { CommandResult, TerminalSummary as HostTerminalSummary } from "../host/wire.ts";
import { GOAT2_ENVIRONMENT_ID } from "../environment";
import { appAtomRegistry } from "../rpc/atomRegistry";
import { orderTerminalInput } from "./terminalInputOrder";
import { terminalRuntime } from "../terminal/terminalRuntime";
import "../i18n/groups/surfaceView.ts";
import { webT } from "../i18n/index.ts";

export const initialTerminalGrid = { cols: 120, rows: 30 };

type Grid = typeof initialTerminalGrid;
type BufferListener = { publish: () => void; resize: (grid: Grid) => void };
type BufferResult = AsyncResult.AsyncResult<TerminalBufferState, Error>;
type Target<I> = { environmentId: EnvironmentId; input: I };

const hostAtom = Atom.make<HostClient | null>(null).pipe(Atom.keepAlive);
const metadata = Atom.make<AsyncResult.AsyncResult<ReadonlyArray<TerminalSummary>>>(AsyncResult.initial(true)).pipe(Atom.keepAlive);
// P3-T panel move: who shows which of a thread's terminals. The drawer and each right-panel terminal tab are owners; a
// terminal publishes only while an owner shows it, so the hidden place never paints (one session drawn in one place).
const visibleByThread = new Map<string, Map<string, ReadonlySet<string> | "all">>();
const listenersByThread = new Map<string, Map<string, BufferListener>>();
const metadataByThread = new Map<string, ReadonlyArray<HostTerminalSummary>>();

export function installTerminalHost(client: HostClient) {
  appAtomRegistry.set(hostAtom, client);
  return () => {
    if (appAtomRegistry.get(hostAtom) !== client) return;
    appAtomRegistry.set(hostAtom, null);
    metadataByThread.clear();
    visibleByThread.clear();
    appAtomRegistry.set(metadata, AsyncResult.initial(true));
  };
}

/**
 * PERF-P1-04: how long a thread's terminal counts as running or typed into after its last live output or keystroke.
 * The drawer retention keeps such a thread's hidden drawer mounted (ChatView.logic.ts), so returning to it neither
 * replays the terminal's retained history into a new surface nor loses its scroll position. The host has no
 * foreground-process flag (asV1Summary), so recent output stands for a running command.
 */
export const TERMINAL_ACTIVITY_WINDOW_MS = 2 * 60_000;
const lastActivityByThread = new Map<string, number>();
const activityListeners = new Set<() => void>();
let activeThreads: ReadonlySet<string> = new Set();
let activityExpiry: ReturnType<typeof setTimeout> | undefined;

function refreshActiveThreads(now = Date.now()) {
  const next = new Set<string>();
  let earliest = Infinity;
  for (const [threadId, at] of lastActivityByThread) {
    const until = at + TERMINAL_ACTIVITY_WINDOW_MS;
    if (until <= now) lastActivityByThread.delete(threadId);
    else { next.add(threadId); earliest = Math.min(earliest, until); }
  }
  clearTimeout(activityExpiry);
  activityExpiry = earliest === Infinity ? undefined : setTimeout(() => refreshActiveThreads(), earliest - now + 50);
  if (next.size === activeThreads.size && [...next].every((id) => activeThreads.has(id))) return;
  activeThreads = next;
  for (const listener of activityListeners) listener();
}

/** A thread's terminal printed live output or took a keystroke. Cheap per frame: a new window only re-publishes. */
export function markTerminalActivity(threadId: string, now = Date.now()) {
  lastActivityByThread.set(threadId, now);
  if (!activeThreads.has(threadId)) refreshActiveThreads(now);
}

/** Threads whose terminal printed or took input within [TERMINAL_ACTIVITY_WINDOW_MS] (a stable set between changes). */
export function activeTerminalThreads(): ReadonlySet<string> {
  return activeThreads;
}

/** When the thread's terminal last printed live output or took a keystroke (Date.now()), within the activity window. */
export function terminalActivityAt(threadId: string): number | null {
  return lastActivityByThread.get(threadId) ?? null;
}

export function subscribeActiveTerminalThreads(listener: () => void): () => void {
  activityListeners.add(listener);
  return () => activityListeners.delete(listener);
}

/** Test seam: forget every recorded activity. */
export function resetTerminalActivity() {
  lastActivityByThread.clear();
  clearTimeout(activityExpiry);
  activityExpiry = undefined;
  activeThreads = new Set();
  for (const listener of activityListeners) listener();
}

function asV1Summary(summary: HostTerminalSummary, updatedAt: string, threadId: string): TerminalSummary {
  return {
    terminalId: summary.terminalId,
    threadId,
    cwd: summary.cwd,
    worktreePath: null,
    status: summary.live ? "running" : "exited",
    pid: null,
    exitCode: null,
    exitSignal: null,
    // The host has no subprocess flag. Treat a live shell as busy for close confirmation.
    hasRunningSubprocess: summary.live,
    label: summary.title.slice(0, 128),
    updatedAt,
  };
}

export function setTerminalMetadata(client: HostClient, threadId: string, summaries: ReadonlyArray<HostTerminalSummary> | null) {
  if (appAtomRegistry.get(hostAtom) !== client) return;
  if (summaries === null) metadataByThread.delete(threadId);
  else metadataByThread.set(threadId, summaries);
  const old = appAtomRegistry.get(metadata);
  const previous = old._tag === "Success" ? old.value.filter((entry) => entry.threadId !== threadId) : [];
  const updatedAt = new Date().toISOString();
  appAtomRegistry.set(metadata, AsyncResult.success([
    ...previous, ...(summaries ?? []).map((summary) => asV1Summary(summary, updatedAt, threadId)),
  ]));
}

function isTerminalShown(threadId: string, terminalId: string) {
  for (const shown of visibleByThread.get(threadId)?.values() ?? []) {
    if (shown === "all" || shown.has(terminalId)) return true;
  }
  return false;
}

/** One owner (the drawer, a panel tab) shows these terminals of the thread; an empty list hides them all. */
export function setTerminalsVisible(threadId: string, owner: string, terminalIds: readonly string[] | "all") {
  const owners = visibleByThread.get(threadId) ?? new Map<string, ReadonlySet<string> | "all">();
  if (terminalIds !== "all" && terminalIds.length === 0) owners.delete(owner);
  else owners.set(owner, terminalIds === "all" ? "all" : new Set(terminalIds));
  if (owners.size === 0) visibleByThread.delete(threadId);
  else visibleByThread.set(threadId, owners);
  for (const [terminalId, listener] of listenersByThread.get(threadId) ?? []) {
    if (isTerminalShown(threadId, terminalId)) listener.publish();
  }
}

/** Every terminal of the thread is shown (or none): the shape the drawer used before P3-T's panel move. */
export function setTerminalVisible(threadId: string, visible: boolean) {
  setTerminalsVisible(threadId, "thread", visible ? "all" : []);
}

/**
 * Keeps the terminal's host subscription and buffer alive while no viewport draws it (P3-T panel move): moving a
 * terminal between the drawer and a right-panel tab unmounts one viewport and mounts the other, and the watch must stay
 * on its cursor (no new subscribe_terminal, no reset) so output written during the move is kept.
 */
export function retainTerminalWatch(threadId: string, terminalId: string): () => void {
  return appAtomRegistry.mount(attachFamily(JSON.stringify([GOAT2_ENVIRONMENT_ID, threadId, terminalId])));
}

/** MUX-3 "Retry now": drops the terminal's host subscription and subscribes again from a fresh attach. */
export function refreshTerminalWatch(threadId: string, terminalId: string): void {
  appAtomRegistry.refresh(attachFamily(JSON.stringify([GOAT2_ENVIRONMENT_ID, threadId, terminalId])));
}

function failure(message: string) {
  return AsyncResult.failure<void, Error>(Cause.fail(new Error(message)));
}

export function terminalCommandValue(result: CommandResult) {
  if (!result.ok) throw new Error(result.error?.message ?? webT("surfaceView.terminalRefused"));
  return result.value;
}

// Separate from the replay buffer so a status update also reaches a hidden terminal.
type TerminalSnapshot = ReturnType<HostClient["terminalSnapshot"]>;
const protocolFamily = Atom.family((_key: string) => Atom.make<TerminalSnapshot>(undefined));

/** State for a watched terminal, shared by the drawer and workspace. */
export function terminalProtocolAtom(threadId: string, terminalId: string) {
  return protocolFamily(JSON.stringify([threadId, terminalId]));
}

const attachFamily = Atom.family((key: string) => {
  const [environmentId, threadId, terminalId]: [EnvironmentId, string, string] = JSON.parse(key);
  return Atom.make((get): BufferResult => {
    const client = get(hostAtom);
    if (environmentId !== GOAT2_ENVIRONMENT_ID || !client) return AsyncResult.initial(true);

    const summary = metadataByThread.get(threadId)?.find((entry) => entry.terminalId === terminalId);
    let grid = summary ? { cols: summary.cols, rows: summary.rows } : initialTerminalGrid;
    let buffer = nextTerminalAttachSeedState();
    let published: TerminalBufferState | undefined;
    // Hidden drawers keep the bounded replay state. Publishing it would still run WASM writes even
    // though the lifted renderer has stopped painting. Resume once from the surface's own cursor.
    const publish = () => {
      if (!isTerminalShown(threadId, terminalId) || buffer === published) return;
      published = buffer;
      get.setSelf<BufferResult>(AsyncResult.success(buffer));
    };
    const listeners = listenersByThread.get(threadId) ?? new Map<string, BufferListener>();
    listenersByThread.set(threadId, listeners);
    listeners.set(terminalId, {
      publish,
      resize: (next) => {
        grid = next;
        buffer = applyTerminalAttachStreamEvent(buffer, {
          type: "activity", hasRunningSubprocess: true, label: summary?.title ?? "", ...grid, threadId, terminalId,
        });
        publish();
      },
    });
    const protocol = terminalProtocolAtom(threadId, terminalId);
    const unmountProtocol = appAtomRegistry.mount(protocol);
    let subId: string | undefined;
    let waitingForAttach = false;
    const decodeRuntimeOutput = createStreamingUtf8Decoder();
    const stop = client.watchTerminal(terminalId, grid, (frame) => {
      // Read before they move: a reset on a new subscription or after a lost core is an attach, never a clear.
      const freshSubscription = frame.subId !== undefined && frame.subId !== subId;
      const awaitingAttach = waitingForAttach;
      if (freshSubscription) {
        subId = frame.subId;
        waitingForAttach = false;
      }
      if (frame.subId !== undefined && (freshSubscription || frame.type === "terminal_status"
        || frame.type === "terminal_resized" || frame.type === "terminal_exited" || frame.type === "error")) {
        appAtomRegistry.set(protocol, client.terminalSnapshot(frame.subId));
      }
      let exit: { exitCode: number | null; signal: number | null } | undefined;
      switch (frame.type) {
        case "terminal_output": {
          const rawBytes = (frame as { readonly bytes?: Uint8Array }).bytes;
          const hasPayload = rawBytes !== undefined ? rawBytes.byteLength > 0 : frame.data.length > 0;
          // terminal_clear (ws.rs: an empty reset under a new epoch on this subscription) erases in place as v1's
          // `cleared` event: the modes the program set, the status and the output generation stay, so the drawer
          // neither resets its emulator nor resends its grid (terminalMethods.ts does the same for native views).
          if (frame.reset && !hasPayload && frame.gap !== true && !freshSubscription && !awaitingAttach && buffer.version > 0) {
            decodeRuntimeOutput.reset();
            buffer = applyTerminalAttachStreamEvent(buffer, { type: "cleared", threadId, terminalId });
            break;
          }
          if (frame.reset) waitingForAttach = false;
          const newAttach = buffer.version === 0 || frame.reset || frame.gap;
          if (newAttach) decodeRuntimeOutput.reset();
          // MUX-3: the multiplexer's per-terminal facts (cwd, title, command marks, Needs-you); an attach's history
          // is a replay and never raises attention.
          if (newAttach || hasPayload) {
            const runtimeText = rawBytes !== undefined ? decodeRuntimeOutput.decode(rawBytes) : frame.data;
            if (newAttach || runtimeText.length > 0) {
              terminalRuntime.output(threadId, terminalId, runtimeText, Boolean(newAttach));
            }
          }
          if (newAttach) {
            const now = new Date().toISOString();
            const snapshotBase = {
              threadId, terminalId, cwd: summary?.cwd ?? "/", worktreePath: null,
              status: "running" as const,
              pid: null, exitCode: null, exitSignal: null,
              label: summary?.title ?? "", updatedAt: now, ...grid,
            };
            buffer = rawBytes !== undefined
              ? applyTerminalSnapshotBytes(buffer, snapshotBase, rawBytes)
              : applyTerminalAttachStreamEvent(buffer, {
                  type: "snapshot",
                  snapshot: { ...snapshotBase, history: frame.data },
                });
          } else if (hasPayload || buffer.status !== "running") {
            if (hasPayload) markTerminalActivity(threadId);
            buffer = rawBytes !== undefined
              ? applyTerminalOutputBytes(buffer, { threadId, terminalId, bytes: rawBytes })
              : applyTerminalAttachStreamEvent(buffer, {
                  type: "output", threadId, terminalId, data: frame.data,
                });
            if (buffer.status !== "running") buffer = { ...buffer, status: "running", error: null };
            // New output clears a shown write refusal, so the same refusal later is shown again.
            else if (buffer.error !== null) buffer = { ...buffer, error: null };
          }
          break;
        }
        case "terminal_exited":
          // The first loss waits for reset on this subscription. An exit without an
          // intervening attach is the host's final answer, even if the reason repeats.
          if (!waitingForAttach && (frame.reason === "core_disconnected" || frame.reason === "signaled")) {
            waitingForAttach = true;
            buffer = { ...buffer, status: "starting", error: null, version: buffer.version + 1 };
          } else if (frame.reason === "not_owned") {
            buffer = { ...buffer, status: "error", error: webT("surfaceView.terminalNotOwned"), version: buffer.version + 1 };
          } else {
            buffer = { ...buffer, status: "exited", error: null, version: buffer.version + 1 };
            exit = { exitCode: frame.exitCode ?? null, signal: frame.signal ?? null };
          }
          break;
        case "terminal_status":
          // Progress-only snapshots already reached the protocol atom. Keep the
          // replay buffer stable and leave a write refusal visible until output.
          if (frame.status === "running" && buffer.status === "running") return;
          if (frame.status === "exited") {
            buffer = { ...buffer, status: "exited", error: null, version: buffer.version + 1 };
            exit = { exitCode: frame.exitCode ?? null, signal: frame.signal ?? null };
          } else if (frame.status === "error") {
            buffer = { ...buffer, status: "error", error: webT("surfaceView.terminalError"), version: buffer.version + 1 };
          } else if (frame.status === "starting") {
            buffer = { ...buffer, status: "starting", error: null, version: buffer.version + 1 };
          } else if (frame.live) {
            buffer = { ...buffer, status: "running", error: null };
          }
          break;
        case "terminal_resume":
          // A resumed attach keeps the bytes already on screen. A fresh view still replays from output.
          if (frame.resumed) {
            waitingForAttach = false;
            if (buffer.status !== "running") buffer = { ...buffer, status: "running", error: null };
          }
          break;
        case "terminal_resized":
          // The shared PTY grid (another viewer's resize, or this one's echoed): the surface draws at
          // most this grid (ghostty setSharedGrid). The view's own measured grid stays what it asks for.
          buffer = applyTerminalAttachStreamEvent(buffer, {
            type: "activity", hasRunningSubprocess: true, label: summary?.title ?? "",
            cols: frame.cols, rows: frame.rows, threadId, terminalId,
          });
          break;
        case "error":
          // A refusal of one write or resize (no subId) is shown but leaves a live terminal live, as v1
          // prints a failed write: the drawer only types into a running terminal. A remote link drop
          // (`remote_unreachable`) stays recoverable (`starting` -> reconnecting / host_offline with
          // frozen scrollback and Retry); other subscription errors end it.
          if (frame.subId === undefined) {
            buffer = { ...buffer, error: frame.message, version: buffer.version + 1 };
          } else if (frame.code === "remote_unreachable") {
            waitingForAttach = true;
            buffer = { ...buffer, status: "starting", error: frame.message, version: buffer.version + 1 };
          } else {
            buffer = { ...buffer, status: "error", error: frame.message, version: buffer.version + 1 };
          }
          break;
      }
      if (buffer.status !== "closed") terminalRuntime.status(threadId, terminalId, buffer.status, exit);
      publish();
    }, { threadId });
    get.addFinalizer(() => {
      stop();
      appAtomRegistry.set(protocol, undefined);
      unmountProtocol();
      listeners.delete(terminalId);
      if (listeners.size === 0) listenersByThread.delete(threadId);
    });
    return AsyncResult.initial(true);
  }).pipe(Atom.setIdleTTL(0));
});

function attach({ environmentId, input }: Target<TerminalAttachInput>) {
  return attachFamily(JSON.stringify([environmentId, input.threadId, input.terminalId]));
}

function command<I>(
  label: string,
  send: (client: HostClient, input: I) => Promise<void> | void,
): AtomCommand<Target<I>, void, Error> {
  return {
    label,
    run: async (registry, { environmentId, input }) => {
      const client = registry.get(hostAtom);
      if (environmentId !== GOAT2_ENVIRONMENT_ID || !client) return failure(webT("surfaceView.terminalHostOffline"));
      try {
        await send(client, input);
        return AsyncResult.success(undefined);
      } catch (error) {
        return failure(error instanceof Error ? error.message : String(error));
      }
    },
  };
}

export const terminalEnvironment = {
  attach,
  observe: attach,
  metadata: (_target: Target<null>) => metadata,
  write: command<TerminalWriteInput>("terminal:write", (client, input) => {
    markTerminalActivity(input.threadId);
    return orderTerminalInput(() => client.writeTerminal(input.terminalId, input.data, { threadId: input.threadId }));
  }),
  resize: command<TerminalResizeInput>("terminal:resize", (client, { threadId, terminalId, cols, rows }) => {
    client.resizeTerminal(terminalId, { cols, rows }, { threadId });
    listenersByThread.get(threadId)?.get(terminalId)?.resize({ cols, rows });
  }),
};

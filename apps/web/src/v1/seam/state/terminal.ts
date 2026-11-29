// GOAT 2 transport for the lifted v1 terminal atoms. Host cursors stay in HostClient.
// The v1 buffer has its own render cursor, whose offsets are UTF-16 code units.
import type {
  EnvironmentId, TerminalAttachInput, TerminalResizeInput, TerminalSummary, TerminalWriteInput,
} from "@goat/contracts";
import type { AtomCommand } from "@goat/client-runtime/state/runtime";
import {
  applyTerminalAttachStreamEvent, nextTerminalAttachSeedState, type TerminalBufferState,
} from "../../packages/client-runtime/src/state/terminalSession";
import * as Cause from "effect/Cause";
import { AsyncResult, Atom } from "effect/reactivity";
import type { HostClient } from "../../../host/client.ts";
import type { CommandResult, TerminalSummary as HostTerminalSummary } from "../../../host/wire.ts";
import { GOAT2_ENVIRONMENT_ID } from "../goat2/environment";
import { appAtomRegistry } from "../../rpc/atomRegistry";
import { orderTerminalInput } from "./terminalInputOrder";

export const initialTerminalGrid = { cols: 120, rows: 30 };

type Grid = typeof initialTerminalGrid;
type BufferListener = { publish: () => void; resize: (grid: Grid) => void };
type BufferResult = AsyncResult.AsyncResult<TerminalBufferState, Error>;
type Target<I> = { environmentId: EnvironmentId; input: I };

const hostAtom = Atom.make<HostClient | null>(null).pipe(Atom.keepAlive);
const metadata = Atom.make<AsyncResult.AsyncResult<ReadonlyArray<TerminalSummary>>>(AsyncResult.initial(true)).pipe(Atom.keepAlive);
const activeByThread = new Set<string>();
const listenersByThread = new Map<string, Map<string, BufferListener>>();
const metadataByThread = new Map<string, ReadonlyArray<HostTerminalSummary>>();

export function installTerminalHost(client: HostClient) {
  appAtomRegistry.set(hostAtom, client);
  return () => {
    if (appAtomRegistry.get(hostAtom) !== client) return;
    appAtomRegistry.set(hostAtom, null);
    metadataByThread.clear();
    activeByThread.clear();
    appAtomRegistry.set(metadata, AsyncResult.initial(true));
  };
}

function asV1Summary(summary: HostTerminalSummary, updatedAt: string): TerminalSummary {
  return {
    terminalId: summary.terminalId,
    threadId: summary.threadId,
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
    ...previous, ...(summaries ?? []).map((summary) => asV1Summary(summary, updatedAt)),
  ]));
}

export function setTerminalVisible(threadId: string, visible: boolean) {
  if (!visible) {
    activeByThread.delete(threadId);
    return;
  }
  activeByThread.add(threadId);
  for (const listener of listenersByThread.get(threadId)?.values() ?? []) listener.publish();
}

function failure(message: string) {
  return AsyncResult.failure<void, Error>(Cause.fail(new Error(message)));
}

export function terminalCommandValue(result: CommandResult) {
  if (!result.ok) throw new Error(result.error?.message ?? "The host refused the terminal command.");
  return result.value;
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
      if (!activeByThread.has(threadId) || buffer === published) return;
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
    let subId: string | undefined;
    let waitingForAttach = false;
    const stop = client.watchTerminal(terminalId, grid, (frame) => {
      if (frame.subId !== undefined && frame.subId !== subId) {
        subId = frame.subId;
        waitingForAttach = false;
      }
      switch (frame.type) {
        case "terminal_output": {
          if (frame.reset) waitingForAttach = false;
          const newAttach = buffer.version === 0 || frame.reset || frame.gap;
          if (newAttach) {
            const now = new Date().toISOString();
            buffer = applyTerminalAttachStreamEvent(buffer, {
              type: "snapshot",
              snapshot: {
                threadId, terminalId, cwd: summary?.cwd ?? "/", worktreePath: null,
                status: "running",
                pid: null, history: frame.data, exitCode: null, exitSignal: null,
                label: summary?.title ?? "", updatedAt: now, ...grid,
              },
            });
          } else if (frame.data.length > 0 || buffer.status !== "running") {
            buffer = applyTerminalAttachStreamEvent(buffer, {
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
            buffer = { ...buffer, status: "error", error: "The host no longer owns this terminal.", version: buffer.version + 1 };
          } else {
            buffer = { ...buffer, status: "exited", error: null, version: buffer.version + 1 };
          }
          break;
        case "error":
          // A refusal of one write or resize (no subId) is shown but leaves a live terminal live, as v1
          // prints a failed write: the drawer only types into a running terminal. Subscription errors end it.
          buffer = frame.subId === undefined
            ? { ...buffer, error: frame.message, version: buffer.version + 1 }
            : { ...buffer, status: "error", error: frame.message, version: buffer.version + 1 };
          break;
      }
      publish();
    });
    get.addFinalizer(() => {
      stop();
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
      if (environmentId !== GOAT2_ENVIRONMENT_ID || !client) return failure("Not connected to the terminal host.");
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
  write: command<TerminalWriteInput>("terminal:write", (client, input) =>
    orderTerminalInput(() => client.writeTerminal(input.terminalId, input.data))),
  resize: command<TerminalResizeInput>("terminal:resize", (client, { threadId, terminalId, cols, rows }) => {
    client.resizeTerminal(terminalId, { cols, rows });
    listenersByThread.get(threadId)?.get(terminalId)?.resize({ cols, rows });
  }),
};

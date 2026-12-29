import type {
  ClientFrame,
  CommandError,
  CommandValue,
  MachineRef,
  ProjectSearchContentsInput,
  ProjectSearchEntriesInput,
  ThreadCard,
  ThreadLocation,
  ThreadSearchResults,
  VcsListRefsResult,
} from "@goat2/contracts-rs";
import { dispatchCommand, type CommandDispatcher, type CommandWaitOptions, type HostCommandBody, type HostCommandInput, type ThreadFields, type ThreadTarget } from "./forgeCommands.ts";
import { findThreadCard, threadKeyParts } from "./threadIdentity.ts";
import type { CommandResult, FrameOf } from "./wire.ts";

export type WorkspaceScope = { readonly threadId?: string | undefined; readonly machine?: MachineRef | undefined };
export type TerminalGridSize = { readonly cols: number; readonly rows: number };
export type CommandAnswer<T> = { readonly ok: true; readonly value: T } | { readonly ok: false; readonly error: CommandError };

// Exceeds host CROSS_MOUNT_TOTAL (50s) for Windows/WSL reads so the host's answer arrives first.
const WORKSPACE_GIT_STATUS_TIMEOUT_MS = 60_000;

export interface LegacyWorktreeRules {
  readonly isLegacy: (card: ThreadCard) => boolean;
  readonly effectiveCwd: (card: ThreadCard) => string | null;
}

export interface WorkspaceCommandPort extends CommandDispatcher {
  readonly workspaceScope: (scope?: WorkspaceScope) => ThreadFields;
  readonly resolveTerminalScope: (terminalId: string, scope?: WorkspaceScope) => ThreadFields;
  readonly recordTerminalScope: (terminalId: string, target: ThreadTarget) => void;
  readonly forgetTerminal: (terminalId: string, machine?: MachineRef) => void;
  readonly vcsTimeoutMs: () => number;
  readonly cards: () => Readonly<Record<string, ThreadCard>>;
  readonly legacyWorktree: LegacyWorktreeRules & { readonly reason: string };
}

type WriteFileInput = HostCommandInput<"workspace_write_file"> & { threadId: string; machine?: MachineRef };
type ReadFileInput = Omit<HostCommandInput<"workspace_read_file">, "threadId" | "machine"> & WorkspaceScope;

export interface WorkspaceCommands {
  readonly workspaceListEntries: (cwd: string, directoryPath: string, scope?: WorkspaceScope) => Promise<CommandResult>;
  readonly workspaceGitStatus: (cwd: string, scope?: WorkspaceScope) => Promise<CommandResult>;
  readonly workspaceSearchEntries: (input: ProjectSearchEntriesInput, scope?: WorkspaceScope) => Promise<CommandResult>;
  readonly workspaceSearchContents: (input: ProjectSearchContentsInput, scope?: WorkspaceScope) => Promise<CommandResult>;
  readonly workspaceReadFile: (input: ReadFileInput) => Promise<CommandResult>;
  readonly workspaceWriteFile: (input: WriteFileInput) => Promise<CommandResult>;
  readonly workspaceAssetUrl: (cwd: string, relativePath: string, scope?: WorkspaceScope) => Promise<CommandResult>;
  readonly terminalList: (threadId: string, scope?: WorkspaceScope) => Promise<CommandResult>;
  readonly listRefs: (input: HostCommandInput<"list_refs">, options?: CommandWaitOptions) => Promise<CommandAnswer<VcsListRefsResult>>;
  readonly searchThreads: (input: HostCommandInput<"search_threads">) => Promise<CommandAnswer<ThreadSearchResults>>;
  readonly locateThread: (threadId: string) => Promise<CommandAnswer<ThreadLocation>>;
  readonly terminalClose: (terminalId: string, scope?: WorkspaceScope) => Promise<CommandResult>;
  readonly terminalClear: (terminalId: string, scope?: WorkspaceScope) => Promise<CommandResult>;
  readonly terminalRestart: (terminalId: string, grid: TerminalGridSize, scope?: WorkspaceScope) => Promise<CommandResult>;
}

export function legacyWorktreeWriteBlocked(
  cards: Readonly<Record<string, ThreadCard>>,
  input: { readonly threadId: string; readonly cwd: string; readonly machine?: MachineRef },
  rules: LegacyWorktreeRules,
): boolean {
  const matched = threadKeyParts(input.threadId) ? (cards[input.threadId] ?? null) : findThreadCard(cards, input.threadId);
  if (matched) return rules.isLegacy(matched);
  if (input.machine) return false;
  const local = Object.values(cards).filter((c) => !c.machine);
  const target = input.cwd.trim();
  const legacy = local.some(
    (c) =>
      rules.isLegacy(c) &&
      (c.workspace?.worktreePath?.trim() === target || c.workspace?.root?.trim() === target || c.engine.cwd.trim() === target),
  );
  return legacy && !local.some((c) => !rules.isLegacy(c) && rules.effectiveCwd(c) === target);
}

export function workspaceValueAnswer<K extends keyof CommandValue>(
  result: CommandResult,
  key: K,
  missing: string,
): CommandAnswer<NonNullable<CommandValue[K]>> {
  const value = result.ok ? result.value?.[key] : undefined;
  if (value !== undefined && value !== null) return { ok: true, value };
  return { ok: false, error: result.error ?? { code: "internal", reason: "internal", message: "The host answered " + missing + ".", retryable: false } };
}

// Allowlist fields so unrelated caller keys (e.g. singular projectId) never leak onto the wire.
export function searchThreadsBody(input: HostCommandInput<"search_threads">): HostCommandBody<"search_threads"> {
  const { query, projectIds, includeArchived, titlesOnly, kinds, excludeSideChats, limit, offset, hosts } = input;
  const { scope, threadId, since, until, roles, hitsPerThread, contextMessages } = input;
  return {
    type: "search_threads",
    query,
    ...(projectIds !== undefined ? { projectIds } : {}),
    ...(includeArchived !== undefined ? { includeArchived } : {}),
    ...(titlesOnly !== undefined ? { titlesOnly } : {}),
    ...(kinds !== undefined ? { kinds } : {}),
    ...(excludeSideChats !== undefined ? { excludeSideChats } : {}),
    ...(limit !== undefined ? { limit } : {}),
    ...(offset !== undefined ? { offset } : {}),
    ...(hosts !== undefined ? { hosts } : {}),
    ...(scope !== undefined ? { scope } : {}),
    ...(threadId !== undefined ? { threadId } : {}),
    ...(since !== undefined ? { since } : {}),
    ...(until !== undefined ? { until } : {}),
    ...(roles !== undefined ? { roles } : {}),
    ...(hitsPerThread !== undefined ? { hitsPerThread } : {}),
    ...(contextMessages !== undefined ? { contextMessages } : {}),
  };
}

export function createWorkspaceCommands(port: WorkspaceCommandPort): WorkspaceCommands {
  const send = (body: HostCommandBody, options?: Parameters<WorkspaceCommandPort["sendCommand"]>[2]) =>
    dispatchCommand(port, body, undefined, options);
  return {
    workspaceListEntries: (cwd, directoryPath, scope) => send({ type: "workspace_list_entries", cwd, directoryPath, ...port.workspaceScope(scope) }),
    workspaceGitStatus: (cwd, scope) =>
      send({ type: "workspace_git_status", cwd, ...port.workspaceScope(scope) }, { readOnly: true, timeoutMs: Math.max(port.vcsTimeoutMs(), WORKSPACE_GIT_STATUS_TIMEOUT_MS) }),
    workspaceSearchEntries: (input, scope) => send({ type: "workspace_search_entries", input, ...port.workspaceScope(scope) }),
    workspaceSearchContents: (input, scope) => send({ type: "workspace_search_contents", input, ...port.workspaceScope(scope) }),
    workspaceReadFile: (input) => {
      const { threadId, machine, ...rest } = input;
      return send({ type: "workspace_read_file", ...rest, ...port.workspaceScope({ ...(threadId ? { threadId } : {}), ...(machine ? { machine } : {}) }) });
    },
    workspaceWriteFile: (input) => {
      const cards = port.cards();
      const parts = threadKeyParts(input.threadId);
      const matched = parts ? (cards[input.threadId] ?? null) : findThreadCard(cards, input.threadId);
      const machine = input.machine ?? matched?.machine ?? undefined;
      if (legacyWorktreeWriteBlocked(cards, { threadId: input.threadId, cwd: input.cwd, ...(machine ? { machine } : {}) }, port.legacyWorktree)) {
        return Promise.resolve<CommandResult>({
          type: "command_result",
          reqId: port.newId(),
          ok: false,
          error: { code: "failed_precondition", reason: "worktree_host_update_required", message: port.legacyWorktree.reason, retryable: false },
        });
      }
      if (parts && !machine) throw new Error("Remote machine is unavailable.");
      return send({ type: "workspace_write_file", ...input, threadId: parts?.threadId ?? input.threadId, ...(machine ? { machine } : {}) });
    },
    workspaceAssetUrl: (cwd, relativePath, scope) => send({ type: "workspace_asset_url", cwd, relativePath, ...port.workspaceScope(scope) }),
    terminalList: async (threadId, scope) => {
      const target = port.resolveThreadTarget(threadId, scope?.machine);
      const result = await send({ type: "terminal_list", threadId: target.threadId, ...(target.machine ? { machine: target.machine } : {}) });
      if (result.ok && result.value?.terminals) {
        for (const summary of result.value.terminals) port.recordTerminalScope(summary.terminalId, target);
      }
      return result;
    },
    listRefs: async (input, options) => {
      const { threadId, machine, ...rest } = input;
      const result = await send(
        { type: "list_refs", ...rest, ...port.panelThreadFields(threadId, machine) },
        {
          readOnly: true,
          timeoutMs: options?.timeoutMs ?? port.vcsTimeoutMs(),
          ...(options?.retainWhileConnected !== undefined ? { retainWhileConnected: options.retainWhileConnected } : {}),
        },
      );
      return workspaceValueAnswer(result, "listRefs", "list_refs without refs");
    },
    searchThreads: async (input) => workspaceValueAnswer(await send(searchThreadsBody(input)), "searchThreads", "search_threads without results"),
    locateThread: async (threadId) =>
      workspaceValueAnswer(await send({ type: "locate_thread", threadId }), "threadLocation", "locate_thread without a location"),
    terminalClose: async (terminalId, scope) => {
      const resolved = port.resolveTerminalScope(terminalId, scope);
      const result = await send({ type: "terminal_close", terminalId, ...resolved });
      if (result.ok) port.forgetTerminal(terminalId, resolved.machine);
      return result;
    },
    terminalClear: (terminalId, scope) => send({ type: "terminal_clear", terminalId, ...port.resolveTerminalScope(terminalId, scope) }),
    terminalRestart: async (terminalId, grid, scope) => {
      const resolved = port.resolveTerminalScope(terminalId, scope);
      const result = await send({ type: "terminal_restart", terminalId, ...grid, ...resolved });
      const restarted = result.ok ? result.value?.terminal : undefined;
      if (restarted && resolved.machine) {
        port.recordTerminalScope(restarted.terminalId, { threadId: resolved.threadId ?? restarted.threadId, machine: resolved.machine });
      }
      return result;
    },
  };
}

export const TERMINAL_INPUT_CHUNK_UNITS = 32 * 1024;
export const TERMINAL_INPUT_MAX_QUEUED_UNITS = 16 * 1024 * 1024;
const CHUNKS_PER_YIELD = 8;

export type TerminalInputFrame = FrameOf<ClientFrame, "terminal_input">;
export interface TerminalInputQueue {
  tail: Promise<void>;
  pendingUnits: number;
  overflowed?: boolean;
}
export interface TerminalInputPort {
  readonly queues: Map<string, TerminalInputQueue>;
  readonly send: (frame: TerminalInputFrame) => void;
  readonly yieldToEventLoop: () => Promise<void>;
}

// Splits at chunkUnits without bisecting UTF-16 surrogate pairs.
export function splitTerminalInput(data: string, chunkUnits: number): string[] {
  const chunks: string[] = [];
  for (let start = 0; start < data.length; ) {
    let end = Math.min(start + chunkUnits, data.length);
    if (end < data.length && data.charCodeAt(end - 1) >= 0xd800 && data.charCodeAt(end - 1) <= 0xdbff) end--;
    chunks.push(data.slice(start, end));
    start = end;
  }
  return chunks;
}

export async function writeTerminalInput(port: TerminalInputPort, terminalId: string, data: string, scope: ThreadFields): Promise<void> {
  const queueKey = scope.machine ? `${scope.machine.nodeId}\u0000${terminalId}` : terminalId;
  const queued = port.queues.get(queueKey);
  if (!queued && data.length <= TERMINAL_INPUT_CHUNK_UNITS) {
    port.send({ type: "terminal_input", terminalId, data, ...scope });
    return;
  }
  const queue = queued ?? { tail: Promise.resolve(), pendingUnits: 0 };
  if (queue.pendingUnits + data.length > TERMINAL_INPUT_MAX_QUEUED_UNITS) throw new Error("Too much terminal input is queued.");
  port.queues.set(queueKey, queue);
  queue.pendingUnits += data.length;
  const chunks = splitTerminalInput(data, TERMINAL_INPUT_CHUNK_UNITS);
  const sent = queue.tail.then(async () => {
    for (let i = 0; i < chunks.length; i++) {
      if (port.queues.get(queueKey) !== queue) {
        if (queue.overflowed) return;
        throw new Error("Terminal input was interrupted.");
      }
      port.send({ type: "terminal_input", terminalId, data: chunks[i] as string, ...scope });
      if ((i + 1) % CHUNKS_PER_YIELD === 0 && i + 1 < chunks.length) await port.yieldToEventLoop();
    }
  });
  queue.tail = sent.catch(() => {
    /* Each caller receives its own error. Later writes stay ordered. */
  });
  try {
    await sent;
  } finally {
    queue.pendingUnits -= data.length;
    if (queue.pendingUnits === 0 && port.queues.get(queueKey) === queue) port.queues.delete(queueKey);
  }
}


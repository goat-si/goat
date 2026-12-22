// HostClient layer 4: workspace files and watches, terminals, ref listing and thread search. The commands and terminal
// input queue are the shared core (@goat2/client workspaceCommands.ts); this layer keeps the watches and dispatch.
import type { ClientFrame, TerminalProgramState } from "@goat2/contracts-rs";
import { createWorkspaceCommands, writeTerminalInput, type WorkspaceCommands } from "../workspaceCommands.ts";
import { terminalScopeKey } from "../commandDispatch.ts";
import { effectiveThreadCwd, isLegacyWorktreeCard, LEGACY_WORKTREE_UPDATE_REASON } from "../threadCwd.ts";
import type { CommandBody, FrameOf } from "../wire.ts";
import { type WorkspaceFileScope, newId, type TerminalGrid, type TerminalWatch, type WorkspaceWatch, capWatch } from "../clientSharedTypes.ts";
import { HostClientThreads } from "./threads.ts";

type Workspace<K extends keyof WorkspaceCommands> = Parameters<WorkspaceCommands[K]>;

export abstract class HostClientWorkspace extends HostClientThreads {
  private workspaceCore: WorkspaceCommands | undefined;

  /** The shared workspace and terminal command core, dispatching through this client and its terminal bookkeeping. */
  private get workspaceCommands(): WorkspaceCommands {
    return (this.workspaceCore ??= createWorkspaceCommands({
      sendCommand: (body, ...rest) => this.command(body as CommandBody, ...rest),
      newId,
      resolveThreadTarget: (threadId, machine) => this.resolveThreadTarget(threadId, machine),
      panelThreadFields: (threadId, machine) => this.panelThreadFields(threadId, machine),
      workspaceScope: (scope) => this.workspaceScope(scope),
      resolveTerminalScope: (terminalId, scope) => this.resolveTerminalScope(terminalId, scope),
      recordTerminalScope: (terminalId, target) => this.recordTerminalScope(terminalId, target),
      forgetTerminal: (terminalId, machine) => {
        const inputKey = machine ? `${machine.nodeId}\u0000${terminalId}` : terminalId;
        this.terminalInput.delete(inputKey);
        this.terminalScopes.delete(terminalScopeKey(terminalId, machine));
      },
      vcsTimeoutMs: () => this.vcsTimeoutMs,
      cards: () => this.snapshot.state.cards,
      legacyWorktree: { isLegacy: (card) => isLegacyWorktreeCard(card), effectiveCwd: effectiveThreadCwd, reason: LEGACY_WORKTREE_UPDATE_REASON },
    }));
  }

  workspaceListEntries(...a: Workspace<"workspaceListEntries">) { return this.workspaceCommands.workspaceListEntries(...a); }
  workspaceGitStatus(...a: Workspace<"workspaceGitStatus">) { return this.workspaceCommands.workspaceGitStatus(...a); }
  workspaceSearchEntries(...a: Workspace<"workspaceSearchEntries">) { return this.workspaceCommands.workspaceSearchEntries(...a); }
  workspaceSearchContents(...a: Workspace<"workspaceSearchContents">) { return this.workspaceCommands.workspaceSearchContents(...a); }
  workspaceReadFile(...a: Workspace<"workspaceReadFile">) { return this.workspaceCommands.workspaceReadFile(...a); }
  workspaceWriteFile(...a: Workspace<"workspaceWriteFile">) { return this.workspaceCommands.workspaceWriteFile(...a); }
  workspaceAssetUrl(...a: Workspace<"workspaceAssetUrl">) { return this.workspaceCommands.workspaceAssetUrl(...a); }
  terminalList(...a: Workspace<"terminalList">) { return this.workspaceCommands.terminalList(...a); }
  listRefs(...a: Workspace<"listRefs">) { return this.workspaceCommands.listRefs(...a); }
  locateThread(...a: Workspace<"locateThread">) { return this.workspaceCommands.locateThread(...a); }
  terminalClose(...a: Workspace<"terminalClose">) { return this.workspaceCommands.terminalClose(...a); }
  terminalClear(...a: Workspace<"terminalClear">) { return this.workspaceCommands.terminalClear(...a); }
  terminalRestart(...a: Workspace<"terminalRestart">) { return this.workspaceCommands.terminalRestart(...a); }
  /** search_threads (P5-S): the palette passes an AbortSignal; an aborted search resolves with its result ignored. */
  searchThreads(input: Workspace<"searchThreads">[0], _signal?: { readonly aborted: boolean }) { return this.workspaceCommands.searchThreads(input); }

  /** Watches exactly `directories` of `cwd` (subscribe_workspace): `receive` gets workspace_watching once the host
   * watches new folders (read them again), workspace_changed when listings may differ, and refusals. `update` replaces
   * the set; `close` drops every watch. After a reconnect the latest set is watched again. */
  watchWorkspace(cwd: string, directories: readonly string[], receive: WorkspaceWatch["receive"], scope?: WorkspaceFileScope) {
    const watch: WorkspaceWatch = { cwd, directories: capWatch(directories), receive, subId: null, ...(scope ? { scope } : {}) };
    this.workspaceWatches.add(watch);
    if (this.snapshot.connection === "open") this.subscribeWorkspace(watch);
    return {
      update: (next: readonly string[]) => {
        watch.directories = capWatch(next);
        if (watch.subId !== null && this.snapshot.connection === "open") {
          this.send({ type: "subscribe_workspace", subId: watch.subId, cwd: watch.cwd, directories: watch.directories, ...this.workspaceScope(watch.scope) });
        }
      },
      close: () => {
        if (!this.workspaceWatches.delete(watch) || watch.subId === null) return;
        if (this.workspaceSubs.delete(watch.subId) && this.snapshot.connection === "open") this.send({ type: "unsubscribe", subId: watch.subId });
      },
    };
  }

  /** Notifies listeners whenever any active workspace watch receives a `workspace_changed` frame for a folder. */
  onWorkspaceChanged(cb: (cwd: string, scope?: WorkspaceFileScope | null) => void): () => void {
    this.workspaceChangeListeners.add(cb);
    return () => { this.workspaceChangeListeners.delete(cb); };
  }

  protected subscribeWorkspace(watch: WorkspaceWatch) {
    const scope = this.workspaceScope(watch.scope);
    if (scope.machine && !this.hostFlags.remotePanels) {
      if (this.hostFlags.remotePanelsSupported === false) {
        const err = this.remotePanelsOutdatedError(scope.machine);
        watch.receive({ type: "error", code: err.reason, message: err.message });
      }
      return;
    }
    const subId = `workspace-${++this.subCounter}`;
    watch.subId = subId;
    this.workspaceSubs.set(subId, watch);
    this.send({ type: "subscribe_workspace", subId, cwd: watch.cwd, directories: watch.directories, ...scope });
  }

  protected readonly terminalSnapshots = new WeakMap<TerminalWatch, {
    readonly programState?: TerminalProgramState;
    readonly leads?: boolean;
  }>();

  /** Last report for this subscription only. Terminal ids can repeat across machines.
   * leads describes the host's shared core attach, not an individual device. */
  terminalSnapshot(subId: string) {
    const watch = this.terminalSubs.get(subId);
    return watch && this.terminalSnapshots.get(watch);
  }

  watchTerminal(terminalId: string, grid: TerminalGrid, receive: TerminalWatch["receive"], scope?: WorkspaceFileScope): () => void {
    const watch: TerminalWatch = { terminalId, grid, receive, subId: null, ...(scope ? { scope } : {}) };
    this.terminalWatches.add(watch);
    if (this.snapshot.connection === "open") this.subscribeTerminal(watch);
    return () => {
      if (!this.terminalWatches.delete(watch) || watch.subId === null) return;
      if (this.terminalSubs.delete(watch.subId)) this.send({ type: "unsubscribe", subId: watch.subId });
    };
  }

  protected subscribeTerminal(watch: TerminalWatch) {
    this.terminalSnapshots.delete(watch);
    watch.ended = null;
    if (watch.subId !== null) {
      if (this.terminalSubs.delete(watch.subId)) {
        this.send({ type: "unsubscribe", subId: watch.subId });
      }
      watch.subId = null;
    }
    const { terminalId, after, grid, scope } = watch;
    const resolved = this.resolveTerminalScope(terminalId, scope);
    if (resolved.machine && !this.hostFlags.remotePanels) {
      if (this.hostFlags.remotePanelsSupported === false) {
        const err = this.remotePanelsOutdatedError(resolved.machine);
        watch.receive({ type: "error", code: err.reason, message: err.message });
      }
      return;
    }
    const subId = `terminal-${++this.subCounter}`;
    watch.subId = subId;
    this.terminalSubs.set(subId, watch);
    // resizeNotifications: the host says the shared grid (others' resizes too); an older host ignores it.
    this.send({ type: "subscribe_terminal", subId, terminalId, ...(after ? { after } : {}), ...grid, ...resolved, resizeNotifications: true });
  }

  resizeTerminal(terminalId: string, grid: TerminalGrid, scope?: WorkspaceFileScope) {
    const resolved = this.openTerminalScope(terminalId, scope);
    const targetNodeId = resolved.machine?.nodeId ?? null;
    for (const watch of this.terminalWatches) {
      if (watch.terminalId !== terminalId) continue;
      const watchNodeId = this.resolveTerminalScope(watch.terminalId, watch.scope).machine?.nodeId ?? null;
      if (watchNodeId === targetNodeId) watch.grid = grid;
    }
    this.send({ type: "terminal_resize", terminalId, ...grid, ...resolved });
  }

  /** Fire-and-forget client surface presence heartbeat; cached and replayed on reconnect. */
  setClientPresence(input: Omit<FrameOf<ClientFrame, "set_client_presence">, "type" | "seq">) {
    this.lastClientPresence = input;
    if (this.snapshot.connection !== "open") return;
    this.send({ type: "set_client_presence", seq: ++this.clientPresenceSeq, ...input });
  }

  /** The scope of a terminal this client may send input to now: connected, and a remote one only through remote panels. */
  private openTerminalScope(terminalId: string, scope?: WorkspaceFileScope) {
    if (this.snapshot.connection !== "open") throw new Error("Not connected to the host.");
    const resolved = this.resolveTerminalScope(terminalId, scope);
    if (resolved.machine && !this.hostFlags.remotePanels) throw new Error(this.remotePanelsOutdatedError(resolved.machine).message);
    return resolved;
  }

  async writeTerminal(terminalId: string, data: string, scope?: WorkspaceFileScope) {
    if (data.length === 0) return;
    const resolved = this.openTerminalScope(terminalId, scope);
    const port = { queues: this.terminalInput, send: this.send.bind(this), yieldToEventLoop: () => new Promise<void>((resolve) => { this.platform.timers.setTimeout(resolve, 0); }) };
    await writeTerminalInput(port, terminalId, data, resolved);
  }
}

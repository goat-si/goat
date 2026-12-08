// HostClient layer 4: workspace files and watches, terminals, ref listing and thread search.
import { findThreadCard, threadKeyParts } from "../threadIdentity.ts";
import { effectiveThreadCwd, isLegacyWorktreeCard, LEGACY_WORKTREE_UPDATE_REASON } from "../threadCwd.ts";
import type { CommandBody, CommandResult } from "../wire.ts";
import type { CommandError, ProjectSearchContentsInput, ProjectSearchEntriesInput, ThreadLocation } from "@goat2/contracts-rs";
import { type WorkspaceFileScope, type CommandOptions, type ListRefsAnswer, type SearchThreadsAnswer, newId, type TerminalGrid, type TerminalWatch, type WorkspaceWatch, capWatch } from "./shared.ts";
import { HostClientThreads } from "./threads.ts";

export abstract class HostClientWorkspace extends HostClientThreads {
  workspaceListEntries(cwd: string, directoryPath: string, scope?: WorkspaceFileScope) {
    return this.command({ type: "workspace_list_entries", cwd, directoryPath, ...this.workspaceScope(scope) });
  }

  /** The workspace's changed paths for the Files tree's git colours (lane P3-F). */
  workspaceGitStatus(cwd: string, scope?: WorkspaceFileScope) {
    return this.command({ type: "workspace_git_status", cwd, ...this.workspaceScope(scope) }, undefined, {
      readOnly: true,
      timeoutMs: this.vcsTimeoutMs,
    });
  }

  /** File and folder names matching a query, best first (lane P3-F; v1 projects.searchEntries). A read: never replayed. */
  workspaceSearchEntries(input: ProjectSearchEntriesInput, scope?: WorkspaceFileScope) {
    return this.command({ type: "workspace_search_entries", input, ...this.workspaceScope(scope) });
  }

  /** Lines matching a query in the workspace's files (lane P3-F; v1 projects.searchContents). A read: never replayed. */
  workspaceSearchContents(input: ProjectSearchContentsInput, scope?: WorkspaceFileScope) {
    return this.command({ type: "workspace_search_contents", input, ...this.workspaceScope(scope) });
  }

  /** A workspace file, whole or one page (lane P3-F file viewer; v1 projects.readFile). A read: never replayed. */
  workspaceReadFile(input: Omit<CommandBody<"workspace_read_file">, "type" | "threadId" | "machine"> & WorkspaceFileScope) {
    const { threadId, machine, ...rest } = input;
    return this.command({ type: "workspace_read_file", ...rest, ...this.workspaceScope({ ...(threadId ? { threadId } : {}), ...(machine ? { machine } : {}) }) });
  }

  /** Saves a workspace file (lane P3-F; v1 projects.writeFile): with `expectedVersion` only over that version. */
  workspaceWriteFile(input: Omit<CommandBody<"workspace_write_file">, "type"> & { threadId: string; machine?: { nodeId: string; name: string } }) {
    const parts = threadKeyParts(input.threadId);
    const matchedCard = parts
      ? (this.snapshot.state.cards[input.threadId] ?? null)
      : findThreadCard(this.snapshot.state.cards, input.threadId);
    const machine = input.machine ?? matchedCard?.machine;
    const legacyBlocked = matchedCard
      ? isLegacyWorktreeCard(matchedCard)
      : !machine && (() => {
          const cards = Object.values(this.snapshot.state.cards).filter((c) => !c.machine);
          const target = input.cwd.trim();
          const matchedLegacy = cards.some(
            (c) =>
              isLegacyWorktreeCard(c) &&
              (c.workspace?.worktreePath?.trim() === target ||
                c.workspace?.root?.trim() === target ||
                c.engine.cwd.trim() === target),
          );
          const matchedCurrent = cards.some(
            (c) => !isLegacyWorktreeCard(c) && effectiveThreadCwd(c) === target,
          );
          return matchedLegacy && !matchedCurrent;
        })();
    if (legacyBlocked) {
      return Promise.resolve<CommandResult>({
        type: "command_result",
        reqId: newId(),
        ok: false,
        error: {
          code: "failed_precondition",
          reason: "worktree_host_update_required",
          message: LEGACY_WORKTREE_UPDATE_REASON,
          retryable: false,
        },
      });
    }
    if (parts && !machine) throw new Error("Remote machine is unavailable.");
    const body = { type: "workspace_write_file" as const, ...input, threadId: parts?.threadId ?? input.threadId, ...(machine ? { machine } : {}) };
    return this.command(body);
  }

  /** A short-lived URL for a workspace file (images, PDF, media; lane P3-F, v1 assetEnvironment.createUrl). */
  workspaceAssetUrl(cwd: string, relativePath: string, scope?: WorkspaceFileScope) {
    return this.command({ type: "workspace_asset_url", cwd, relativePath, ...this.workspaceScope(scope) });
  }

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
    if (scope.machine && !this.remotePanels) {
      if (this.remotePanelsSupported === false) {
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

  async terminalList(threadId: string, scope?: WorkspaceFileScope) {
    const target = this.resolveThreadTarget(threadId, scope?.machine);
    const result = await this.command({
      type: "terminal_list",
      threadId: target.threadId,
      ...(target.machine ? { machine: target.machine } : {}),
    });
    if (result.ok && result.value?.terminals) {
      for (const summary of result.value.terminals) {
        this.recordTerminalScope(summary.terminalId, target);
      }
    }
    return result;
  }

  /** A folder's git branches and remote-tracking refs (list_refs, lane R-REF): v1 VcsListRefsInput fields in
   * (cwd, query, cursor, limit, refKind, includeMatchingRemoteRefs, refresh), v1 VcsListRefsResult out. A folder outside
   * any repository answers isRepo: false. Every call reads the repository again. */
  async listRefs(
    input: Omit<CommandBody<"list_refs">, "type">,
    options?: Pick<CommandOptions, "timeoutMs" | "retainWhileConnected">,
  ): Promise<ListRefsAnswer> {
    const { threadId, machine, ...rest } = input;
    const result = await this.command(
      { type: "list_refs", ...rest, ...this.panelThreadFields(threadId, machine) },
      undefined,
      {
        readOnly: true,
        timeoutMs: options?.timeoutMs ?? this.vcsTimeoutMs,
        ...(options?.retainWhileConnected !== undefined ? { retainWhileConnected: options.retainWhileConnected } : {}),
      },
    );
    if (result.ok && result.value?.listRefs) return { ok: true, value: result.value.listRefs };
    return { ok: false, error: result.error ?? { code: "internal", reason: "internal", message: "The host answered list_refs without refs.", retryable: false } };
  }

  /** search_threads (P5-S, v1 orchestration.searchThreads): titles and finished messages from the host's search index,
   * newest first, one hit per thread. Every call reads the index again. The palette's resolveHostThreadSearcher calls it
   * with an AbortSignal: an aborted search resolves with its result ignored (the host answers every search). */
  async searchThreads(input: Omit<CommandBody<"search_threads">, "type">, _signal?: AbortSignal): Promise<SearchThreadsAnswer> {
    // The frame is built from its named fields only: a caller's other keys (the palette's singular projectId) never
    // ride along to the host, which ignores what it does not know (lane G).
    const { query, projectIds, includeArchived, titlesOnly, kinds, excludeSideChats, limit, offset, hosts } = input;
    const result = await this.command({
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
    });
    if (result.ok && result.value?.searchThreads) return { ok: true, value: result.value.searchThreads };
    return { ok: false, error: result.error ?? { code: "internal", reason: "internal", message: "The host answered search_threads without results.", retryable: false } };
  }

  /**
   * Which machine holds a thread id this app has no card for (`locate_thread`): the host answers from its own store and
   * the cards it relays, else asks its linked machines (bounded, cached; only machines that let this one read their
   * threads answer). An older host refuses the frame; callers treat any failure as "cannot look it up".
   */
  async locateThread(threadId: string): Promise<{ ok: true; value: ThreadLocation } | { ok: false; error: CommandError }> {
    const result = await this.command({ type: "locate_thread", threadId });
    if (result.ok && result.value?.threadLocation) return { ok: true, value: result.value.threadLocation };
    return { ok: false, error: result.error ?? { code: "internal", reason: "internal", message: "The host answered locate_thread without a location.", retryable: false } };
  }

  async terminalClose(terminalId: string, scope?: WorkspaceFileScope) {
    const resolved = this.resolveTerminalScope(terminalId, scope);
    const result = await this.command({ type: "terminal_close", terminalId, ...resolved });
    if (result.ok) {
      this.terminalInput.delete(terminalId);
      this.terminalScopes.delete(terminalId);
    }
    return result;
  }

  /** terminal_clear (v1 terminal.clear): the host drops the terminal's buffered output and every view of it resets to
   * empty; nothing is typed into the program. */
  terminalClear(terminalId: string, scope?: WorkspaceFileScope) {
    const resolved = this.resolveTerminalScope(terminalId, scope);
    return this.command({ type: "terminal_clear", terminalId, ...resolved });
  }

  /** terminal_restart (v1 terminal.restart): the host ends the program and starts it again in the same folder at this
   * grid. The answer's `terminal` has a new id (the core never reuses one); views of the old id end with `killed`. */
  async terminalRestart(terminalId: string, grid: TerminalGrid, scope?: WorkspaceFileScope) {
    const resolved = this.resolveTerminalScope(terminalId, scope);
    const result = await this.command({ type: "terminal_restart", terminalId, ...grid, ...resolved });
    if (result.ok && result.value?.terminal && resolved.machine) {
      this.recordTerminalScope(result.value.terminal.terminalId, {
        threadId: resolved.threadId ?? result.value.terminal.threadId,
        machine: resolved.machine,
      });
    }
    return result;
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
    if (watch.subId !== null) {
      if (this.terminalSubs.delete(watch.subId)) {
        this.send({ type: "unsubscribe", subId: watch.subId });
      }
      watch.subId = null;
    }
    const { terminalId, after, grid, scope } = watch;
    const resolved = this.resolveTerminalScope(terminalId, scope);
    if (resolved.machine && !this.remotePanels) {
      if (this.remotePanelsSupported === false) {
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
    for (const watch of this.terminalWatches) {
      if (watch.terminalId === terminalId) watch.grid = grid;
    }
    this.requireTerminalConnection();
    const resolved = this.resolveTerminalScope(terminalId, scope);
    if (resolved.machine && !this.remotePanels) {
      throw new Error(this.remotePanelsOutdatedError(resolved.machine).message);
    }
    this.send({ type: "terminal_resize", terminalId, ...grid, ...resolved });
  }

  private requireTerminalConnection() {
    if (this.snapshot.connection !== "open") throw new Error("Not connected to the host.");
  }

  async writeTerminal(terminalId: string, data: string, scope?: WorkspaceFileScope) {
    if (data.length === 0) return;
    this.requireTerminalConnection();
    const resolved = this.resolveTerminalScope(terminalId, scope);
    if (resolved.machine && !this.remotePanels) {
      throw new Error(this.remotePanelsOutdatedError(resolved.machine).message);
    }
    const queued = this.terminalInput.get(terminalId);
    const chunkUnits = 32 * 1024;
    if (!queued && data.length <= chunkUnits) {
      this.send({ type: "terminal_input", terminalId, data, ...resolved });
      return;
    }
    const queue = queued ?? { tail: Promise.resolve(), pendingUnits: 0 };
    if (queue.pendingUnits + data.length > 16 * 1024 * 1024) {
      throw new Error("Too much terminal input is queued.");
    }
    this.terminalInput.set(terminalId, queue);
    queue.pendingUnits += data.length;
    const sent = queue.tail.then(async () => {
      let chunks = 0;
      for (let start = 0; start < data.length;) {
        if (this.terminalInput.get(terminalId) !== queue) {
          if (queue.overflowed) return;
          throw new Error("Terminal input was interrupted.");
        }
        let end = Math.min(start + chunkUnits, data.length);
        // Carry a high surrogate into the next frame so UTF-8 encoding preserves the character.
        if (end < data.length && data.charCodeAt(end - 1) >= 0xd800 && data.charCodeAt(end - 1) <= 0xdbff) end--;
        this.send({ type: "terminal_input", terminalId, data: data.slice(start, end), ...resolved });
        start = end;
        if (++chunks % 8 === 0 && start < data.length) {
          await new Promise<void>((resolve) => setTimeout(resolve, 0));
        }
      }
    });
    queue.tail = sent.catch(() => { /* Each caller receives its own error. Later writes stay ordered. */ });
    try {
      await sent;
    } finally {
      queue.pendingUnits -= data.length;
      if (queue.pendingUnits === 0 && this.terminalInput.get(terminalId) === queue) this.terminalInput.delete(terminalId);
    }
  }
}

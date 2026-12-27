// HostClient layer 3: thread views and history pages, VCS reads, terminal opens, remote capability getters, agent cursors and browser tab owners.
// The thread operations themselves live in @goat2/client threadCommands; this layer hands them its state and socket.
import { acquireThreadWatch, attachmentUploadUrlAnswer, attachmentUploadUrlCommand, clearAllAgentCursors, clearBrowserOwners, clearThreadAgentCursors, closeThreadView, notifyThreadAgentCursor, planReadOlder, releaseThreadWatch, requestHistoryPage, requestVcs, subscribeAgentCursor, subscribeAgentCursorReset, subscribeBrowserOwners, subscribeThreadAgentCursor, threadAgentCursor, threadAgentCursors, uploadHttpBase, vcsAnswerValue, vcsRequestFrame, withThreadTarget, type AgentCursorRegistry, type BrowserOwnerRegistry, type ThreadTarget, type VcsAnswerValue, type VcsRequestInput, type VcsRequestType } from "../threadCommands.ts";
import { dropToolOutput, emptyThread, expandFoldedTurn, foldedTurnsToLoad, releaseOlderLines, type HostState } from "../hostStore.ts";
import type { CommandBody, FrameOf } from "../wire.ts";
import { remoteThreadOp, remoteThreadOpRefusal } from "@goat2/contracts-rs";
import type { AgentCursorSnapshot, AttachmentUploadRequest, CheckpointRestoreAnswer, DiffFileContents, DiffList, DiffPatch, HostFrame, MachineRef, ThreadId } from "@goat2/contracts-rs";
import { selectPrimaryDesktopAgentCursor } from "../agentCursor.ts";
import { isRecoverableThreadViewError } from "../remoteThreadRecovery.ts";
import { type AttachmentUploadUrlAnswer, type BrowserOwnerEvent } from "../threadCommands.ts";
import { type AgentCursorFrameEvent, newId, CLOSED_THREADS_KEPT } from "../clientSharedTypes.ts";
import { HostClientCommands } from "./commands.ts";
import { readWithBusyRetry } from "../vcsReadGate.ts";

export abstract class HostClientThreads extends HostClientCommands {
  /** Where attachment bytes are POSTed: the host page's origin, or the demo host's own (C5-36). */
  get uploadHttpBase(): string | null { return uploadHttpBase(this.platform.hostHttpBase(), this.transport.uploadHttpBase); }

  async createAttachmentUploadUrl(input: { threadId?: string; attachment: AttachmentUploadRequest; clientRequestId?: string }): Promise<AttachmentUploadUrlAnswer> {
    const { clientRequestId, ...body } = input;
    return attachmentUploadUrlAnswer(await this.command(attachmentUploadUrlCommand(body), clientRequestId));
  }

  /** Subscribe to a thread while at least one view shows it. */
  watchThread(threadId: string, owner?: MachineRef): () => void {
    const first = acquireThreadWatch(this.watched, threadId);
    this.closedThreads = this.closedThreads.filter((id) => id !== threadId);
    if (first) {
      const subId = this.nextSubId("thread");
      const prev = this.snapshot.state.threads[threadId];
      let view = prev ? { ...prev, subId, caughtUp: false, subscriptionError: null, subscriptionErrorCode: null } : emptyThread(threadId, subId);
      if (this.snapshot.connection === "open") view = this.subscribeThreadView(view, owner ? { owner } : undefined);
      this.setState({ ...this.snapshot.state, threads: { ...this.snapshot.state.threads, [threadId]: view } });
      this.loadWatchedDescendants(threadId);
    }
    return () => {
      if (!releaseThreadWatch(this.watched, threadId)) return;
      this.discardStreamDrafts(threadId);
      this.remoteThreadRecovery.forget(threadId);
      this.clearBrowserOwners(threadId);
      this.clearThreadAgentCursorsInternal(threadId);
      const t = this.snapshot.state.threads[threadId];
      if (t?.subId) this.resumedSubs.delete(t.subId);
      if (t?.subId && this.snapshot.connection === "open") this.send({ type: "unsubscribe", subId: t.subId });
      if (!t) return;
      // Closed threads keep their lines (reopening is instant) for the CLOSED_THREADS_KEPT most recently closed only.
      const { closed, evicted } = closeThreadView(this.closedThreads, threadId, CLOSED_THREADS_KEPT, (id) => this.watched.has(id));
      this.closedThreads = closed;
      const threads = { ...this.snapshot.state.threads, [threadId]: { ...t, subId: null } };
      // A closed thread receives no more output; reopening resubscribes and the host resends live text from offset 0.
      this.setState(this.withoutThreads({ ...dropToolOutput(this.snapshot.state, threadId), threads }, evicted));
    };
  }

  /**
   * Drops the lines of the oldest closed threads until `keep` of them are left, for a page that gives memory back. A thread a
   * view shows stays, and so does one with history a reader loaded: its reader's place goes with releaseOlderLines first.
   * While the host is away nothing goes: it could not send the lines again.
   */
  evictClosedThreads(keep: number): void {
    const cut = this.closedThreads.length - Math.max(0, keep);
    if (this.snapshot.connection !== "open" || cut <= 0) return;
    const { threads } = this.snapshot.state;
    const evicted = this.closedThreads.slice(0, cut).filter((id) => !this.watched.has(id) && !threads[id]?.loadedOlder);
    if (evicted.length === 0) return;
    this.closedThreads = this.closedThreads.filter((id) => !evicted.includes(id));
    this.setState(this.withoutThreads(this.snapshot.state, evicted));
  }

  private withoutThreads(from: HostState, ids: readonly string[]): HostState {
    if (ids.length === 0) return from;
    let state = from;
    const threads = { ...from.threads };
    for (const id of ids) {
      this.discardStreamDrafts(id);
      delete threads[id];
      state = dropToolOutput(state, id);
    }
    return { ...state, threads };
  }

  /**
   * Drops the older lines a reader had loaded, once nobody reads them (hostStore.ts). "loading" while a page of them is on
   * its way: nothing was dropped, and the caller asks again later. "none" when there was nothing to drop.
   */
  releaseOlderLines(threadId: string): "released" | "loading" | "none" {
    this.flushStreamDrafts();
    const next = releaseOlderLines(this.snapshot.state, threadId);
    if (next !== this.snapshot.state) {
      this.setState(next);
      return "released";
    }
    const view = next.threads[threadId];
    // The first page a reader asks for is on its way before any older line is held.
    return view && (view.loadedOlder || view.pageReqId !== null || view.backfillReqId != null) ? "loading" : "none";
  }

  retryThreadView(threadId: string): void {
    const view = this.snapshot.state.threads[threadId];
    if (!view?.subId || this.snapshot.connection !== "open") return;
    // An unreachable machine's view resumes from its cursor with its lines kept, and its backoff starts over.
    if (isRecoverableThreadViewError(view.subscriptionErrorCode)) {
      this.remoteThreadRecovery.forget(threadId);
      this.resumeRemoteThreadView(threadId);
      return;
    }
    this.clearBrowserOwners(threadId);
    this.discardStreamDrafts(threadId);
    this.send({ type: "unsubscribe", subId: view.subId });
    const fresh = { ...emptyThread(threadId, this.nextSubId("thread")), resetCount: view.resetCount + 1 };
    const next = this.subscribeThreadView(fresh);
    this.setState({ ...this.snapshot.state, threads: { ...this.snapshot.state.threads, [threadId]: next } });
  }

  /** A watched view whose machine could not be reached subscribes again from its cursor: its lines stay on screen and
   * the error stays until the host catches it up (remoteThreadRecovery.ts). */
  protected resumeRemoteThreadView(threadId: string): void {
    this.flushStreamDrafts();
    const view = this.snapshot.state.threads[threadId];
    if (!view?.subId || !this.watched.has(threadId) || this.snapshot.connection !== "open" || !isRecoverableThreadViewError(view.subscriptionErrorCode)) {
      this.remoteThreadRecovery.forget(threadId);
      return;
    }
    this.clearBrowserOwners(threadId);
    this.resumedSubs.delete(view.subId);
    this.send({ type: "unsubscribe", subId: view.subId });
    const next = this.subscribeThreadView({ ...view, subId: this.nextSubId("thread"), caughtUp: false, pageReqId: null }, { keep: true });
    this.setState({ ...this.snapshot.state, threads: { ...this.snapshot.state.threads, [threadId]: next } });
  }

  /** A detached history page, isolated from transcript scroll-back. */
  readAgentHistoryPage(threadId: string, before: number, limit = 256) {
    return requestHistoryPage({
      connected: this.snapshot.connection === "open", pending: this.agentPages, send: this.sendFrame,
      timers: this.timers, cancelGraceMs: this.commandTimeoutMs, newId, machineOf: (key) => this.snapshot.state.cards[key]?.machine,
    }, threadId, before, limit);
  }

  /** Host-side single-thread find (`Cmd+F`): returns compact match coordinates without paging JSONL. */
  findInThread(
    threadKey: string,
    query: string,
    options?: {
      readonly includeInherited?: boolean;
      readonly signal?: {
        readonly aborted: boolean;
        addEventListener(type: "abort", listener: () => void, opts?: { readonly once?: boolean }): void;
        removeEventListener(type: "abort", listener: () => void): void;
      };
    },
  ): Promise<FrameOf<HostFrame, "thread_find_matches">> {
    const fail = (code: string) => Object.assign(new Error(code), { code });
    if (this.snapshot.connection !== "open") return Promise.reject(fail("disconnected"));
    if (this.hostFlags.threadFindSupported === false) return Promise.reject(fail("unsupported"));
    const sig = options?.signal;
    if (sig?.aborted) return Promise.reject(fail("aborted"));
    const target = this.resolveThreadTarget(threadKey, this.snapshot.state.cards[threadKey]?.machine);
    const reqId = newId();
    return new Promise((resolve, reject) => {
      const finish = (err?: unknown) => {
        const e = this.threadFinds.get(reqId);
        if (!e) return;
        this.threadFinds.delete(reqId);
        this.timers.clearTimeout(e.timer);
        sig?.removeEventListener("abort", onAbort);
        if (err !== undefined) reject(err instanceof Error ? err : new Error(String(err)));
      };
      const onAbort = () => finish(fail("aborted"));
      const timer = this.timers.setTimeout(() => finish(fail("timeout")), this.commandTimeoutMs);
      this.threadFinds.set(reqId, {
        resolve: (f) => { sig?.removeEventListener("abort", onAbort); resolve(f); },
        reject: (e) => { sig?.removeEventListener("abort", onAbort); reject(e); },
        timer,
      });
      sig?.addEventListener("abort", onAbort, { once: true });
      try {
        this.send({ type: "find_in_thread", reqId, threadId: target.threadId, ...(target.machine ? { machine: target.machine } : {}), query, ...(options?.includeInherited ? { includeInherited: true } : {}) });
      } catch (e) { finish(e); }
    });
  }

  /** Scroll-back: one page of older lines. */
  readOlder(threadId: string, limit = 50) {
    const t = this.snapshot.state.threads[threadId];
    if (!t || this.snapshot.connection !== "open") return;
    const plan = planReadOlder({ thread: t, threadId, machine: this.snapshot.state.cards[threadId]?.machine, reqId: newId(), limit });
    if (!plan) return;
    const next = plan.kind === "unavailable"
      ? { ...t, pageReqId: null, pageBeforeSeq: undefined, pageError: plan.error }
      : { ...t, pageReqId: plan.frame.reqId, pageBeforeSeq: plan.cursor ? undefined : plan.frame.before, pageCursor: plan.cursor, pageError: null, ...(t.inherited ? { inheritedStatus: "loading" as const } : {}) };
    this.setState({ ...this.snapshot.state, threads: { ...this.snapshot.state.threads, [threadId]: next } });
    if (plan.kind === "send") this.send(plan.frame);
  }

  /**
   * Loads the work of a settled turn the host's replay folded (Perf-R6a), page by page, into the thread's lines; a retry
   * after a failed page reads on from where it stopped. A turn that is not folded, or already loading, sends nothing.
   */
  expandFoldedTurn(threadId: string, runId: string): void {
    if (this.snapshot.connection !== "open") return;
    const plan = expandFoldedTurn(this.snapshot.state, threadId, runId, newId());
    if (!plan) return;
    this.setState(plan.state);
    this.send(plan.frame);
  }

  /**
   * More of the thread for find (Perf-R6a): the work of every turn the host's replay folded that is not loading yet (it
   * lies inside the loaded range), together with one older page, so matches in either show after one round trip.
   * Callers keep one stable reference to it, so find asks again only when its loading state changes.
   */
  readOlderForFind(threadId: string): void {
    const view = this.snapshot.state.threads[threadId];
    if (!view) return;
    for (const runId of foldedTurnsToLoad(view)) this.expandFoldedTurn(threadId, runId);
    this.readOlder(threadId);
  }

  /** Commits authored in a thread or one of its turns. */
  vcsCommits(input: VcsRequestInput<"vcs_commits">): Promise<VcsAnswerValue<"vcs_commits">> { return this.vcsRead("vcs_commits", input); }

  /** A thread's Changes tab list for one scope, without patches (lane P3-D, `vcs_diff`). */
  vcsDiff(input: VcsRequestInput<"vcs_diff">): Promise<DiffList> { return this.vcsRead("vcs_diff", input); }

  /** The patch of some files between two commits a `vcs_diff` answer named (lane P3-D, `vcs_patch`). */
  vcsPatch(input: VcsRequestInput<"vcs_patch">): Promise<DiffPatch> { return this.vcsRead("vcs_patch", input); }

  /** Full old/new text blobs of one file between two commits a `vcs_diff` answer named (`vcs_diff_file_contents`). */
  vcsDiffFileContents(input: VcsRequestInput<"vcs_diff_file_contents">): Promise<DiffFileContents> { return this.vcsRead("vcs_diff_file_contents", input); }

  /** Plans (`dryRun: true`, writes nothing) or applies restoring a thread's files to a checkpoint (`checkpoint_restore`,
   * part 2-02 §3.1). A thread on another machine needs a host with remoteConversationBranching; without it nothing is sent. */
  checkpointRestore(input: VcsRequestInput<"checkpoint_restore">): Promise<CheckpointRestoreAnswer> { return this.checkpointRequest("checkpoint_restore", input); }

  /** Brings back the files a checkpoint restore replaced (`checkpoint_redo`, part 2-02 §3.2); answers a new redoId. */
  checkpointRedo(input: VcsRequestInput<"checkpoint_redo">): Promise<CheckpointRestoreAnswer> { return this.checkpointRequest("checkpoint_redo", input); }

  /** host_status checkpointRestorePlan: this host answers checkpoint_restore and checkpoint_redo. */
  checkpointRestorePlan(): boolean | null { return this.hostFlags.checkpointRestorePlanSupported; }

  private checkpointRequest<T extends "checkpoint_restore" | "checkpoint_redo">(type: T, input: VcsRequestInput<T>): Promise<VcsAnswerValue<T>> {
    const { machine } = this.resolveThreadTarget(input.threadId, input.machine);
    const op = remoteThreadOp(type, this.remoteHostCapabilities());
    if (machine && op?.remote === "unsupported") return Promise.reject(new Error(remoteThreadOpRefusal(op, machine.name || machine.nodeId)));
    // Large restores hash, store and rename many files; allow more than the 30 s diff-read timeout. Another machine is
    // dialed first (30 s) and then has 120 s of its own.
    return this.vcsRead(type, input, Math.max(this.vcsTimeoutMs, machine ? 165_000 : 120_000));
  }

  /** Every diff read waits its turn in the gate of the machine that serves it and is asked again while that machine
   * answers busy (#5672); each attempt is a new request, sent only if the connection is open then. */
  private vcsRead<T extends VcsRequestType>(type: T, input: VcsRequestInput<T>, timeoutMs = this.vcsTimeoutMs): Promise<VcsAnswerValue<T>> {
    const scope = input as { readonly threadId: string; readonly machine?: MachineRef };
    const target = this.resolveThreadTarget(scope.threadId, scope.machine);
    return readWithBusyRetry(this.vcsReads.for(target.machine?.nodeId), this.timers, async () => {
      const frame = vcsRequestFrame(type, input, target, newId());
      const answer = await requestVcs({
        connected: this.snapshot.connection === "open", remotePanels: this.hostFlags.remotePanels,
        remotePanelsOutdatedMessage: (machine) => this.remotePanelsOutdatedError(machine).message,
        pending: this.vcsPending, send: (f) => this.send(f), timers: this.timers, timeoutMs,
      }, frame);
      return vcsAnswerValue(type, answer);
    });
  }

  async terminalOpen(input: Omit<CommandBody<"terminal_open">, "type">) {
    const target = this.resolveThreadTarget(input.threadId, input.machine);
    return this.recordOpenedTerminal(await this.command(withThreadTarget({ type: "terminal_open" as const, ...input }, target)), target);
  }

  /** P3-T TUI hand-off: the thread's native session in its own CLI (`codex resume` / `claude --resume`), as a GOAT
   * terminal of the thread. The host refuses while a run or queued work is active, without a native session, for other
   * engines and while that session's TUI is already open; while the TUI is open it refuses the thread's sends. */
  async terminalOpenTui(input: Omit<CommandBody<"terminal_open_tui">, "type">) {
    const target = this.resolveThreadTarget(input.threadId, input.machine);
    return this.recordOpenedTerminal(await this.command(withThreadTarget({ type: "terminal_open_tui" as const, ...input }, target)), target);
  }

  private recordOpenedTerminal<R extends { readonly ok: boolean; readonly value?: { readonly terminal?: { readonly terminalId: string } | null } | null }>(result: R, target: ThreadTarget): R {
    if (result.ok && result.value?.terminal) this.recordTerminalScope(result.value.terminal.terminalId, target);
    return result;
  }

  // Host capabilities read from host_status (fields documented in state.ts); null while no status has arrived.
  /** host_status remoteMarkRead: false on an older host that would mark a same-id local thread instead. */
  remoteMarkRead(): boolean | null { return this.hostFlags.remoteMarkReadSupported; }
  /** host_status markReadMany: one command marks many threads of one machine. */
  markReadMany(): boolean { return this.hostFlags.markReadMany; }
  /** host_status readAttended: a read made by an open window can say that nobody was there. */
  readAttended(): boolean { return this.hostFlags.readAttended; }
  /** host_status remoteThreadCommands: change_thread, queue edits, rename, settle/snooze/pin (REMOTE_THREAD_OPS). */
  remoteThreadCommands(): boolean | null { return this.hostFlags.remoteThreadCommandsSupported; }
  /** host_status remoteSkills: a remote thread's skills are read from its machine. */
  remoteSkills(): boolean | null { return this.hostFlags.remoteSkillsSupported; }
  /** host_status remoteSkillsMcp: a remote machine's global skills (threadless rescan_global_skills). */
  remoteSkillsMcp(): boolean { return this.hostFlags.remoteSkillsMcp; }
  /** host_status remoteSideChatFork (GOAT 1: SideChatSurface.tsx:92-105, useForkThread.ts:80-82 @ 916b5ccc1b2). */
  remoteSideChatFork(): boolean | null { return this.hostFlags.remoteSideChatForkSupported; }
  /** host_status remoteMoreThreadCommands: pinned reorder and held-turn stop. */
  remoteMoreThreadCommands(): boolean | null { return this.hostFlags.remoteMoreThreadCommandsSupported; }
  /** host_status remoteWorktreeScripts: Approve & Run of a setup script or Git hook. */
  remoteWorktreeScripts(): boolean | null { return this.hostFlags.remoteWorktreeScriptsSupported; }
  /** host_status remoteDeleteArchive: delete_thread / archive_thread. */
  remoteDeleteArchive(): boolean | null { return this.hostFlags.remoteDeleteArchiveSupported; }
  /** host_status checkpointRevertMarkers: vcs_diff marks checkpoint-reverted turns. */
  checkpointRevertMarkers(): boolean | null { return this.hostFlags.checkpointRevertMarkersSupported; }
  /** host_status decisionFreeText: the dock and the inbox offer "write your own answer" beside the options. */
  decisionFreeText(): boolean | null { return this.hostFlags.decisionFreeTextSupported; }
  /** host_status.softDeleteReceipts: false when delete is permanent, true for the 7-day Recently deleted list. */
  softDeleteReceipts(): boolean | null { return this.hostFlags.softDeleteReceipts; }
  /** host_status.botChatTabs (#4246): whether this host runs bot chat tabs; false before a status. */
  botChatTabs(): boolean { return this.hostFlags.botChatTabs; }
  /** host_status.conversationBranching: in-thread conversation rewind and < 1/2 > turn branching. */
  conversationBranching(): boolean | null { return this.hostFlags.conversationBranchingSupported; }
  /** host_status.multiAccountSettings: the host keeps each provider's default account, order and pauses and takes
   * patch_provider_accounts; null before a status, false from an older host. */
  multiAccountSettings(): boolean | null { return this.hostFlags.multiAccountSettingsSupported; }

  /** host_status.remoteConversationBranching: rewind, branch switch and file restore of a thread on another machine. */
  remoteConversationBranching(): boolean | null { return this.hostFlags.remoteConversationBranchingSupported; }

  /** Rewind the thread before `targetRunId` (optionally restoring workspace files and/or sending an edited prompt). */
  async rewindBranch(input: Omit<CommandBody<"rewind_branch">, "type">, clientRequestId?: string) {
    const target = this.resolveThreadTarget(input.threadId, input.machine);
    // A host without quotes refuses the frame that names the edited message, and has no quote to keep.
    const { editedInputId, ...rest } = input;
    const body = editedInputId && this.hostFlags.quotedReplySupported === true ? { ...rest, editedInputId } : rest;
    return this.command(withThreadTarget({ type: "rewind_branch" as const, ...body }, target), clientRequestId);
  }

  /** Switch a branched thread's active head to the most recently active leaf under `targetRunId`. */
  async switchBranch(input: Omit<CommandBody<"switch_branch">, "type">, clientRequestId?: string) {
    const target = this.resolveThreadTarget(input.threadId, input.machine);
    return this.command(withThreadTarget({ type: "switch_branch" as const, ...input }, target), clientRequestId);
  }

  private get cursorRegistry(): AgentCursorRegistry<AgentCursorFrameEvent> {
    return {
      watchers: this.agentCursorWatchers, resetWatchers: this.agentCursorResetWatchers, last: this.lastAgentCursors,
      byThread: this.threadAgentCursors, threadWatchers: this.threadAgentCursorWatchers,
    };
  }

  protected get browserOwnerRegistry(): BrowserOwnerRegistry {
    return { watchers: this.browserOwnerWatchers, owners: this.browserOwners, ready: this.browserOwnersReady, unreadable: this.browserOwnersUnreadable };
  }

  /** Subscribes to live agent_cursor frames without causing HostSnapshot re-renders. */
  subscribeAgentCursor(listener: (event: AgentCursorFrameEvent) => void, onReset?: () => void): () => void { return subscribeAgentCursor(this.cursorRegistry, listener, onReset); }
  subscribeBrowserOwners(listener: (event: BrowserOwnerEvent) => void): () => void { return subscribeBrowserOwners(this.browserOwnerRegistry, listener, (threadId) => this.snapshot.state.threads[threadId]?.subId); }
  protected clearBrowserOwners(threadId: string | null): void { clearBrowserOwners(this.browserOwnerRegistry, threadId); }
  /** Subscribes to cursor reset events (threadId on thread reset/unwatch, null on disconnect/close). */
  subscribeAgentCursorReset(listener: (threadId: ThreadId | null) => void): () => void { return subscribeAgentCursorReset(this.cursorRegistry, listener); }
  /** All active per-target cursor snapshots for a watched thread (oldest -> most recently updated). */
  getThreadAgentCursors(threadId: string): readonly AgentCursorSnapshot[] { return threadAgentCursors(this.cursorRegistry, threadId); }

  /** Highest-priority active desktop Computer Use cursor for a watched thread, ignoring browser tab cursors. */
  getThreadDesktopAgentCursor(threadId: string): AgentCursorSnapshot | null {
    const byTarget = this.threadAgentCursors.get(threadId);
    return byTarget && byTarget.size > 0 ? selectPrimaryDesktopAgentCursor(byTarget.values()) : null;
  }

  /** Latest active cursor snapshot for a watched thread (outside HostSnapshot). */
  getThreadAgentCursor(threadId: string, targetId?: string): AgentCursorSnapshot | null { return threadAgentCursor(this.cursorRegistry, threadId, targetId, selectPrimaryDesktopAgentCursor); }
  /** Subscribes to cursor updates for a single thread without waking other threads or HostSnapshot subscribers. */
  subscribeThreadAgentCursor(threadId: string, listener: () => void): () => void { return subscribeThreadAgentCursor(this.cursorRegistry, threadId, listener); }
  /** Clears active cursor state for one thread and notifies dedicated cursor subscribers. */
  clearThreadAgentCursor(threadId: string): void { this.clearThreadAgentCursorsInternal(threadId); }
  protected notifyThreadAgentCursor(threadId: string): void { notifyThreadAgentCursor(this.cursorRegistry, threadId); }
  protected clearThreadAgentCursorsInternal(threadId: string): void { clearThreadAgentCursors(this.cursorRegistry, threadId); }
  protected clearAllAgentCursorsInternal(): void { clearAllAgentCursors(this.cursorRegistry); }
}

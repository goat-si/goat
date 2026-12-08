// HostClient layer 3: thread views and history pages, VCS reads, terminal opens, remote capability getters, agent cursors and browser tab owners.
import { threadKeyParts } from "../threadIdentity.ts";
import { dropToolOutput, emptyThread } from "../store.ts";
import type { ClientFrame, CommandBody, DiffFileContents, DiffList, DiffPatch, FrameOf, HostFrame, ThreadId } from "../wire.ts";
import type { AgentCursorSnapshot, AttachmentUploadRequest } from "@goat2/contracts-rs";
import { hostHttpBase } from "../hostHttpBase.ts";
import { selectPrimaryDesktopAgentCursor } from "../agentCursor.ts";
import { type AttachmentUploadUrlAnswer, type AgentCursorFrameEvent, type BrowserOwnerEvent, type VcsAnswer, newId, CLOSED_THREADS_KEPT } from "./shared.ts";
import { HostClientCommands } from "./commands.ts";

export abstract class HostClientThreads extends HostClientCommands {
  /** Where attachment bytes are POSTed: the host page's origin, or the demo host's own (C5-36). */
  get uploadHttpBase(): string | null { return hostHttpBase() ?? this.transport.uploadHttpBase ?? null; }

  async createAttachmentUploadUrl(input: { threadId?: string; attachment: AttachmentUploadRequest; clientRequestId?: string }): Promise<AttachmentUploadUrlAnswer> {
    const { threadId, attachment, clientRequestId } = input;
    const result = await this.command({ type: "create_attachment_upload_url", ...(threadId === undefined ? {} : { threadId }), attachment }, clientRequestId);
    if (!result.ok) return { ok: false, kind: result.error?.reason === "not_available" ? "unavailable" : "failed", ...(result.error ? { error: result.error } : {}) };
    if (!result.value?.attachmentUpload) return { ok: false, kind: "failed" };
    return { ok: true, value: result.value.attachmentUpload };
  }

  /** Subscribe to a thread while at least one view shows it. */
  watchThread(threadId: string): () => void {
    const n = this.watched.get(threadId) ?? 0;
    this.watched.set(threadId, n + 1);
    this.closedThreads = this.closedThreads.filter((id) => id !== threadId);
    if (n === 0) {
      const subId = `thread-${++this.subCounter}`;
      const prev = this.snapshot.state.threads[threadId];
      let view = prev ? { ...prev, subId, caughtUp: false, subscriptionError: null, subscriptionErrorCode: null } : emptyThread(threadId, subId);
      if (this.snapshot.connection === "open") view = this.subscribeThreadView(view);
      this.setState({ ...this.snapshot.state, threads: { ...this.snapshot.state.threads, [threadId]: view } });
    }
    return () => {
      const m = (this.watched.get(threadId) ?? 1) - 1;
      if (m > 0) { this.watched.set(threadId, m); return; }
      this.watched.delete(threadId);
      this.clearBrowserOwners(threadId);
      this.clearThreadAgentCursorsInternal(threadId);
      const t = this.snapshot.state.threads[threadId];
      if (t?.subId && this.snapshot.connection === "open") this.send({ type: "unsubscribe", subId: t.subId });
      if (!t) return;
      // Closed threads keep their lines (reopening is instant) for the CLOSED_THREADS_KEPT most recently closed only.
      this.closedThreads = [...this.closedThreads.filter((id) => id !== threadId), threadId];
      const threads = { ...this.snapshot.state.threads, [threadId]: { ...t, subId: null } };
      // A closed thread receives no more output; reopening resubscribes and the host resends live text from offset 0.
      let state = dropToolOutput(this.snapshot.state, threadId);
      while (this.closedThreads.length > CLOSED_THREADS_KEPT) {
        const evicted = this.closedThreads.shift()!;
        if (!this.watched.has(evicted)) { delete threads[evicted]; state = dropToolOutput(state, evicted); }
      }
      this.setState({ ...state, threads });
    };
  }

  retryThreadView(threadId: string): void {
    const view = this.snapshot.state.threads[threadId];
    if (!view?.subId || this.snapshot.connection !== "open") return;
    this.clearBrowserOwners(threadId);
    this.send({ type: "unsubscribe", subId: view.subId });
    const fresh = { ...emptyThread(threadId, `thread-${++this.subCounter}`), resetCount: view.resetCount + 1 };
    const next = this.subscribeThreadView(fresh);
    this.setState({ ...this.snapshot.state, threads: { ...this.snapshot.state.threads, [threadId]: next } });
  }

  /** A detached history page, isolated from transcript scroll-back. */
  readAgentHistoryPage(threadId: string, before: number, limit = 256) {
    if (this.snapshot.connection !== "open") throw new Error("Not connected to the host.");
    if (!Number.isInteger(before) || before < 1 || !Number.isInteger(limit) || limit < 1 || limit > 256) throw new Error("Invalid history page bounds.");
    const reqId = newId();
    let waiter!: { resolve: ((page: FrameOf<HostFrame, "page">) => void) | null; reject: ((error: Error) => void) | null; timer?: ReturnType<typeof setTimeout> };
    const promise = new Promise<FrameOf<HostFrame, "page">>((resolve, reject) => {
      waiter = { resolve, reject };
      this.agentPages.set(reqId, waiter);
    });
    const parts = threadKeyParts(threadId);
    const machine = parts ? this.snapshot.state.cards[threadId]?.machine : undefined;
    if (parts && !machine) { this.agentPages.delete(reqId); throw new Error("Remote machine is unavailable."); }
    try { this.send({ type: "read_page", reqId, threadId: parts?.threadId ?? threadId, before, limit, ...(machine ? { machine } : {}) }); }
    catch (error) { this.agentPages.delete(reqId); throw error; }
    return { promise, cancel: () => {
      if (!waiter.reject || this.agentPages.get(reqId) !== waiter) return;
      waiter.reject(new Error("Agent history request cancelled."));
      waiter.resolve = null; waiter.reject = null;
      waiter.timer = setTimeout(() => this.agentPages.delete(reqId), this.commandTimeoutMs);
    } };
  }

  /** Scroll-back: one page of older lines. */
  readOlder(threadId: string, limit = 50) {
    const t = this.snapshot.state.threads[threadId];
    if (!t || !t.hasOlder || t.pageReqId || this.snapshot.connection !== "open") return;
    const before = t.lines[0]?.seq ?? 1;
    const reqId = newId();
    const cursor = !t.childHasOlder ? t.inherited?.nextCursor : undefined;
    this.setState({ ...this.snapshot.state, threads: { ...this.snapshot.state.threads, [threadId]: { ...t, pageReqId: reqId, pageCursor: cursor, pageError: null, ...(t.inherited ? { inheritedStatus: "loading" as const } : {}) } } });
    const parts = threadKeyParts(threadId);
    const machine = parts ? this.snapshot.state.cards[threadId]?.machine : undefined;
    if (parts && !machine) {
      this.setState({ ...this.snapshot.state, threads: { ...this.snapshot.state.threads, [threadId]: { ...t, pageReqId: null, pageError: "Remote machine is unavailable." } } });
      return;
    }
    this.send({ type: "read_page", reqId, threadId: parts?.threadId ?? threadId, before, limit, includeInherited: true, ...(cursor ? { inheritedCursor: cursor } : {}), ...(machine ? { machine } : {}) });
  }

  /** Commits authored in a thread or one of its turns. */
  async vcsCommits(input: Omit<FrameOf<ClientFrame, "vcs_commits">, "type" | "reqId">): Promise<FrameOf<HostFrame, "vcs_commits">["list"]> {
    const target = this.resolveThreadTarget(input.threadId, input.machine);
    const frame = await this.vcsRequest({
      type: "vcs_commits", reqId: newId(), ...input,
      threadId: target.threadId,
      ...(target.machine ? { machine: target.machine } : {}),
    });
    if (frame.type !== "vcs_commits") throw new Error("The host answered with the wrong frame.");
    return frame.list;
  }

  /** A thread's Changes tab list for one scope, without patches (lane P3-D, `vcs_diff`). */
  async vcsDiff(input: Omit<FrameOf<ClientFrame, "vcs_diff">, "type" | "reqId">): Promise<DiffList> {
    const target = this.resolveThreadTarget(input.threadId, input.machine);
    const frame = await this.vcsRequest({
      type: "vcs_diff",
      reqId: newId(),
      ...input,
      threadId: target.threadId,
      ...(target.machine ? { machine: target.machine } : {}),
    });
    if (frame.type !== "vcs_diff") throw new Error("The host answered with the wrong frame.");
    return frame.diff;
  }

  /** The patch of some files between two commits a `vcs_diff` answer named (lane P3-D, `vcs_patch`). */
  async vcsPatch(input: Omit<FrameOf<ClientFrame, "vcs_patch">, "type" | "reqId">): Promise<DiffPatch> {
    const target = this.resolveThreadTarget(input.threadId, input.machine);
    const frame = await this.vcsRequest({
      type: "vcs_patch",
      reqId: newId(),
      ...input,
      threadId: target.threadId,
      ...(target.machine ? { machine: target.machine } : {}),
    });
    if (frame.type !== "vcs_patch") throw new Error("The host answered with the wrong frame.");
    return frame.patch;
  }

  /** Full old/new text blobs of one file between two commits a `vcs_diff` answer named (`vcs_diff_file_contents`). */
  async vcsDiffFileContents(
    input: Omit<FrameOf<ClientFrame, "vcs_diff_file_contents">, "type" | "reqId">,
  ): Promise<DiffFileContents> {
    const target = this.resolveThreadTarget(input.threadId, input.machine);
    const frame = await this.vcsRequest({
      type: "vcs_diff_file_contents",
      reqId: newId(),
      ...input,
      threadId: target.threadId,
      ...(target.machine ? { machine: target.machine } : {}),
    });
    if (frame.type !== "vcs_diff_file_contents") {
      throw new Error("The host answered with the wrong frame.");
    }
    return frame.contents;
  }

  private vcsRequest(
    frame: FrameOf<ClientFrame, "vcs_commits" | "vcs_diff" | "vcs_patch" | "vcs_diff_file_contents">,
  ): Promise<VcsAnswer> {
    if (this.snapshot.connection !== "open") return Promise.reject(new Error("Not connected to the host."));
    if (frame.machine && !this.remotePanels) {
      return Promise.reject(new Error(this.remotePanelsOutdatedError(frame.machine).message));
    }
    return new Promise((resolve, reject) => {
      const timer = setTimeout(() => {
        if (!this.vcsPending.delete(frame.reqId)) return;
        reject(new Error("Timed out waiting for diff response from the host."));
      }, this.vcsTimeoutMs);
      this.vcsPending.set(frame.reqId, { resolve, reject, timer });
      try {
        this.send(frame);
      } catch (error) {
        if (this.vcsPending.delete(frame.reqId)) clearTimeout(timer);
        reject(error instanceof Error ? error : new Error(String(error)));
      }
    });
  }

  async terminalOpen(input: Omit<CommandBody<"terminal_open">, "type">) {
    const target = this.resolveThreadTarget(input.threadId, input.machine);
    const result = await this.command({
      type: "terminal_open",
      ...input,
      threadId: target.threadId,
      ...(target.machine ? { machine: target.machine } : {}),
    });
    if (result.ok && result.value?.terminal) {
      this.recordTerminalScope(result.value.terminal.terminalId, target);
    }
    return result;
  }

  /** P3-T TUI hand-off: the thread's native session in its own CLI (`codex resume` / `claude --resume`), as a GOAT
   * terminal of the thread. The host refuses while a run or queued work is active, without a native session, for other
   * engines and while that session's TUI is already open; while the TUI is open it refuses the thread's sends. */
  async terminalOpenTui(input: Omit<CommandBody<"terminal_open_tui">, "type">) {
    const target = this.resolveThreadTarget(input.threadId, input.machine);
    const result = await this.command({
      type: "terminal_open_tui",
      ...input,
      threadId: target.threadId,
      ...(target.machine ? { machine: target.machine } : {}),
    });
    if (result.ok && result.value?.terminal) {
      this.recordTerminalScope(result.value.terminal.terminalId, target);
    }
    return result;
  }

  /**
   * Whether this host forwards a remote thread's mark_read to its machine: true, false (an older host that would
   * ignore the machine and mark a same-id local thread), or null while no host status has arrived.
   */
  remoteMarkRead(): boolean | null {
    return this.remoteMarkReadSupported;
  }

  /**
   * Whether this host forwards change_thread, queue edits, rename, settle/snooze/pin and the other thread commands
   * of REMOTE_THREAD_OPS (since "remoteThreadCommands") to a remote thread's machine; null before a host status.
   */
  remoteThreadCommands(): boolean | null {
    return this.remoteThreadCommandsSupported;
  }

  /** Whether this host reads a remote thread's skills from its machine (host_status remoteSkills); null before a status. */
  remoteSkills(): boolean | null {
    return this.remoteSkillsSupported;
  }

  /**
   * Whether this host forwards a side chat start and fork_thread of a remote thread to its machine, which creates
   * them there (host_status remoteSideChatFork; GOAT 1 creates both in the thread's own environment,
   * SideChatSurface.tsx:92-105, useForkThread.ts:80-82 @ 916b5ccc1b2); null before a host status.
   */
  remoteSideChatFork(): boolean | null {
    return this.remoteSideChatForkSupported;
  }

  /** Whether this host forwards a remote thread's pinned reorder and held-turn stop to its machine
   * (host_status remoteMoreThreadCommands); null before a host status. */
  remoteMoreThreadCommands(): boolean | null {
    return this.remoteMoreThreadCommandsSupported;
  }

  /** Whether this host forwards Approve & Run of a remote thread's setup script or Git hook to its machine
   * (host_status remoteWorktreeScripts); null before a host status. */
  remoteWorktreeScripts(): boolean | null {
    return this.remoteWorktreeScriptsSupported;
  }

  /** Whether this host forwards delete_thread / archive_thread of a remote thread to its machine
   * (host_status remoteDeleteArchive); null before a host status. */
  remoteDeleteArchive(): boolean | null {
    return this.remoteDeleteArchiveSupported;
  }

  /** Whether this host marks checkpoint-reverted turns in vcs_diff (host_status checkpointRevertMarkers); null before a status. */
  checkpointRevertMarkers(): boolean | null {
    return this.checkpointRevertMarkersSupported;
  }

  /**
   * Whether this host takes a typed answer to a durable decision (host_status decisionFreeText): the dock and the inbox
   * then offer "write your own answer" beside the options. null before a host status.
   */
  decisionFreeText(): boolean | null {
    return this.decisionFreeTextSupported;
  }

  /**
   * The connected host's `host_status.softDeleteReceipts`: false when its delete is permanent (the delete dialog says
   * so), true for the 7-day Recently deleted list, null while no status has arrived or from a host before the field.
   */
  softDeleteReceipts(): boolean | null {
    return this.softDeleteReceiptsValue;
  }

  /** host_status.botChatTabs (#4246): whether this host runs bot chat tabs; false before a status. */
  botChatTabs(): boolean {
    return this.botChatTabsValue;
  }

  /**
   * delete_thread / archive_thread on a thread of another machine leave with that machine named, so the host forwards
   * them (GOAT 1 addresses both to the thread's own environment, useThreadActionMenu.ts:346 @ 916b5ccc1b2); a host that
   * does not forward them is refused here with an update message instead of acting on a same-id local thread.
   */
  /** Subscribes to live agent_cursor frames without causing HostSnapshot re-renders. */
  subscribeAgentCursor(
    listener: (event: AgentCursorFrameEvent) => void,
    onReset?: () => void,
  ): () => void {
    this.agentCursorWatchers.add(listener);
    if (onReset) this.agentCursorResetWatchers.add(onReset);
    for (const event of this.lastAgentCursors.values()) listener(event);
    return () => {
      this.agentCursorWatchers.delete(listener);
      if (onReset) this.agentCursorResetWatchers.delete(onReset);
    };
  }

  subscribeBrowserOwners(listener: (event: BrowserOwnerEvent) => void): () => void {
    this.browserOwnerWatchers.add(listener);
    // A listener can outlive its previous subscription state while detached. Fence it before
    // replaying records whose host epoch is not known until the replay marker arrives.
    listener({ type: "browser_tab_owners_reset", threadId: null });
    for (const [threadId, owners] of this.browserOwners) {
      for (const owner of owners.values()) listener(owner);
      if (this.browserOwnersReady.has(threadId)) {
        const subId = this.snapshot.state.threads[threadId]?.subId;
        const ownerEpoch = this.browserOwnersReady.get(threadId);
        if (subId) listener({ type: "browser_tab_owners_caught_up", subId, threadId, ...(ownerEpoch ? { ownerEpoch } : {}) });
      }
    }
    return () => this.browserOwnerWatchers.delete(listener);
  }

  protected clearBrowserOwners(threadId: string | null): void {
    if (threadId === null) { this.browserOwners.clear(); this.browserOwnersReady.clear(); }
    else { this.browserOwners.delete(threadId); this.browserOwnersReady.delete(threadId); }
    for (const listener of [...this.browserOwnerWatchers]) listener({ type: "browser_tab_owners_reset", threadId });
  }

  /** Subscribes to cursor reset events (threadId on thread reset/unwatch, null on disconnect/close). */
  subscribeAgentCursorReset(listener: (threadId: ThreadId | null) => void): () => void {
    this.agentCursorResetWatchers.add(listener);
    return () => {
      this.agentCursorResetWatchers.delete(listener);
    };
  }

  /** All active per-target cursor snapshots for a watched thread (oldest -> most recently updated). */
  getThreadAgentCursors(threadId: string): readonly AgentCursorSnapshot[] {
    const byTarget = this.threadAgentCursors.get(threadId);
    return byTarget ? [...byTarget.values()] : [];
  }

  /** Highest-priority active desktop Computer Use cursor for a watched thread, ignoring browser tab cursors. */
  getThreadDesktopAgentCursor(threadId: string): AgentCursorSnapshot | null {
    const byTarget = this.threadAgentCursors.get(threadId);
    if (!byTarget || byTarget.size === 0) return null;
    return selectPrimaryDesktopAgentCursor(byTarget.values());
  }

  /** Latest active cursor snapshot for a watched thread (outside HostSnapshot). */
  getThreadAgentCursor(threadId: string, targetId?: string): AgentCursorSnapshot | null {
    const byTarget = this.threadAgentCursors.get(threadId);
    if (!byTarget || byTarget.size === 0) return null;
    if (targetId !== undefined) return byTarget.get(targetId) ?? null;
    const desktop = selectPrimaryDesktopAgentCursor(byTarget.values());
    if (desktop !== null) return desktop;
    let latest: AgentCursorSnapshot | null = null;
    for (const snapshot of byTarget.values()) latest = snapshot;
    return latest;
  }

  /** Subscribes to cursor updates for a single thread without waking other threads or HostSnapshot subscribers. */
  subscribeThreadAgentCursor(threadId: string, listener: () => void): () => void {
    let listeners = this.threadAgentCursorWatchers.get(threadId);
    if (!listeners) {
      listeners = new Set();
      this.threadAgentCursorWatchers.set(threadId, listeners);
    }
    listeners.add(listener);
    return () => {
      const current = this.threadAgentCursorWatchers.get(threadId);
      if (!current) return;
      current.delete(listener);
      if (current.size === 0) this.threadAgentCursorWatchers.delete(threadId);
    };
  }

  /** Clears active cursor state for one thread and notifies dedicated cursor subscribers. */
  clearThreadAgentCursor(threadId: string): void {
    this.clearThreadAgentCursorsInternal(threadId);
  }

  protected notifyThreadAgentCursor(threadId: string): void {
    const listeners = this.threadAgentCursorWatchers.get(threadId);
    if (!listeners) return;
    for (const listener of [...listeners]) listener();
  }

  protected clearThreadAgentCursorsInternal(threadId: string): void {
    const prefix = `${threadId}\u0000`;
    for (const key of [...this.lastAgentCursors.keys()]) {
      if (key.startsWith(prefix)) this.lastAgentCursors.delete(key);
    }
    for (const listener of [...this.agentCursorResetWatchers]) listener(threadId);
    if (this.threadAgentCursors.delete(threadId)) {
      this.notifyThreadAgentCursor(threadId);
    }
  }

  protected clearAllAgentCursorsInternal(): void {
    this.lastAgentCursors.clear();
    for (const listener of [...this.agentCursorResetWatchers]) listener(null);
    if (this.threadAgentCursors.size > 0) {
      const cleared = [...this.threadAgentCursors.keys()];
      this.threadAgentCursors.clear();
      for (const threadId of cleared) this.notifyThreadAgentCursor(threadId);
    }
  }
}

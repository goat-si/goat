// HostClient layer 2: the outbox, remote routing and capability guards, thread and terminal scoping, and the command request/response path.
import { remoteProviderFlowsOutdatedError, remoteSettingsOutdatedError } from "../remoteSettingsFeeds.ts";
import { remoteStorageOutdatedError } from "../remoteStorageCleanup.ts";
import { findThreadCard, threadKey, threadKeyParts } from "../threadIdentity.ts";
import { remoteThreadOp, remoteThreadOpRefusal } from "@goat2/contracts-rs";
import { botRows, dropToolOutput, emptyThread, type ThreadView } from "../store.ts";
import { sendSeenKey, withFirstSeen } from "../firstSeen.ts";
import type { OutboxEntry, OutboxTarget } from "../outbox.ts";
import { hasRemoteThreadContextRecord, remoteThreadContextUnsupportedError } from "../remoteThreadContextCapability.ts";
import { getWebLocale } from "../../i18n/index.ts";
import { recordSendTrace, sendTraceDigest } from "../sendTrace.ts";
import type { ClientFrame, CommandBody, CommandResult, FrameOf, HostFrame, InputModeKnown, ThreadCard } from "../wire.ts";
import type { CommandError, ComposerContextRecord, MachineRef } from "@goat2/contracts-rs";
import type { RemoteHostCapabilities } from "@goat2/client";
import { type WorkspaceFileScope, type CommandOptions, REMOTE_MACHINE_UNAVAILABLE, newId } from "./shared.ts";
import { HostClientState } from "./state.ts";
import { HostClientSnapshot } from "./snapshot.ts";

export abstract class HostClientCommands extends HostClientSnapshot {
  protected subscribeThreadView(view: ThreadView): ThreadView {
    if (!view.subId) return view;
    const card = this.snapshot.state.cards[view.threadId];
    const finished = card !== undefined && !card.activeRunId && card.latestRunOutcome != null;
    const questionless = view.lines.length > 0 && !view.lines.some((line) => line.type === "input.accepted");
    const fresh = view.cursor !== null && ((finished && questionless) || (card?.forkedFrom != null && view.inherited === undefined));
    const base = fresh ? { ...emptyThread(view.threadId, view.subId), resetCount: view.resetCount + 1 } : view;
    const next: ThreadView = card?.forkedFrom && base.inherited === undefined ? { ...base, inheritedStatus: "loading" } : base;
    if (next.cursor) this.resumedSubs.add(view.subId);
    const parts = threadKeyParts(next.threadId);
    const machine = parts ? this.snapshot.state.cards[next.threadId]?.machine : undefined;
    if (parts && !machine) return { ...next, subscriptionError: REMOTE_MACHINE_UNAVAILABLE };
    // Replay in batches (up to 128 lines a frame): one store update per batch instead of one per line.
    this.send({ type: "subscribe_thread", subId: view.subId, threadId: parts?.threadId ?? next.threadId, after: next.cursor, includeInherited: true, acceptBatches: true, ...(machine ? { machine } : {}) });
    return next;
  }

  /** thread_caught_up of a subscription resumed from kept lines: when the host's replay rule differs from the one the
   * lines were kept under, they are dropped and the thread subscribes again without a cursor. True when it did. */
  protected retryUnderNewReplayRule(frame: FrameOf<HostFrame, "thread_caught_up">): boolean {
    if (!this.resumedSubs.delete(frame.subId)) return false;
    const view = this.snapshot.state.threads[frame.threadId];
    if (!view || view.subId !== frame.subId || (view.replayRule ?? 0) === (frame.replayRule ?? 0)) return false;
    this.send({ type: "unsubscribe", subId: frame.subId });
    const subId = `thread-${++this.subCounter}`;
    const fresh: ThreadView = { ...emptyThread(view.threadId, subId), resetCount: view.resetCount + 1, ...(this.snapshot.state.cards[view.threadId]?.forkedFrom ? { inheritedStatus: "loading" as const } : {}) };
    const state = dropToolOutput(this.snapshot.state, view.threadId);
    const next = this.subscribeThreadView(fresh);
    this.setState({ ...state, threads: { ...state.threads, [view.threadId]: next } });
    return true;
  }

  resolveTarget = (t: OutboxTarget): string | null => {
    if (this.cardDraft) this.publishCards();
    if (t.threadId) return t.threadId;
    if (t.botId) {
      const bot = this.snapshot.state.bots[t.botId];
      if (bot) return bot.sessionThreadId;
      this.cardsShared = true;
      const row = botRows(this.snapshot.state).find((r) => r.botId === t.botId);
      return row?.threadId ?? null;
    }
    return null;
  };

  protected rememberUnfencedWatched(cards: Readonly<Record<string, ThreadCard>>) {
    for (const key of this.watched.keys()) {
      const card = cards[key];
      if (card && !card.machine && !card.fenced) this.replayKnownUnfenced.add(key);
      else this.replayKnownUnfenced.delete(key);
    }
  }

  /** Where an outbox entry can go now: its thread, or null while it must wait. A fenced thread waits (lane C C5-3: the
   * host takes nothing for it until GOAT restarts), as does a remote thread whose machine replays its cards. While
   * cards replay, only a watched, subscribed local thread known unfenced before the replay takes input; others wait
   * for catch-up, when a replayed fence or removal is known. */
  private sendTarget = (t: OutboxTarget, clientRequestId: string): string | null => {
    const threadId = this.resolveTarget(t);
    if (threadId === null || this.resubscribingThreads) {
      recordSendTrace({ clientRequestId, stage: "target_fence", targetResolved: threadId !== null, targetFenced: false });
      return null;
    }
    const state = this.snapshot.state;
    const key = t.machine ? threadKey(threadId, t.machine) : threadId;
    const card = state.cards[key];
    const fenced = Boolean(card?.fenced);
    recordSendTrace({ clientRequestId, stage: "target_fence", targetResolved: threadId !== null, targetFenced: fenced });
    if (fenced) return null;
    const remote = t.machine?.nodeId ?? threadKeyParts(key)?.nodeId ?? card?.machine?.nodeId;
    if (remote && state.machinesReplaying?.includes(remote)) return null;
    if (!state.cardsCaughtUp) {
      const view = state.threads[key];
      if (remote || !this.watched.has(key) || !view?.subId || view.subscriptionError || !this.replayKnownUnfenced.has(key)) return null;
    }
    return threadId;
  };

  private checkOutboxEntryCapability = (entry: OutboxEntry): "defer" | string | null => {
    // S5c-C2: a one-reply model override goes only to a host that runs the bot model policy; an older host would
    // ignore the field and answer on the thread's own model, the silent switch B1 forbids.
    if (entry.modelOverride) {
      if (this.botModelPolicySupported === null) return "defer";
      if (!this.botModelPolicySupported) return "This host can't switch the model for one reply. Update GOAT on it to use this.";
    }
    if (!hasRemoteThreadContextRecord(entry.contextRecords)) return null;
    if (this.remoteThreadContextSupported === null) return "defer";
    return remoteThreadContextUnsupportedError(
      entry.contextRecords ?? [],
      this.remoteThreadContextSupported,
      getWebLocale(),
    );
  };

  protected flushOutbox() {
    const machinesReplaying = this.snapshot.state.machinesReplaying ?? [];
    const machinesReplayingDigests = machinesReplaying.slice(0, 100).map(sendTraceDigest);
    for (const entry of this.outbox.list()) {
      if (entry.status === "queued") recordSendTrace({ clientRequestId: entry.clientRequestId, stage: "flush_gate", connectionOpen: this.snapshot.connection === "open", cardsCaughtUp: this.snapshot.state.cardsCaughtUp, machinesReplayingCount: machinesReplaying.length, machinesReplayingDigests });
    }
    if (this.snapshot.connection !== "open") return;
    this.outbox.flush(this.sendTarget, (f) => this.send(f), this.checkOutboxEntryCapability);
  }

  /** Send a message: shows at once (outbox), goes out once the socket is up. */
  sendMessage(
    target: OutboxTarget,
    text: string,
    mode: InputModeKnown,
    attachments?: ReadonlyArray<import("@goat2/contracts-rs").ChatAttachmentInput>,
    contextRecords?: ReadonlyArray<ComposerContextRecord>,
    modelOverride?: import("@goat2/contracts-rs").PolicyReplyOverride,
  ) {
    const entry = this.outbox.add(target, text, mode, attachments, contextRecords, modelOverride);
    if (mode === "steer") this.noteSteerSent(target, entry.clientRequestId);
    this.flushOutbox();
    return entry;
  }
  /** The moment a steer was sent, on its thread view's clock (firstSeen.ts): its bubble stays below what showed before. */
  private noteSteerSent(target: OutboxTarget, clientRequestId: string) {
    const threadId = this.resolveTarget(target);
    if (threadId === null) return;
    const key = target.machine ? threadKey(threadId, target.machine) : threadId;
    const state = this.snapshot.state;
    const view = state.threads[key];
    if (!view) return;
    const next = withFirstSeen(view, sendSeenKey(clientRequestId));
    if (next !== view) this.setState({ ...state, threads: { ...state.threads, [key]: next } });
  }
  resend(clientRequestId: string) {
    // A fenced thread takes nothing until GOAT restarts: the message keeps its state (and its Delete), never "Sent"
    // (fenced review round 2).
    const entry = this.outbox.list().find((e) => e.clientRequestId === clientRequestId);
    const threadId = entry ? this.resolveTarget(entry.target) : null;
    const key = threadId !== null && entry?.target.machine ? threadKey(threadId, entry.target.machine) : threadId;
    if (key !== null && this.snapshot.state.cards[key]?.fenced) return;
    const open = this.snapshot.connection === "open";
    this.outbox.resend(clientRequestId, open, this.sendTarget, (f) => this.send(f), this.checkOutboxEntryCapability);
  }
  discard(clientRequestId: string) { this.outbox.remove(clientRequestId); }

  protected remotePanelsOutdatedError(machine: MachineRef) {
    const label = machine.name.trim() || machine.nodeId;
    return {
      code: "unavailable" as const,
      reason: "remote_outdated",
      message: `This host runs an older GOAT 2; update it to use remote Files, terminal and Git on ${label}.`,
      retryable: false,
    };
  }

  private remotePanelCapabilityBlock(body: CommandBody) {
    if (this.remotePanels) return null;
    const machine = (body as { machine?: MachineRef }).machine;
    if (!machine) return null;
    const isThreadScopedListRefs =
      body.type === "list_refs" && Boolean((body as { threadId?: string }).threadId);
    if (!HostClientState.REMOTE_PANEL_COMMAND_TYPES.has(body.type) && !isThreadScopedListRefs) {
      return null;
    }
    // Another machine's own CLIs (Settings > Source Control, no thread) are a settings read, gated below.
    if (body.type === "forge_providers" && !(body as { threadId?: string }).threadId) return null;
    return this.remotePanelsOutdatedError(machine);
  }

  private remoteSettingsCapabilityBlock(body: CommandBody): CommandError | null {
    if (body.type === "run_storage_cleanup" || body.type === "subscribe_storage_cleanup") {
      const target = (body as { machine?: MachineRef }).machine;
      return target && this.remoteStorageSupported !== true ? remoteStorageOutdatedError(target) : null;
    }
    if (HostClientState.REMOTE_PROVIDER_SETUP_COMMAND_TYPES.has(body.type)) {
      const target = (body as { machine?: MachineRef }).machine;
      return target && !this.remoteProviderSetup ? remoteSettingsOutdatedError(target) : null;
    }
    if (body.type === "upsert_mcp_server") {
      const target = (body as { machine?: MachineRef }).machine;
      return target && !this.remoteMcpEdit ? remoteSettingsOutdatedError(target) : null;
    }
    if (
      body.type === "forge_github_app" ||
      (body.type === "forge_providers" && !(body as { threadId?: string }).threadId)
    ) {
      const target = (body as { machine?: MachineRef }).machine;
      return target && !this.remoteSourceControl ? remoteSettingsOutdatedError(target) : null;
    }
    if (
      body.type === "computer_use_permissions" ||
      body.type === "list_computer_use_apps" ||
      body.type === "revoke_computer_use_app"
    ) {
      const target = (body as { machine?: MachineRef }).machine;
      return target && !this.remoteComputerUse ? remoteSettingsOutdatedError(target) : null;
    }
    if (body.type === "device_settings") {
      const target = (body as { machine?: MachineRef }).machine;
      return target && !this.remoteDevices ? remoteSettingsOutdatedError(target) : null;
    }
    if (body.type === "list_secrets" || body.type === "create_secret" || body.type === "rotate_secret" || body.type === "revoke_secret") {
      const target = (body as { machine?: MachineRef }).machine;
      return target && !this.remoteSecrets ? remoteSettingsOutdatedError(target) : null;
    }
    if (body.type.startsWith("memory_") && body.type !== "memory_turn_receipt") {
      const target = (body as { machine?: MachineRef }).machine;
      return target && !this.remoteMemory ? remoteSettingsOutdatedError(target) : null;
    }
    if (body.type === "fleet_routing") {
      const target = (body as { machine?: MachineRef }).machine;
      return target && !this.remoteFleetRouting ? remoteSettingsOutdatedError(target) : null;
    }
    if (HostClientState.REMOTE_BOT_COMMAND_TYPES.has(body.type)) {
      const target = (body as { machine?: MachineRef }).machine;
      return target && !this.remoteBots ? remoteSettingsOutdatedError(target) : null;
    }
    if (
      HostClientState.REMOTE_SKILLS_MCP_COMMAND_TYPES.has(body.type) &&
      !(body as { threadId?: string }).threadId
    ) {
      const target = (body as { machine?: MachineRef }).machine;
      return target && !this.remoteSkillsMcp ? remoteSettingsOutdatedError(target) : null;
    }
    const machine = (body as { machine?: MachineRef }).machine;
    if (machine && HostClientState.REMOTE_PROVIDER_FLOW_COMMAND_TYPES.has(body.type) && this.remoteProviderFlowsSupported !== true) {
      return remoteProviderFlowsOutdatedError(machine);
    }
    if (this.remoteSettings) return null;
    if (!machine) return null;
    if (!HostClientState.REMOTE_SETTINGS_COMMAND_TYPES.has(body.type)) return null;
    return remoteSettingsOutdatedError(machine);
  }

  /** This host runs provider sign-in and ACP registry steps on another machine (host_status
   * remoteProviderFlows); null until a status arrives. */
  remoteProviderFlowsCapability(): boolean | null {
    return this.remoteProviderFlowsSupported;
  }

  /**
   * A thread-scoped command the host does not forward, for a thread on another machine (REMOTE_THREAD_OPS in
   * @goat2/contracts-rs): refused with its reason before it reaches this host, which does not have the thread and would
   * refuse it (thread_not_found) or act on a local thread with the same id. A local thread with that id wins, as in
   * findThreadCard; a machine-scoped key (threadKey) or an explicit machine always names the remote thread.
   */
  private remoteThreadOpBlock(body: CommandBody): CommandError | null {
    const threadId = (body as { threadId?: unknown }).threadId;
    if (typeof threadId !== "string") return null;
    const op = remoteThreadOp(body.type, this.remoteHostCapabilities());
    if (op?.remote !== "unsupported") return null;
    const { machine } = this.resolveThreadTarget(threadId, (body as { machine?: MachineRef }).machine);
    if (!machine) return null;
    return { code: "failed_precondition", reason: "remote_unsupported", message: remoteThreadOpRefusal(op, machine.name || machine.nodeId), retryable: false };
  }

  /**
   * A frame the host forwards (REMOTE_THREAD_OPS owner) for a thread on another machine leaves with the thread's own
   * id and machine, whichever caller built it (a card id or a machine-scoped key, without machine). A local thread
   * with the same id wins (resolveThreadTarget), and an explicit machine is kept.
   */
  private scopeRemoteThreadBody<T extends CommandBody>(body: T): T {
    const threadId = (body as { threadId?: unknown }).threadId;
    if (typeof threadId !== "string" || (body as { machine?: unknown }).machine) return body;
    if (remoteThreadOp(body.type, this.remoteHostCapabilities())?.remote !== "owner") return body;
    const target = this.resolveThreadTarget(threadId);
    return target.machine ? { ...body, threadId: target.threadId, machine: target.machine } : body;
  }

  /** Any other command; resolves with its command_result (or a local failure when not connected). */
  override command<T extends CommandBody>(body: T, clientRequestId = newId(), options?: CommandOptions): Promise<CommandResult> {
    const reqId = newId();
    if (this.snapshot.connection !== "open") {
      return Promise.resolve({ type: "command_result", reqId, ok: false, error: { code: "unavailable", reason: "not_connected", message: "Not connected to the host.", retryable: true } });
    }
    const capabilityBlock = this.remotePanelCapabilityBlock(body);
    if (capabilityBlock) {
      return Promise.resolve({ type: "command_result", reqId, ok: false, error: capabilityBlock });
    }
    const remoteSettingsBlock = this.remoteSettingsCapabilityBlock(body);
    if (remoteSettingsBlock) {
      return Promise.resolve({ type: "command_result", reqId, ok: false, error: remoteSettingsBlock });
    }
    if (body.type === "merge_back") {
      const source = this.resolveThreadTarget(body.threadId, body.machine);
      const sourceKey = threadKeyParts(body.threadId);
      const targetKey = threadKeyParts(body.targetThreadId);
      if ((sourceKey && sourceKey.nodeId !== source.machine?.nodeId) ||
          (targetKey && targetKey.nodeId !== source.machine?.nodeId)) {
        return Promise.resolve({ type: "command_result", reqId, ok: false, error: {
          code: "failed_precondition", reason: "cross_machine_merge", retryable: false,
          message: "Merge-back requires the fork and its origin to be on the same machine.",
        } });
      }
      // A raw targetThreadId is relative to the fork owner. The owner checks its lineage.
      body = { ...body, ...source, targetThreadId: targetKey?.threadId ?? body.targetThreadId };
    } else if (body.type === "memory_turn_receipt") {
      const source = threadKeyParts(body.threadId);
      if (source && body.machine && source.nodeId !== body.machine.nodeId) {
        return Promise.resolve({ type: "command_result", reqId, ok: false, error: {
          code: "failed_precondition", reason: "conflicting_machine", retryable: false,
          message: "The memory receipt must be read from its thread’s machine.",
        } });
      }
      body = { ...body, ...this.resolveThreadTarget(body.threadId, body.machine) };
    }
    const remoteBlock = this.remoteThreadOpBlock(body);
    if (remoteBlock) {
      return Promise.resolve({ type: "command_result", reqId, ok: false, error: remoteBlock });
    }
    const deleteArchive = this.scopeRemoteDeleteArchive(body);
    if ("error" in deleteArchive) {
      return Promise.resolve({ type: "command_result", reqId, ok: false, error: deleteArchive.error });
    }
    body = this.scopeRemoteThreadBody(deleteArchive.body);
    const retain = options?.retainWhileConnected === true || body.type === "fork_thread" || body.type === "start_thread" ||
      body.type === "git_run_action" || body.type === "remove_worktree" || body.type === "delete_thread";
    // This read also goes through the generic command path in the thread details panel.
    const readOnly = options?.readOnly === true || body.type === "list_computer_use_apps" || body.type === "memory_turn_receipt";
    const effectiveTimeoutMs =
      options?.timeoutMs !== undefined && this.commandTimeoutMs === HostClientState.DEFAULT_COMMAND_TIMEOUT_MS
        ? options.timeoutMs
        : this.commandTimeoutMs;
    return new Promise((resolve) => {
      // Retained commands (fork_thread, start_thread, git actions, worktree removal, thread deletion, slow cold-start
      // git_status) stay pending while connected; other commands time out after a bound (read-only: retryable
      // timeout; writes: unknown_outcome).
      const timer = retain ? null : setTimeout(() => {
        if (!this.pending.delete(reqId)) return;
        this.pendingReadOnly.delete(reqId);
        this.gitActionProgressListeners.delete(reqId);
        resolve({
          type: "command_result",
          reqId,
          ok: false,
          error: readOnly
            ? { code: "timeout", reason: "no_answer", message: "Timed out waiting for the host to respond.", retryable: true }
            : { code: "unknown_outcome", reason: "no_answer", message: "No answer from the host yet; it may still apply. Check before trying again.", retryable: false },
        });
      }, effectiveTimeoutMs);
      if (readOnly) this.pendingReadOnly.add(reqId);
      if (options?.onGitActionProgress) {
        this.gitActionProgressListeners.set(reqId, options.onGitActionProgress);
      }
      this.pending.set(reqId, (r) => {
        if (timer !== null) clearTimeout(timer);
        this.pendingReadOnly.delete(reqId);
        this.gitActionProgressListeners.delete(reqId);
        resolve(r);
      });
      this.send({ ...body, reqId, clientRequestId } as unknown as ClientFrame);
    });
  }

  /** Resolves a thread key (raw id or `:remote:[nodeId,id]`) to `{ threadId: rawCardId, machine? }`. */
  protected resolveThreadTarget(
    threadId: string,
    explicitMachine?: MachineRef,
  ): { readonly threadId: string; readonly machine?: MachineRef } {
    // Cards not yet published (a frame batch in flight) count too: a just-arrived remote card routes to its machine.
    const cards = this.cardDraft?.cards ?? this.snapshot.state.cards;
    const parts = threadKeyParts(threadId);
    if (parts) {
      const card = cards[threadId];
      const machine = explicitMachine ?? card?.machine ?? { nodeId: parts.nodeId, name: parts.nodeId };
      return { threadId: card?.id ?? parts.threadId, machine };
    }
    const card = findThreadCard(cards, threadId);
    const machine = explicitMachine ?? card?.machine;
    return { threadId: card?.id ?? threadId, ...(machine ? { machine } : {}) };
  }

  protected resolveOptionalThreadScope(
    scope?: WorkspaceFileScope | null,
  ): { readonly threadId?: string; readonly machine?: MachineRef } | null {
    if (!scope) return null;
    if (scope.threadId) return this.resolveThreadTarget(scope.threadId, scope.machine);
    return scope.machine ? { machine: scope.machine } : null;
  }

  protected panelThreadFields(
    threadId?: string,
    machine?: MachineRef,
  ): { readonly threadId?: string; readonly machine?: MachineRef } {
    if (threadId) return this.resolveThreadTarget(threadId, machine);
    return machine ? { machine } : {};
  }

  protected recordTerminalScope(
    terminalId: string,
    target: { readonly threadId: string; readonly machine?: MachineRef },
  ) {
    if (target.machine) this.terminalScopes.set(terminalId, target);
    else this.terminalScopes.delete(terminalId);
  }

  protected resolveTerminalScope(
    terminalId: string,
    explicit?: WorkspaceFileScope,
  ): { readonly threadId?: string; readonly machine?: MachineRef } {
    const fromExplicit = this.resolveOptionalThreadScope(explicit);
    if (fromExplicit?.machine) return fromExplicit;
    const tracked = this.terminalScopes.get(terminalId);
    if (tracked?.machine) return tracked;
    for (const watch of this.terminalWatches) {
      if (watch.terminalId === terminalId && watch.scope) {
        const fromWatch = this.resolveOptionalThreadScope(watch.scope);
        if (fromWatch?.machine) return fromWatch;
      }
    }
    return {};
  }

  private scopeRemoteDeleteArchive<T extends CommandBody>(body: T): { readonly body: T } | { readonly error: CommandError } {
    if (body.type !== "delete_thread" && body.type !== "archive_thread") return { body };
    const frame = body as CommandBody<"delete_thread" | "archive_thread">;
    const target = this.resolveThreadTarget(frame.threadId, frame.machine);
    if (!target.machine) return { body };
    if (this.remoteDeleteArchiveSupported !== true) {
      const name = target.machine.name || target.machine.nodeId;
      return {
        error: {
          code: "failed_precondition",
          reason: "remote_outdated",
          message: `Update the GOAT 2 host this app is connected to before deleting or archiving threads on ${name}.`,
          retryable: false,
        },
      };
    }
    return { body: { ...body, threadId: target.threadId, machine: target.machine } };
  }

  /** The host status flags REMOTE_THREAD_OPS reads ("since"): every remote* flag of the latest status, the same set the
   * phone runtime passes. */
  protected remoteHostCapabilities(): RemoteHostCapabilities | undefined {
    return this.remoteCaps ?? undefined;
  }

  /** One folder of a workspace (lane P3-F; v1 projects.listEntries with directoryPath).
   * Remote scopes (with `machine`) ALWAYS attach `threadId` + `machine` regardless of `workspaceFilesThreadScope`;
   * local scopes remain gated on `workspaceFilesThreadScope`. */
  protected workspaceScope(scope?: WorkspaceFileScope): { threadId?: string; machine?: MachineRef } {
    const resolved = this.resolveOptionalThreadScope(scope);
    if (!resolved) return {};
    if (resolved.machine) {
      return {
        ...(resolved.threadId ? { threadId: resolved.threadId } : {}),
        machine: resolved.machine,
      };
    }
    return this.workspaceFilesThreadScope && resolved.threadId ? { threadId: resolved.threadId } : {};
  }
}

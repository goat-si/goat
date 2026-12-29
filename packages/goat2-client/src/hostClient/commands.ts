// HostClient layer 2: the outbox, remote routing and capability guards, thread and terminal scoping, and the command request/response path.
// The decisions live in @goat2/client (remoteCommandGates.ts, commandDispatch.ts, Part 3 Wave 6A); this layer sends, times and traces.
import { remoteSettingsOutdatedError } from "../remoteSettingsFeeds.ts";
import { remoteStorageOutdatedError } from "../remoteStorageCleanup.ts";
import { threadKey } from "../threadIdentity.ts";
import { dropToolOutput, type ThreadView } from "../hostStore.ts";
import { type OutboxEntry, type OutboxTarget } from "../outbox.ts";
import { hasRemoteThreadContextRecord } from "../composerContext.ts";
import type { CommandBody, CommandResult, FrameOf } from "../wire.ts";
import { sendSeenKey, withFirstSeen, type ClientFrame, type ComposerContextRecord, type HostFrame, type InputModeKnown, type MachineRef, type ThreadCard } from "@goat2/contracts-rs";
import { commandTimeoutResult, failedCommandResult, notConnectedResult } from "../commandAnswer.ts";
import { outboxSendTarget, panelThreadFields, planCommand, planThreadSubscribe, rememberUnfencedWatched, replayRuleRetryView, resolveOptionalThreadScope, resolveTerminalScope, resolveThreadTarget, terminalScopeKey, workspaceScope, type OptionalThreadScope } from "../commandDispatch.ts";
import { remoteCommandCapabilityBlock, remotePanelsOutdatedError, type RemoteCommandGateErrors } from "../remoteCommandGates.ts";
import { type RemoteHostCapabilities } from "../remoteCaps.ts";
import { type WorkspaceFileScope, type CommandOptions, newId } from "../clientSharedTypes.ts";
import { HostClientState } from "./state.ts";
import { HostClientSnapshot } from "./snapshot.ts";

/** Max remote terminal scopes retained per HostClient (LRU evicted so closed terminals do not leak). */
export const MAX_TERMINAL_SCOPES = 512;

export abstract class HostClientCommands extends HostClientSnapshot {
  /** The refusals for a remote panel or Settings command the host does not forward (copy from the platform). */
  private readonly remoteGateErrors: RemoteCommandGateErrors = {
    settingsOutdated: remoteSettingsOutdatedError,
    providerFlowsOutdated: (machine) => this.platform.remoteProviderFlowsOutdatedError(machine),
    storageOutdated: remoteStorageOutdatedError,
  };

  protected subscribeThreadView(view: ThreadView, options?: { readonly keep?: boolean; readonly owner?: MachineRef }): ThreadView {
    const plan = planThreadSubscribe(view, this.snapshot.state.cards, options);
    if (plan.resumed !== null) this.resumedSubs.add(plan.resumed);
    if (plan.frame) this.send(plan.frame);
    return plan.view;
  }

  /** thread_caught_up of a subscription resumed from kept lines: when the host's replay rule differs from the one the
   * lines were kept under, they are dropped and the thread subscribes again without a cursor. True when it did. */
  protected retryUnderNewReplayRule(frame: FrameOf<HostFrame, "thread_caught_up">): boolean {
    if (!this.resumedSubs.delete(frame.subId)) return false;
    const view = this.snapshot.state.threads[frame.threadId];
    if (!view || view.subId !== frame.subId || (view.replayRule ?? 0) === (frame.replayRule ?? 0)) return false;
    this.send({ type: "unsubscribe", subId: frame.subId });
    this.discardStreamDrafts(view.threadId);
    const fresh = replayRuleRetryView(view, this.nextSubId("thread"), Boolean(this.snapshot.state.cards[view.threadId]?.forkedFrom));
    const state = dropToolOutput(this.snapshot.state, view.threadId);
    const next = this.subscribeThreadView(fresh);
    this.setState({ ...state, threads: { ...state.threads, [view.threadId]: next } });
    return true;
  }

  resolveTarget = (t: OutboxTarget): string | null => {
    if (this.cardDraft) this.publishCards();
    if (t.threadId) return t.threadId;
    // A bare bot id cannot resolve a machine-scoped chat or a previous owner generation.
    if (t.expectedPoolOwner || t.machine) return null;
    if (t.botId) {
      const bot = this.snapshot.state.bots[t.botId];
      if (bot) return bot.sessionThreadId;
      this.cardsShared = true;
      return this.platform.botSessionThreadId(this.snapshot.state, t.botId);
    }
    return null;
  };

  protected rememberUnfencedWatched(cards: Readonly<Record<string, ThreadCard>>) {
    rememberUnfencedWatched(this.watched.keys(), cards, this.replayKnownUnfenced);
  }

  /** Where an outbox entry can go now: its thread, or null while it must wait (outboxSendTarget); one target_fence
   * trace per attempt. */
  private sendTarget = (t: OutboxTarget, clientRequestId: string): string | null => {
    const threadId = this.resolveTarget(t);
    const step = outboxSendTarget({ threadId, machine: t.machine, resubscribing: this.resubscribingThreads, state: this.snapshot.state, watched: this.watched, replayKnownUnfenced: this.replayKnownUnfenced });
    this.platform.recordSendTrace({ clientRequestId, stage: "target_fence", targetResolved: step.targetResolved, targetFenced: step.targetFenced });
    return step.threadId;
  };

  private checkOutboxEntryCapability = (entry: OutboxEntry): "defer" | string | null => {
    const ownerGate = this.hostStatusFeed.checkPoolTarget(entry.target);
    if (ownerGate) return ownerGate;
    // S5c-C2: a one-reply model override goes only to a host that runs the bot model policy; an older host would
    // ignore the field and answer on the thread's own model, the silent switch B1 forbids.
    if (entry.modelOverride) {
      if (this.hostFlags.botModelPolicySupported === null) return "defer";
      if (!this.hostFlags.botModelPolicySupported) return "This host can't switch the model for one reply. Update GOAT on it to use this.";
    }
    // The first send fixes the form of a quote, so it waits until the host said whether it knows quotes.
    if (entry.quotedMessage && !entry.quoteForm && this.hostFlags.quotedReplySupported === null) return "defer";
    if (!hasRemoteThreadContextRecord(entry.contextRecords)) return null;
    if (this.hostFlags.remoteThreadContextSupported === null) return "defer";
    return this.platform.remoteThreadContextError(entry.contextRecords ?? [], this.hostFlags.remoteThreadContextSupported);
  };

  protected flushOutbox() {
    const machinesReplaying = this.snapshot.state.machinesReplaying ?? [];
    const machinesReplayingDigests = machinesReplaying.slice(0, 100).map((id) => this.platform.sendTraceDigest(id));
    for (const entry of this.outbox.list()) {
      if (entry.status === "queued") this.platform.recordSendTrace({ clientRequestId: entry.clientRequestId, stage: "flush_gate", connectionOpen: this.snapshot.connection === "open", cardsCaughtUp: this.snapshot.state.cardsCaughtUp, machinesReplayingCount: machinesReplaying.length, machinesReplayingDigests });
    }
    if (this.snapshot.connection !== "open") return;
    this.outbox.flush(this.sendTarget, (f) => this.send(f), this.checkOutboxEntryCapability);
  }

  /**
   * Takes over the messages another client on this device kept (a desktop thread popout that closed: Outbox.adopt) and
   * sends the queued ones as this client's own would go. Returns how many joined.
   */
  adoptOutboxEntries(entries: ReadonlyArray<OutboxEntry>): number {
    const joined = this.outbox.adopt(entries);
    if (joined > 0) this.flushOutbox();
    return joined;
  }

  /** Send a message: shows at once (outbox), goes out once the socket is up. */
  sendMessage(
    target: OutboxTarget,
    text: string,
    mode: InputModeKnown,
    attachments?: ReadonlyArray<import("@goat2/contracts-rs").ChatAttachmentInput>,
    contextRecords?: ReadonlyArray<ComposerContextRecord>,
    modelOverride?: import("@goat2/contracts-rs").PolicyReplyOverride,
    quotedMessage?: import("@goat2/contracts-rs").QuotedMessage,
  ) {
    const entry = this.outbox.add(target, text, mode, attachments, contextRecords, modelOverride, quotedMessage);
    if (mode === "steer") this.noteSteerSent(target, entry.clientRequestId);
    this.flushOutbox();
    return entry;
  }
  /** The moment a steer was sent, on its thread view's clock (firstSeen.ts): its bubble stays below what showed before. */
  private noteSteerSent(target: OutboxTarget, clientRequestId: string) {
    this.flushStreamDrafts();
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
    // A fenced thread takes nothing until its log is written again: the message keeps its state (and its Delete), never "Sent"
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
    return remotePanelsOutdatedError(machine);
  }

  /** This host runs provider sign-in and ACP registry steps on another machine (host_status
   * remoteProviderFlows); null until a status arrives. */
  remoteProviderFlowsCapability(): boolean | null {
    return this.hostFlags.remoteProviderFlowsSupported;
  }

  /** Any other command; resolves with its command_result (or a local failure when not connected). Refused before it
   * leaves: a remote panel or Settings command the host does not forward (remoteCommandCapabilityBlock), then the
   * thread routing guards (planCommand). */
  override command<T extends CommandBody>(body: T, clientRequestId = newId(), options?: CommandOptions): Promise<CommandResult> {
    const reqId = newId();
    if (this.snapshot.connection !== "open") return Promise.resolve(notConnectedResult(reqId));
    const blocked = remoteCommandCapabilityBlock(body, this.hostFlags, this.remoteGateErrors);
    if (blocked) return Promise.resolve(failedCommandResult(reqId, blocked));
    const plan = planCommand(body, {
      cards: this.cardDraft?.cards ?? this.snapshot.state.cards,
      remoteCaps: this.remoteHostCapabilities(),
      remoteDeleteArchiveSupported: this.hostFlags.remoteDeleteArchiveSupported,
      commandTimeoutMs: this.commandTimeoutMs,
      defaultCommandTimeoutMs: HostClientState.DEFAULT_COMMAND_TIMEOUT_MS,
    }, options);
    if (!plan.ok) return Promise.resolve(failedCommandResult(reqId, plan.error));
    const { retain, readOnly } = plan;
    return new Promise((resolve) => {
      // Retained commands (fork_thread, start_thread, git actions, worktree removal, thread deletion, slow cold-start
      // git_status) stay pending while connected; other commands time out after a bound (read-only: retryable
      // timeout; writes: unknown_outcome).
      const timer = retain ? null : this.platform.timers.setTimeout(() => {
        if (!this.pending.delete(reqId)) return;
        this.pendingReadOnly.delete(reqId);
        this.gitActionProgressListeners.delete(reqId);
        resolve(commandTimeoutResult(reqId, readOnly));
      }, plan.timeoutMs);
      if (readOnly) this.pendingReadOnly.add(reqId);
      if (options?.onGitActionProgress) this.gitActionProgressListeners.set(reqId, options.onGitActionProgress);
      this.pending.set(reqId, (r) => {
        if (timer !== null) this.platform.timers.clearTimeout(timer);
        this.pendingReadOnly.delete(reqId);
        this.gitActionProgressListeners.delete(reqId);
        resolve(r);
      });
      this.send({ ...plan.body, reqId, clientRequestId } as unknown as ClientFrame);
    });
  }

  /** The cards thread routing reads: cards not yet published (a frame batch in flight) count too, so a just-arrived
   * remote card routes to its machine. */
  private get routingCards() {
    return this.cardDraft?.cards ?? this.snapshot.state.cards;
  }

  /** Resolves a thread key (raw id or `:remote:[nodeId,id]`) to `{ threadId: rawCardId, machine? }`. */
  protected resolveThreadTarget(threadId: string, explicitMachine?: MachineRef): { readonly threadId: string; readonly machine?: MachineRef } {
    return resolveThreadTarget(this.routingCards, threadId, explicitMachine);
  }

  protected resolveOptionalThreadScope(scope?: WorkspaceFileScope | null): OptionalThreadScope | null {
    return resolveOptionalThreadScope(this.routingCards, scope);
  }

  protected panelThreadFields(threadId?: string, machine?: MachineRef): OptionalThreadScope {
    return panelThreadFields(this.routingCards, threadId, machine);
  }

  protected recordTerminalScope(terminalId: string, target: { readonly threadId: string; readonly machine?: MachineRef }) {
    const key = terminalScopeKey(terminalId, target.machine);
    if (target.machine) {
      this.terminalScopes.delete(key);
      this.terminalScopes.set(key, target);
      while (this.terminalScopes.size > MAX_TERMINAL_SCOPES) {
        const oldest = this.terminalScopes.keys().next().value;
        if (oldest === undefined) break;
        this.terminalScopes.delete(oldest);
      }
    } else {
      this.terminalScopes.delete(key);
    }
  }

  protected resolveTerminalScope(terminalId: string, explicit?: WorkspaceFileScope): OptionalThreadScope {
    return resolveTerminalScope(this.routingCards, terminalId, explicit, this.terminalScopes, this.terminalWatches);
  }

  /** The host status flags REMOTE_THREAD_OPS reads ("since"): every remote* flag of the latest status, the same set the
   * phone runtime passes. */
  protected remoteHostCapabilities(): RemoteHostCapabilities | undefined {
    return this.hostFlags.remoteCaps ?? undefined;
  }

  /** One folder of a workspace (lane P3-F; v1 projects.listEntries with directoryPath): remote scopes always name
   * threadId and machine; local scopes name the thread only when the host takes a thread scope for files. */
  protected workspaceScope(scope?: WorkspaceFileScope): { threadId?: string; machine?: MachineRef } {
    return workspaceScope(this.routingCards, scope, this.hostFlags.workspaceFilesThreadScope);
  }
}

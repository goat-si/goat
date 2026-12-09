// HostClient layer 2: the outbox, remote routing and capability guards, thread and terminal scoping, and the command request/response path.
// The decisions live in @goat2/client (remoteCommandGates.ts, commandDispatch.ts, Part 3 Wave 6A); this layer sends, times and traces.
import { remoteProviderFlowsOutdatedError, remoteSettingsOutdatedError } from "../remoteSettingsFeeds.ts";
import { remoteStorageOutdatedError } from "../remoteStorageCleanup.ts";
import { threadKey } from "../threadIdentity.ts";
import { botRows, dropToolOutput, type ThreadView } from "../store.ts";
import { sendSeenKey, withFirstSeen } from "../firstSeen.ts";
import type { OutboxEntry, OutboxTarget } from "../outbox.ts";
import { hasRemoteThreadContextRecord, remoteThreadContextUnsupportedError } from "../remoteThreadContextCapability.ts";
import { getWebLocale } from "../../i18n/index.ts";
import { recordSendTrace, sendTraceDigest } from "../sendTrace.ts";
import type { ClientFrame, CommandBody, CommandResult, FrameOf, HostFrame, InputModeKnown, ThreadCard } from "../wire.ts";
import type { ComposerContextRecord, MachineRef } from "@goat2/contracts-rs";
import {
  commandTimeoutResult, failedCommandResult, notConnectedResult, outboxSendTarget, panelThreadFields, planCommand, planThreadSubscribe,
  rememberUnfencedWatched, remoteCommandCapabilityBlock, remotePanelsOutdatedError, replayRuleRetryView, resolveOptionalThreadScope,
  resolveTerminalScope, resolveThreadTarget, workspaceScope, type OptionalThreadScope, type RemoteCommandGateErrors, type RemoteHostCapabilities,
} from "@goat2/client";
import { type WorkspaceFileScope, type CommandOptions, newId } from "./shared.ts";
import { HostClientState } from "./state.ts";
import { HostClientSnapshot } from "./snapshot.ts";

const REMOTE_GATE_ERRORS: RemoteCommandGateErrors = {
  settingsOutdated: remoteSettingsOutdatedError,
  providerFlowsOutdated: remoteProviderFlowsOutdatedError,
  storageOutdated: remoteStorageOutdatedError,
};

export abstract class HostClientCommands extends HostClientSnapshot {
  protected subscribeThreadView(view: ThreadView): ThreadView {
    const plan = planThreadSubscribe(view, this.snapshot.state.cards);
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
    const fresh = replayRuleRetryView(view, `thread-${++this.subCounter}`, Boolean(this.snapshot.state.cards[view.threadId]?.forkedFrom));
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
    rememberUnfencedWatched(this.watched.keys(), cards, this.replayKnownUnfenced);
  }

  /** Where an outbox entry can go now: its thread, or null while it must wait (outboxSendTarget); one target_fence
   * trace per attempt. */
  private sendTarget = (t: OutboxTarget, clientRequestId: string): string | null => {
    const threadId = this.resolveTarget(t);
    const step = outboxSendTarget({ threadId, machine: t.machine, resubscribing: this.resubscribingThreads, state: this.snapshot.state, watched: this.watched, replayKnownUnfenced: this.replayKnownUnfenced });
    recordSendTrace({ clientRequestId, stage: "target_fence", targetResolved: step.targetResolved, targetFenced: step.targetFenced });
    return step.threadId;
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
    return remoteThreadContextUnsupportedError(entry.contextRecords ?? [], this.remoteThreadContextSupported, getWebLocale());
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
    return remotePanelsOutdatedError(machine);
  }

  /** This host runs provider sign-in and ACP registry steps on another machine (host_status
   * remoteProviderFlows); null until a status arrives. */
  remoteProviderFlowsCapability(): boolean | null {
    return this.remoteProviderFlowsSupported;
  }

  /** Any other command; resolves with its command_result (or a local failure when not connected). Refused before it
   * leaves: a remote panel or Settings command the host does not forward (remoteCommandCapabilityBlock), then the
   * thread routing guards (planCommand). */
  override command<T extends CommandBody>(body: T, clientRequestId = newId(), options?: CommandOptions): Promise<CommandResult> {
    const reqId = newId();
    if (this.snapshot.connection !== "open") return Promise.resolve(notConnectedResult(reqId));
    const blocked = remoteCommandCapabilityBlock(body, {
      remotePanels: this.remotePanels, remoteSettings: this.remoteSettings, remoteStorageSupported: this.remoteStorageSupported,
      remoteProviderSetup: this.remoteProviderSetup, remoteProviderFlowsSupported: this.remoteProviderFlowsSupported, remoteMcpEdit: this.remoteMcpEdit,
      remoteSourceControl: this.remoteSourceControl, remoteComputerUse: this.remoteComputerUse, remoteDevices: this.remoteDevices,
      remoteSecrets: this.remoteSecrets, remoteMemory: this.remoteMemory, remoteFleetRouting: this.remoteFleetRouting, remoteBots: this.remoteBots,
      remoteSkillsMcp: this.remoteSkillsMcp,
    }, REMOTE_GATE_ERRORS);
    if (blocked) return Promise.resolve(failedCommandResult(reqId, blocked));
    const plan = planCommand(body, {
      cards: this.cardDraft?.cards ?? this.snapshot.state.cards,
      remoteCaps: this.remoteHostCapabilities(),
      remoteDeleteArchiveSupported: this.remoteDeleteArchiveSupported,
      commandTimeoutMs: this.commandTimeoutMs,
      defaultCommandTimeoutMs: HostClientState.DEFAULT_COMMAND_TIMEOUT_MS,
    }, options);
    if (!plan.ok) return Promise.resolve(failedCommandResult(reqId, plan.error));
    const { retain, readOnly } = plan;
    return new Promise((resolve) => {
      // Retained commands (fork_thread, start_thread, git actions, worktree removal, thread deletion, slow cold-start
      // git_status) stay pending while connected; other commands time out after a bound (read-only: retryable
      // timeout; writes: unknown_outcome).
      const timer = retain ? null : setTimeout(() => {
        if (!this.pending.delete(reqId)) return;
        this.pendingReadOnly.delete(reqId);
        this.gitActionProgressListeners.delete(reqId);
        resolve(commandTimeoutResult(reqId, readOnly));
      }, plan.timeoutMs);
      if (readOnly) this.pendingReadOnly.add(reqId);
      if (options?.onGitActionProgress) this.gitActionProgressListeners.set(reqId, options.onGitActionProgress);
      this.pending.set(reqId, (r) => {
        if (timer !== null) clearTimeout(timer);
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
    if (target.machine) this.terminalScopes.set(terminalId, target);
    else this.terminalScopes.delete(terminalId);
  }

  protected resolveTerminalScope(terminalId: string, explicit?: WorkspaceFileScope): OptionalThreadScope {
    return resolveTerminalScope(this.routingCards, terminalId, explicit, this.terminalScopes, this.terminalWatches);
  }

  /** The host status flags REMOTE_THREAD_OPS reads ("since"): every remote* flag of the latest status, the same set the
   * phone runtime passes. */
  protected remoteHostCapabilities(): RemoteHostCapabilities | undefined {
    return this.remoteCaps ?? undefined;
  }

  /** One folder of a workspace (lane P3-F; v1 projects.listEntries with directoryPath): remote scopes always name
   * threadId and machine; local scopes name the thread only when the host takes a thread scope for files. */
  protected workspaceScope(scope?: WorkspaceFileScope): { threadId?: string; machine?: MachineRef } {
    return workspaceScope(this.routingCards, scope, this.workspaceFilesThreadScope);
  }
}

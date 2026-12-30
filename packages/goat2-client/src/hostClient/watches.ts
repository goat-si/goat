import { type HostCapabilityField } from "../computerUsePermissions.ts";
import { remoteThreadOp, type BoardEpoch, type BoardId, type BoardUpdate, type BoardWsAction, type KeybindingEntry, type LiveViewControlState, type LiveViewInputEvent, type LiveViewRemoteGuardAction, type LiveViewRemoteState, type MachineRef, type PreviewFrameEvent, type PullRequestDetail, type PullRequestRef, type SignInChangeKind } from "@goat2/contracts-rs";
import { LIVE_VIEW_DISCONNECTED_ERROR, LIVE_VIEW_INPUT_TIMEOUT_ERROR, attachWatch, createPreviewFrameWatch, createPullRequestWatch, createVcsBranchWatch, createVcsStatusWatch, keybindingsSaveBody, listDesktopAppsBody, liveViewCloseTabBody, liveViewControlBody, liveViewControlOf, liveViewInputFrame, liveViewNavigateBody, liveViewRemoteGuardBody, liveViewRemoteOf, notifyListeners, openWatchSubscription, previewFramesSubscribeFrame, pullRequestSubscribeFrame, stopComputerUseBody, subscribePanelWatch, vcsBranchSubscribeFrame, vcsStatusSubscribeFrame, type PanelGate, type WatchError, type WatchLifecyclePort } from "../watchCommands.ts";
import { awaitHostAnswer, type PendingAnswerPort } from "../settingsCommands.ts";
import { type CommandResult } from "../wire.ts";
import type { ThreadId } from "@goat2/contracts-rs";
import { newId } from "../clientSharedTypes.ts";
import { threadKey } from "../threadIdentity.ts";
import { type PullRequestWatch, type VcsStatusUpdateEvent, type VcsBranchUpdateEvent, type VcsStatusWatch, type VcsBranchWatch, type PreviewFrameSubscribeInput, type LiveViewCloseTabInput, type LiveViewNavigateInput, type LiveViewTargetInput, type PreviewFrameWatch } from "../watchCommands.ts";
import { HostClientFeeds } from "./feeds.ts";
import type { NotificationDismissedFrame } from "./state.ts";
import { type PullRequestRefreshesFeed } from "../pullRequestRefreshes.ts";

type PanelInput = { readonly cwd: string; readonly threadId?: ThreadId; readonly machine?: MachineRef };
const STORAGE_COMPACT_TIMEOUT_MS = 60_000;

export abstract class HostClientWatches extends HostClientFeeds {
  protected get watchPort(): WatchLifecyclePort {
    return { isOpen: this.connectionOpen, send: this.sendFrame, nextSubId: this.nextSubId };
  }
  get answerPort(): PendingAnswerPort {
    return { isOpen: this.connectionOpen, newId, send: this.sendFrame, pending: this.pending, timers: this.timers };
  }
  private get panelGate(): PanelGate {
    return { remotePanels: this.hostFlags.remotePanels, remotePanelsSupported: this.hostFlags.remotePanelsSupported, outdatedError: (machine) => this.remotePanelsOutdatedError(machine) };
  }
  watchPermissionsCapability(cb: (enabled: boolean | null) => void): () => void { return this.hostCapability.watch(cb); }
  watchComputerUseAppsCapability(cb: (enabled: boolean | null) => void): () => void { return this.hostCapability.watch(cb, "computerUseApps"); }
  watchDesktopAppsCapability(cb: (enabled: boolean | null) => void): () => void { return this.hostCapability.watch(cb, "desktopApps"); }
  watchComposerSkillsCapability(cb: (enabled: boolean | null) => void): () => void { return this.hostCapability.watch(cb, "hostStatus"); }
  watchComputerUseTargetsCapability(cb: (enabled: boolean | null) => void): () => void { return this.watchDesktopAppsCapability(cb); }
  listComputerUseApps(threadId: ThreadId): Promise<CommandResult> { return this.command({ type: "list_computer_use_apps", threadId }); }
  listDesktopApps(threadId?: ThreadId, clientRequestId?: string): Promise<CommandResult> { return this.command(listDesktopAppsBody(threadId), clientRequestId); }
  revokeComputerUseApp(threadId: ThreadId, app: string, clientRequestId?: string): Promise<CommandResult> { return this.command({ type: "revoke_computer_use_app", threadId, app }, clientRequestId); }
  stopComputerUse(reason?: string, clientRequestId = newId()): Promise<CommandResult> { return this.command(stopComputerUseBody(reason), clientRequestId); }
  resumeComputerUse(clientRequestId = newId()): Promise<CommandResult> { return this.command({ type: "resume_computer_use" }, clientRequestId); }
  watchKeepAwakeCapability(cb: (enabled: boolean | null) => void): () => void { return this.hostCapability.watch(cb, "keepAwakeWhileAgentsWork"); }
  watchForgeCapability(cb: (enabled: boolean | null) => void): () => void { return this.hostCapability.watch(cb, "forge"); }
  watchVcsLiveStatusCapability(cb: (enabled: boolean | null) => void): () => void { return this.hostCapability.watch(cb, "vcsLiveStatus"); }
  hasVcsLiveStatusCapability(): boolean { return this.hostFlags.vcsLiveStatusSupported === true; }
  watchRemotePanelsCapability(cb: (enabled: boolean | null) => void): () => void { return this.hostCapability.watch(cb, "remotePanels"); }
  hasRemotePanelsCapability(): boolean { return this.hostFlags.remotePanels; }
  watchRemoteSettingsCapability(cb: (enabled: boolean | null) => void): () => void { return this.hostCapability.watch(cb, "remoteSettings"); }
  hasRemoteSettingsCapability(): boolean { return this.hostFlags.remoteSettings; }
  watchRemoteThreadContextCapability(cb: (enabled: boolean | null) => void): () => void { return this.hostCapability.watch(cb, "remoteThreadContext"); }
  watchKeybindingsCapability(cb: (enabled: boolean | null) => void): () => void { return this.hostCapability.watch(cb, "keybindings"); }
  watchStorageMeasureCapability(cb: (enabled: boolean | null) => void): () => void { return this.hostCapability.watch(cb, "storageMeasure"); }
  measureStorage(clientRequestId = newId()): Promise<CommandResult> { return this.command({ type: "measure_storage" }, clientRequestId, { readOnly: true }); }
  watchStorageCompactCapability(cb: (enabled: boolean | null) => void): () => void { return this.hostCapability.watch(cb, "storageCompact"); }
  compactStorage(clientRequestId = newId()): Promise<CommandResult> { return this.command({ type: "compact_storage" }, clientRequestId, { timeoutMs: STORAGE_COMPACT_TIMEOUT_MS }); }
  getKeybindings(clientRequestId = newId()): Promise<CommandResult> { return this.command({ type: "keybindings_get" }, clientRequestId, { readOnly: true }); }
  saveKeybindings(rules: ReadonlyArray<KeybindingEntry>, options?: { readonly ifAbsent?: boolean }, clientRequestId = newId()): Promise<CommandResult> { return this.command(keybindingsSaveBody(rules, options), clientRequestId); }
  watchKeybindingsUpdated(cb: (rules: ReadonlyArray<KeybindingEntry>) => void): () => void { this.keybindingsWatchers.add(cb); return () => { this.keybindingsWatchers.delete(cb); }; }
  watchSignInChanged(cb: (kind: SignInChangeKind) => void): () => void { this.signInChangedWatchers.add(cb); return () => { this.signInChangedWatchers.delete(cb); }; }
  watchNotificationDismissed(cb: (frame: NotificationDismissedFrame) => void): () => void { this.notificationDismissedWatchers.add(cb); return () => { this.notificationDismissedWatchers.delete(cb); }; }
  watchSshConnectCapability(cb: (enabled: boolean | null) => void): () => void { return this.hostCapability.watch(cb, "sshConnect"); }
  watchMachineIdentityCapability(cb: (enabled: boolean | null) => void): () => void { return this.hostCapability.watch(cb, "machineIdentity"); }
  watchTailnetPeersCapability(cb: (enabled: boolean | null) => void): () => void { return this.hostCapability.watch(cb, "tailnetPeers"); }
  watchCodeJoinCapability(cb: (enabled: boolean | null) => void): () => void { return this.hostCapability.watch(cb, "codeJoin"); }
  watchMachineInviteCapability(cb: (enabled: boolean | null) => void): () => void { return this.hostCapability.watch(cb, "machineInvite"); }
  getRemoteThreadContextSupported(): boolean | null { return this.hostFlags.remoteThreadContextSupported; }
  watchBotModelPolicyCapability(cb: (enabled: boolean | null) => void): () => void { return this.hostCapability.watch(cb, "botModelPolicy"); }
  watchBotToolsCapability(cb: (enabled: boolean | null) => void): () => void { return this.hostCapability.watch(cb, "botTools"); }
  watchHostCapability(field: HostCapabilityField, cb: (enabled: boolean | null) => void): () => void { return this.hostCapability.watch(cb, field); }
  watchPullRequestRefreshes(cb: (feed: PullRequestRefreshesFeed) => void): () => void { return this.pullRequestRefreshesFeed.watch(cb); }
  subscribePullRequest(input: PanelInput & { readonly pullRequest: PullRequestRef }, cb: (detail: PullRequestDetail) => void, onError?: (error: WatchError) => void): () => void {
    const watch = createPullRequestWatch(input, this.panelThreadFields(input.threadId, input.machine), cb, onError);
    return attachWatch({ watches: this.pullRequestWatches, subs: this.pullRequestSubs }, watch, this.watchPort, (w) => this.subscribePullRequestWatch(w));
  }
  protected subscribePullRequestWatch(watch: PullRequestWatch) {
    const scope = this.panelThreadFields(watch.threadId, watch.machine);
    subscribePanelWatch({ watches: this.pullRequestWatches, subs: this.pullRequestSubs }, watch, this.watchPort, this.panelGate, "pr", scope, (subId) => pullRequestSubscribeFrame(subId, watch, scope));
  }
  subscribeVcsStatus(input: PanelInput & { readonly includePr?: boolean; readonly includeBranchChanges?: boolean }, cb: (event: VcsStatusUpdateEvent) => void, onError?: (error: WatchError) => void): () => void {
    const watch = createVcsStatusWatch(input, this.panelThreadFields(input.threadId, input.machine), cb, onError);
    return attachWatch({ watches: this.vcsStatusWatches, subs: this.vcsStatusSubs }, watch, this.watchPort, (w) => this.subscribeVcsStatusWatch(w));
  }
  protected subscribeVcsStatusWatch(watch: VcsStatusWatch) {
    const scope = this.panelThreadFields(watch.threadId, watch.machine);
    subscribePanelWatch({ watches: this.vcsStatusWatches, subs: this.vcsStatusSubs }, watch, this.watchPort, this.panelGate, "vcs", scope, (subId) => vcsStatusSubscribeFrame(subId, watch, scope));
  }
  subscribeVcsBranch(input: PanelInput, cb: (event: VcsBranchUpdateEvent) => void, onError?: (error: WatchError) => void): () => void {
    const watch = createVcsBranchWatch(input, this.panelThreadFields(input.threadId, input.machine), cb, onError);
    return attachWatch({ watches: this.vcsBranchWatches, subs: this.vcsBranchSubs }, watch, this.watchPort, (w) => this.subscribeVcsBranchWatch(w));
  }
  protected subscribeVcsBranchWatch(watch: VcsBranchWatch) {
    const scope = this.panelThreadFields(watch.threadId, watch.machine);
    subscribePanelWatch({ watches: this.vcsBranchWatches, subs: this.vcsBranchSubs }, watch, this.watchPort, this.panelGate, "vcsb", scope, (subId) => vcsBranchSubscribeFrame(subId, watch, scope));
  }
  /** Incremented on every disconnect so live picture cards drop retained pixels. */
  getPreviewDisconnectEpoch(): number { return this.previewDisconnectEpoch; }
  subscribePreviewFrames(input: PreviewFrameSubscribeInput, cb: (event: PreviewFrameEvent) => void, onDisconnect?: () => void): () => void {
    const watch = createPreviewFrameWatch(input, this.resolveThreadTarget(input.threadId, input.machine ?? undefined), cb, onDisconnect);
    return attachWatch({ watches: this.previewFrameWatches, subs: this.previewFrameSubs }, watch, this.watchPort, (w) => this.subscribePreviewFrameWatch(w));
  }
  protected subscribePreviewFrameWatch(watch: PreviewFrameWatch) {
    if (watch.remoteMachine && remoteThreadOp("subscribe_preview_frames", this.remoteHostCapabilities())?.remote !== "owner") return;
    openWatchSubscription({ watches: this.previewFrameWatches, subs: this.previewFrameSubs }, watch, this.watchPort, "pf", (subId) => previewFramesSubscribeFrame(subId, watch));
  }
  subscribeLiveViewControl(cb: (control: LiveViewControlState) => void): () => void {
    this.liveViewControlListeners.add(cb);
    return () => { this.liveViewControlListeners.delete(cb); };
  }
  protected notifyLiveViewControlListeners(control: LiveViewControlState): void {
    notifyListeners(this.liveViewControlListeners, control, (error) => this.platform.error("live_view_control_changed listener threw:", error));
  }
  /** Connect sends no initial snapshot; call `liveViewRemoteGuard("status")` to read current state. */
  subscribeLiveViewRemote(cb: (state: LiveViewRemoteState) => void): () => void {
    this.liveViewRemoteListeners.add(cb);
    return () => { this.liveViewRemoteListeners.delete(cb); };
  }
  protected notifyLiveViewRemoteListeners(state: LiveViewRemoteState): void {
    notifyListeners(this.liveViewRemoteListeners, state, (error) => this.platform.error("live_view_remote_changed listener threw:", error));
  }
  private boardUnavailable(): Promise<CommandResult> {
    return Promise.resolve({ type: "command_result", reqId: newId(), ok: false,
      error: { code: "unavailable", reason: "remote_outdated", message: "This host cannot forward boards.", retryable: false } });
  }
  /** One watch per board on this client (a new watch replaces the old); a `resync` update ends it. */
  subscribeBoard(boardId: BoardId, onUpdate: (update: BoardUpdate) => void, cursor?: { readonly afterSeq?: number; readonly epoch?: BoardEpoch; readonly v2?: boolean }, machine?: MachineRef): { readonly answer: Promise<CommandResult>; readonly close: () => void } {
    // An older host may ignore machine and operate on its own board with the same id.
    if (machine && !this.hostFlags.remoteBoard) return { answer: this.boardUnavailable(), close: () => {} };
    const key = threadKey(boardId, machine);
    this.boardListeners.set(key, onUpdate);
    const answer = awaitHostAnswer(this.answerPort, {
      frame: (reqId) => ({ type: "subscribe_board", reqId, boardId, ...(cursor ?? {}), ...(machine && { machine }) }),
      timeoutMs: this.commandTimeoutMs,
    });
    const close = () => {
      if (this.boardListeners.get(key) !== onUpdate) return;
      this.boardListeners.delete(key);
      if (machine && !this.hostFlags.remoteBoard) return;
      void awaitHostAnswer(this.answerPort, { frame: (reqId) => ({ type: "unsubscribe_board", reqId, boardId, ...(machine && { machine }) }), timeoutMs: this.commandTimeoutMs });
    };
    return { answer, close };
  }
  boardAction(action: BoardWsAction, machine?: MachineRef): Promise<CommandResult> {
    if (machine && !this.hostFlags.remoteBoard) return this.boardUnavailable();
    return this.command({ type: "board_action", action, ...(machine && { machine }) });
  }
  subscribeTemporaryWebSessionAlert(cb: (alert: import("@goat2/contracts-rs").TemporaryWebSessionAlert) => void): () => void {
    this.tempWebAlertListeners.add(cb);
    return () => { this.tempWebAlertListeners.delete(cb); };
  }
  protected notifyTemporaryWebSessionAlertListeners(alert: import("@goat2/contracts-rs").TemporaryWebSessionAlert): void {
    notifyListeners(this.tempWebAlertListeners, alert, (error) => this.platform.error("temporary_web_session_alert listener threw:", error));
  }
  async liveViewRemoteGuard(action: LiveViewRemoteGuardAction): Promise<CommandResult> {
    const result = await this.command(liveViewRemoteGuardBody(action));
    const state = liveViewRemoteOf(result);
    if (state) this.notifyLiveViewRemoteListeners(state);
    return result;
  }
  liveViewTakeControl(input: LiveViewTargetInput): Promise<CommandResult> { return this.liveViewControl("live_view_take_control", input); }
  liveViewReleaseControl(input: LiveViewTargetInput): Promise<CommandResult> { return this.liveViewControl("live_view_release_control", input); }
  private async liveViewControl(type: "live_view_take_control" | "live_view_release_control", input: LiveViewTargetInput): Promise<CommandResult> {
    const target = this.resolveThreadTarget(input.threadId, input.machine ?? undefined);
    const result = await this.command(liveViewControlBody(type, target, input));
    const rawControl = liveViewControlOf(result);
    if (rawControl) {
      const control = target.machine
        ? { ...rawControl, threadId: threadKey(rawControl.threadId, target.machine) }
        : rawControl;
      this.notifyLiveViewControlListeners(control);
      if (target.machine && result.ok && result.value) {
        return { ...result, value: { ...result.value, liveViewControl: control } };
      }
    }
    return result;
  }
  async liveViewNavigate(input: LiveViewNavigateInput): Promise<CommandResult> {
    const target = this.resolveThreadTarget(input.threadId, input.machine ?? undefined);
    const result = await this.command(
      liveViewNavigateBody(target, input),
      undefined,
      { timeoutMs: 25_000 },
    );
    const rawControl = liveViewControlOf(result);
    if (rawControl) {
      const control = target.machine
        ? { ...rawControl, threadId: threadKey(rawControl.threadId, target.machine) }
        : rawControl;
      this.notifyLiveViewControlListeners(control);
      if (target.machine && result.ok && result.value) {
        return { ...result, value: { ...result.value, liveViewControl: control } };
      }
    }
    return result;
  }
  liveViewCloseTab(input: LiveViewCloseTabInput): Promise<CommandResult> {
    const target = this.resolveThreadTarget(input.threadId, input.machine ?? undefined);
    return this.command(liveViewCloseTabBody(target, input), undefined, { timeoutMs: 25_000 });
  }
  liveViewInput(input: LiveViewTargetInput & { readonly event: LiveViewInputEvent }): Promise<CommandResult> {
    const target = this.resolveThreadTarget(input.threadId, input.machine ?? undefined);
    return awaitHostAnswer(this.answerPort, {
      frame: (reqId) => liveViewInputFrame(reqId, target, input),
      timeoutMs: this.commandTimeoutMs,
      closedError: LIVE_VIEW_DISCONNECTED_ERROR,
      timeoutError: LIVE_VIEW_INPUT_TIMEOUT_ERROR,
      track: this.pendingReadOnly,
    });
  }
}

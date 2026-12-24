// HostClient layer 6: host capability watches, computer use, and pull request, VCS status/branch, preview frame and live view subscriptions.
// Command bodies, subscription lifecycles and frames live in @goat2/client (watchCommands.ts); this layer plugs this client in.
import { type HostCapabilityField } from "../computerUsePermissions.ts";
import { remoteThreadOp, type BoardEpoch, type BoardId, type BoardUpdate, type BoardWsAction, type KeybindingEntry, type LiveViewControlState, type LiveViewInputEvent, type LiveViewRemoteGuardAction, type LiveViewRemoteState, type MachineRef, type PreviewFrameEvent, type PullRequestDetail, type PullRequestRef, type SignInChangeKind } from "@goat2/contracts-rs";
import { LIVE_VIEW_DISCONNECTED_ERROR, LIVE_VIEW_INPUT_TIMEOUT_ERROR, attachWatch, createPreviewFrameWatch, createPullRequestWatch, createVcsBranchWatch, createVcsStatusWatch, keybindingsSaveBody, listDesktopAppsBody, liveViewCloseTabBody, liveViewControlBody, liveViewControlOf, liveViewInputFrame, liveViewNavigateBody, liveViewRemoteGuardBody, liveViewRemoteOf, notifyListeners, openWatchSubscription, previewFramesSubscribeFrame, pullRequestSubscribeFrame, stopComputerUseBody, subscribePanelWatch, vcsBranchSubscribeFrame, vcsStatusSubscribeFrame, type PanelGate, type WatchError, type WatchLifecyclePort } from "../watchCommands.ts";
import { awaitHostAnswer, type PendingAnswerPort } from "../settingsCommands.ts";
import { type CommandResult } from "../wire.ts";
import type { ClientFrame, ThreadId } from "@goat2/contracts-rs";
import { newId } from "../clientSharedTypes.ts";
import { threadKey } from "../threadIdentity.ts";
import { type PullRequestWatch, type VcsStatusUpdateEvent, type VcsBranchUpdateEvent, type VcsStatusWatch, type VcsBranchWatch, type PreviewFrameSubscribeInput, type LiveViewCloseTabInput, type LiveViewNavigateInput, type LiveViewTargetInput, type PreviewFrameWatch } from "../watchCommands.ts";
import { HostClientFeeds } from "./feeds.ts";
import type { NotificationDismissedFrame } from "./state.ts";
import { type PullRequestRefreshesFeed } from "../pullRequestRefreshes.ts";

type PanelInput = { readonly cwd: string; readonly threadId?: ThreadId; readonly machine?: MachineRef };
/** compact_storage: the host works ten seconds and answers within a minute (crates/goat2-host-ws/src/ws/storage_compact.rs). */
const STORAGE_COMPACT_TIMEOUT_MS = 60_000;

type WithoutReqId<F> = F extends unknown ? Omit<F, "reqId"> : never;
export type ExternalJobReadBody = WithoutReqId<Extract<ClientFrame, { type: "external_job_list" | "external_job_detail" }>>;

export abstract class HostClientWatches extends HostClientFeeds {
  /** This client's socket for @goat2/client watch lifecycles. */
  protected get watchPort(): WatchLifecyclePort {
    return { isOpen: () => this.snapshot.connection === "open", send: (frame) => this.send(frame), nextSubId: (prefix) => `${prefix}-${++this.subCounter}` };
  }
  /** This client's pending map for @goat2/client requests answered by reqId. */
  protected get answerPort(): PendingAnswerPort {
    return { isOpen: () => this.snapshot.connection === "open", newId, send: (frame) => this.send(frame), pending: this.pending, timers: this.timers };
  }
  private get panelGate(): PanelGate {
    return { remotePanels: this.hostFlags.remotePanels, remotePanelsSupported: this.hostFlags.remotePanelsSupported, outdatedError: (machine) => this.remotePanelsOutdatedError(machine) };
  }
  /** The pending computer-use permission capability, watched only while its page is open. */
  watchPermissionsCapability(cb: (enabled: boolean | null) => void): () => void { return this.hostCapability.watch(cb); }
  /** True when the host advertises per-thread computer-use app list/revoke on `host_status.computerUseApps` (C5-47). */
  watchComputerUseAppsCapability(cb: (enabled: boolean | null) => void): () => void { return this.hostCapability.watch(cb, "computerUseApps"); }
  /** True when the host advertises zero-prompt desktop apps listing on `host_status.desktopApps` (G37). */
  watchDesktopAppsCapability(cb: (enabled: boolean | null) => void): () => void { return this.hostCapability.watch(cb, "desktopApps"); }
  /** The composer `$` catalog reads `rescan_global_skills`, which every goat2 host serves (W4-3); it is available once `host_status` arrives (G37). */
  watchComposerSkillsCapability(cb: (enabled: boolean | null) => void): () => void { return this.hostCapability.watch(cb, "hostStatus"); }
  /** `@` Computer Use targets read `list_desktop_apps`, advertised on `host_status.desktopApps` (G37). */
  watchComputerUseTargetsCapability(cb: (enabled: boolean | null) => void): () => void { return this.watchDesktopAppsCapability(cb); }
  listComputerUseApps(threadId: ThreadId): Promise<CommandResult> { return this.command({ type: "list_computer_use_apps", threadId }); }
  /** Zero-TCC-prompt running + installed desktop apps listing for the `@` picker (G37). */
  listDesktopApps(threadId?: ThreadId, clientRequestId?: string): Promise<CommandResult> { return this.command(listDesktopAppsBody(threadId), clientRequestId); }
  revokeComputerUseApp(threadId: ThreadId, app: string, clientRequestId?: string): Promise<CommandResult> { return this.command({ type: "revoke_computer_use_app", threadId, app }, clientRequestId); }
  /** Stops all active computer-use automation on the host (emergency stop). */
  stopComputerUse(reason?: string, clientRequestId = newId()): Promise<CommandResult> { return this.command(stopComputerUseBody(reason), clientRequestId); }
  /** Resumes computer use on the host after an explicit emergency stop. */
  resumeComputerUse(clientRequestId = newId()): Promise<CommandResult> { return this.command({ type: "resume_computer_use" }, clientRequestId); }
  watchKeepAwakeCapability(cb: (enabled: boolean | null) => void): () => void { return this.hostCapability.watch(cb, "keepAwakeWhileAgentsWork"); }
  /** True when the host advertises forge + git-actions support on `host_status.forge` (S12 / P3-G). */
  watchForgeCapability(cb: (enabled: boolean | null) => void): () => void { return this.hostCapability.watch(cb, "forge"); }
  /** True when the host advertises live VCS status/branch subscriptions and isolated upstream refresh. */
  watchVcsLiveStatusCapability(cb: (enabled: boolean | null) => void): () => void { return this.hostCapability.watch(cb, "vcsLiveStatus"); }
  /** Returns whether the current host status advertised `vcsLiveStatus: true`. */
  hasVcsLiveStatusCapability(): boolean { return this.hostFlags.vcsLiveStatusSupported === true; }
  /** True when the host advertises remote-thread Files, terminal, and Git/Version Control routing (`host_status.remotePanels`). */
  watchRemotePanelsCapability(cb: (enabled: boolean | null) => void): () => void { return this.hostCapability.watch(cb, "remotePanels"); }
  /** Returns whether the current host status advertised `remotePanels: true`. */
  hasRemotePanelsCapability(): boolean { return this.hostFlags.remotePanels; }
  /** True when the host advertises machine-scoped remote settings & providers (`host_status.remoteSettings`). */
  watchRemoteSettingsCapability(cb: (enabled: boolean | null) => void): () => void { return this.hostCapability.watch(cb, "remoteSettings"); }
  /** Returns whether the current host status advertised `remoteSettings: true`. */
  hasRemoteSettingsCapability(): boolean { return this.hostFlags.remoteSettings; }
  /** True when the host resolves remote `@thread` composer context records via cross-host peer reads. */
  watchRemoteThreadContextCapability(cb: (enabled: boolean | null) => void): () => void { return this.hostCapability.watch(cb, "remoteThreadContext"); }
  /** host_status.keybindings: this host keeps Settings > Shortcuts' rules in <dataDir>/keybindings.json (P6-K). */
  watchKeybindingsCapability(cb: (enabled: boolean | null) => void): () => void { return this.hostCapability.watch(cb, "keybindings"); }
  /** Whether this host advertises storage measurement. */
  watchStorageMeasureCapability(cb: (enabled: boolean | null) => void): () => void { return this.hostCapability.watch(cb, "storageMeasure"); }
  /** Measures this host's storage without changing it. */
  measureStorage(clientRequestId = newId()): Promise<CommandResult> { return this.command({ type: "measure_storage" }, clientRequestId, { readOnly: true }); }
  /** Whether this host advertises Compact storage (`host_status.storageCompact`). */
  watchStorageCompactCapability(cb: (enabled: boolean | null) => void): () => void { return this.hostCapability.watch(cb, "storageCompact"); }
  /** Moves this host's idle threads into cold storage (`compact_storage`): one pass of about ten seconds, whose answer
   * the host sends within a minute even when a large thread is still being packed. */
  compactStorage(clientRequestId = newId()): Promise<CommandResult> { return this.command({ type: "compact_storage" }, clientRequestId, { timeoutMs: STORAGE_COMPACT_TIMEOUT_MS }); }
  /** This machine's custom keybindings and the file that holds them (`keybindings_get`). */
  getKeybindings(clientRequestId = newId()): Promise<CommandResult> { return this.command({ type: "keybindings_get" }, clientRequestId, { readOnly: true }); }
  /** Replaces this machine's custom keybindings (`keybindings_save`); every local window then hears `keybindings_updated`.
   * `ifAbsent`: only when the host has no keybindings file yet; otherwise it answers the rules it keeps. */
  saveKeybindings(rules: ReadonlyArray<KeybindingEntry>, options?: { readonly ifAbsent?: boolean }, clientRequestId = newId()): Promise<CommandResult> { return this.command(keybindingsSaveBody(rules, options), clientRequestId); }
  /** Subscribes to `keybindings_updated` pushes (a save from any window on this machine). */
  watchKeybindingsUpdated(cb: (rules: ReadonlyArray<KeybindingEntry>) => void): () => void { this.keybindingsWatchers.add(cb); return () => { this.keybindingsWatchers.delete(cb); }; }
  /** Subscribes to `sign_in_changed` pushes: an MCP server or GitHub App sign-in on this machine started, ended or signed
   * out. The frame names only the kind; the watcher reads that status again. Local UI connections only. */
  watchSignInChanged(cb: (kind: SignInChangeKind) => void): () => void { this.signInChangedWatchers.add(cb); return () => { this.signInChangedWatchers.delete(cb); }; }
  /** Subscribes to `notification_dismissed`: a request resolved or a thread was read on some surface (N-2). Sent once
   * this connection reported client presence. */
  watchNotificationDismissed(cb: (frame: NotificationDismissedFrame) => void): () => void { this.notificationDismissedWatchers.add(cb); return () => { this.notificationDismissedWatchers.delete(cb); }; }
  /** host_status.sshConnect: this host answers ssh_hosts_list / ssh_connect / ssh_forget (Add a machine). */
  watchSshConnectCapability(cb: (enabled: boolean | null) => void): () => void { return this.hostCapability.watch(cb, "sshConnect"); }
  /** host_status.machineIdentity: this host answers identity_read / identity_set (owner and machine name). */
  watchMachineIdentityCapability(cb: (enabled: boolean | null) => void): () => void { return this.hostCapability.watch(cb, "machineIdentity"); }
  /** host_status.tailnetPeers: this host answers tailnet_peers_list (this tailnet's machines not in this fleet yet). */
  watchTailnetPeersCapability(cb: (enabled: boolean | null) => void): () => void { return this.hostCapability.watch(cb, "tailnetPeers"); }
  /** host_status.codeJoin: this host answers code_join_start / code_join_finish / code_join_answer (Pen v1.10). */
  watchCodeJoinCapability(cb: (enabled: boolean | null) => void): () => void { return this.hostCapability.watch(cb, "codeJoin"); }
  /** host_status.machineInvite: this host answers machine_invite_create / machine_join_invite (Pen 2 desktop invites). */
  watchMachineInviteCapability(cb: (enabled: boolean | null) => void): () => void { return this.hostCapability.watch(cb, "machineInvite"); }
  getRemoteThreadContextSupported(): boolean | null { return this.hostFlags.remoteThreadContextSupported; }
  /** S5c-C1b host_status.botModelPolicy: send modelOverride / approvedFallbacks only while this is true. */
  watchBotModelPolicyCapability(cb: (enabled: boolean | null) => void): () => void { return this.hostCapability.watch(cb, "botModelPolicy"); }
  /** host_status.botTools (goat2_p7_host_events S1): the host keeps BotProfile.tools and takes update_bot.tools. */
  watchBotToolsCapability(cb: (enabled: boolean | null) => void): () => void { return this.hostCapability.watch(cb, "botTools"); }
  /** Any host_status capability flag by name (null until the host answers). */
  watchHostCapability(field: HostCapabilityField, cb: (enabled: boolean | null) => void): () => void { return this.hostCapability.watch(cb, field); }
  /** The host's pull request refresh epochs (`subscribe_pull_request_refreshes` / `pull_request_refreshes`): read
   * pull request data again whenever `revision` moves. Subscribed only while host_status advertises threadPrTracking. */
  watchPullRequestRefreshes(cb: (feed: PullRequestRefreshesFeed) => void): () => void { return this.pullRequestRefreshesFeed.watch(cb); }
  /** Live `subscribe_pull_request` / `pull_request_changed` subscription (P3-G / S12). */
  subscribePullRequest(input: PanelInput & { readonly pullRequest: PullRequestRef }, cb: (detail: PullRequestDetail) => void, onError?: (error: WatchError) => void): () => void {
    const watch = createPullRequestWatch(input, this.panelThreadFields(input.threadId, input.machine), cb, onError);
    return attachWatch({ watches: this.pullRequestWatches, subs: this.pullRequestSubs }, watch, this.watchPort, (w) => this.subscribePullRequestWatch(w));
  }
  protected subscribePullRequestWatch(watch: PullRequestWatch) {
    const scope = this.panelThreadFields(watch.threadId, watch.machine);
    subscribePanelWatch({ watches: this.pullRequestWatches, subs: this.pullRequestSubs }, watch, this.watchPort, this.panelGate, "pr", scope, (subId) => pullRequestSubscribeFrame(subId, watch, scope));
  }
  /** Live `subscribe_vcs_status` / `vcs_status_changed` subscription (OS watchers + automatic upstream fetch). */
  subscribeVcsStatus(input: PanelInput & { readonly includePr?: boolean; readonly includeBranchChanges?: boolean }, cb: (event: VcsStatusUpdateEvent) => void, onError?: (error: WatchError) => void): () => void {
    const watch = createVcsStatusWatch(input, this.panelThreadFields(input.threadId, input.machine), cb, onError);
    return attachWatch({ watches: this.vcsStatusWatches, subs: this.vcsStatusSubs }, watch, this.watchPort, (w) => this.subscribeVcsStatusWatch(w));
  }
  protected subscribeVcsStatusWatch(watch: VcsStatusWatch) {
    const scope = this.panelThreadFields(watch.threadId, watch.machine);
    subscribePanelWatch({ watches: this.vcsStatusWatches, subs: this.vcsStatusSubs }, watch, this.watchPort, this.panelGate, "vcs", scope, (subId) => vcsStatusSubscribeFrame(subId, watch, scope));
  }
  /** Live `subscribe_vcs_branch` / `vcs_branch_changed` subscription (lightweight `.git/HEAD` watch). */
  subscribeVcsBranch(input: PanelInput, cb: (event: VcsBranchUpdateEvent) => void, onError?: (error: WatchError) => void): () => void {
    const watch = createVcsBranchWatch(input, this.panelThreadFields(input.threadId, input.machine), cb, onError);
    return attachWatch({ watches: this.vcsBranchWatches, subs: this.vcsBranchSubs }, watch, this.watchPort, (w) => this.subscribeVcsBranchWatch(w));
  }
  protected subscribeVcsBranchWatch(watch: VcsBranchWatch) {
    const scope = this.panelThreadFields(watch.threadId, watch.machine);
    subscribePanelWatch({ watches: this.vcsBranchWatches, subs: this.vcsBranchSubs }, watch, this.watchPort, this.panelGate, "vcsb", scope, (subId) => vcsBranchSubscribeFrame(subId, watch, scope));
  }
  /** Monotonic counter incremented on every WebSocket disconnect so live picture cards drop retained pixels. */
  getPreviewDisconnectEpoch(): number { return this.previewDisconnectEpoch; }
  /** Live `subscribe_preview_frames` / `preview_frame` subscription for desktop computer-use cards. A thread on another
   * machine: its machine captures and gates the frames and this host relays them (REMOTE_THREAD_OPS subscribe_preview_frames
   * since remotePreview). Never this host's own desktop for it. */
  subscribePreviewFrames(input: PreviewFrameSubscribeInput, cb: (event: PreviewFrameEvent) => void, onDisconnect?: () => void): () => void {
    const watch = createPreviewFrameWatch(input, this.resolveThreadTarget(input.threadId, input.machine ?? undefined), cb, onDisconnect);
    return attachWatch({ watches: this.previewFrameWatches, subs: this.previewFrameSubs }, watch, this.watchPort, (w) => this.subscribePreviewFrameWatch(w));
  }
  protected subscribePreviewFrameWatch(watch: PreviewFrameWatch) {
    if (watch.remoteMachine && remoteThreadOp("subscribe_preview_frames", this.remoteHostCapabilities())?.remote !== "owner") return;
    openWatchSubscription({ watches: this.previewFrameWatches, subs: this.previewFrameSubs }, watch, this.watchPort, "pf", (subId) => previewFramesSubscribeFrame(subId, watch));
  }
  /** Subscribe to authoritative `live_view_control_changed` updates pushed by the host. */
  subscribeLiveViewControl(cb: (control: LiveViewControlState) => void): () => void {
    this.liveViewControlListeners.add(cb);
    return () => { this.liveViewControlListeners.delete(cb); };
  }
  protected notifyLiveViewControlListeners(control: LiveViewControlState): void {
    notifyListeners(this.liveViewControlListeners, control, (error) => this.platform.error("live_view_control_changed listener threw:", error));
  }
  /** Follow remote viewers' control of this machine's live views (phones and other machines), pushed by the host as
   * `live_view_remote_changed` and answered by every `liveViewRemoteGuard` call. Read the current state with
   * `liveViewRemoteGuard("status")`: connect sends nothing. */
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
  /** Watch a thread board (capability board_ws/1): `answer` is the subscribe's command_result
   * (`value.boardSubscription`, no summary when the owner has no board yet), then `onUpdate` hears each
   * `board_update` committed after its `afterSeq`. Pass the last `seq` and epoch shown to resume after a reconnect;
   * a `resync` update ends the watch. One watch per board on this client: a new one replaces the old. */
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
  /** One board action as the person (post, plan_update, read, members, summary, list_for_thread, join_thread, ...);
   * the answer's `value.boardAction` is the result, a refusal's `error.reason` the board error code. */
  boardAction(action: BoardWsAction, machine?: MachineRef): Promise<CommandResult> {
    if (machine && !this.hostFlags.remoteBoard) return this.boardUnavailable();
    return this.command({ type: "board_action", action, ...(machine && { machine }) });
  }
  /** Reads external jobs (external_jobs/1). The host refuses these frames with a clientRequestId, so they are no command. */
  externalJobRead(body: ExternalJobReadBody): Promise<CommandResult> {
    return awaitHostAnswer(this.answerPort, { frame: (reqId) => ({ ...body, reqId }), timeoutMs: this.commandTimeoutMs, track: this.pendingReadOnly });
  }
  /** Subscribe to real-time `temporary_web_session_alert` notifications pushed by the host. */
  subscribeTemporaryWebSessionAlert(cb: (alert: import("@goat2/contracts-rs").TemporaryWebSessionAlert) => void): () => void {
    this.tempWebAlertListeners.add(cb);
    return () => { this.tempWebAlertListeners.delete(cb); };
  }
  protected notifyTemporaryWebSessionAlertListeners(alert: import("@goat2/contracts-rs").TemporaryWebSessionAlert): void {
    notifyListeners(this.tempWebAlertListeners, alert, (error) => this.platform.error("temporary_web_session_alert listener threw:", error));
  }
  /** Read (`status`), pause, resume or cut remote viewers' control here. This machine's own UI only: the host refuses
   * phones and peers. Listeners hear the state the host answers. */
  async liveViewRemoteGuard(action: LiveViewRemoteGuardAction): Promise<CommandResult> {
    const result = await this.command(liveViewRemoteGuardBody(action));
    const state = liveViewRemoteOf(result);
    if (state) this.notifyLiveViewRemoteListeners(state);
    return result;
  }
  /** Explicitly take interactive control of a live-view desktop or browser surface. */
  liveViewTakeControl(input: LiveViewTargetInput): Promise<CommandResult> { return this.liveViewControl("live_view_take_control", input); }
  /** Release interactive control of a live-view desktop or browser surface ("Give back"). */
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
  /** Open a new tab or navigate an existing browser tab from a remote/hosted live view. */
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
  /** Close a host-served Browser tab the person closed: the thread's machine closes the real tab (its desktop relay or
   * headless browser) and every subscribed client hears `browser_tab_owner` closed. Ok also when it was already gone;
   * an error means the tab is still open. */
  liveViewCloseTab(input: LiveViewCloseTabInput): Promise<CommandResult> {
    const target = this.resolveThreadTarget(input.threadId, input.machine ?? undefined);
    return this.command(liveViewCloseTabBody(target, input), undefined, { timeoutMs: 25_000 });
  }
  /** Dispatch one interactive mouse/wheel/key/text/history/reload event while holding live-view control. */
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

// HostClient layer 6: host capability watches, computer use, and pull request, VCS status/branch, preview frame and live view subscriptions.
import type { HostCapabilityField } from "../computerUsePermissions.ts";
import { remoteThreadOp } from "@goat2/contracts-rs";
import type { CommandResult, ThreadId } from "../wire.ts";
import type { KeybindingEntry, MachineRef } from "@goat2/contracts-rs";
import { newId, type PullRequestWatch, type VcsStatusUpdateEvent, type VcsBranchUpdateEvent, type VcsStatusWatch, type VcsBranchWatch, type PreviewFrameSubscribeInput, type LiveViewTargetInput, type PreviewFrameWatch } from "./shared.ts";
import { HostClientFeeds } from "./feeds.ts";
import type { PullRequestRefreshesFeed } from "../pullRequestRefreshes.ts";

export abstract class HostClientWatches extends HostClientFeeds {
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
  listDesktopApps(threadId?: ThreadId, clientRequestId?: string): Promise<CommandResult> {
    return this.command({ type: "list_desktop_apps", ...(threadId !== undefined ? { threadId } : {}) }, clientRequestId);
  }
  revokeComputerUseApp(threadId: ThreadId, app: string, clientRequestId?: string): Promise<CommandResult> { return this.command({ type: "revoke_computer_use_app", threadId, app }, clientRequestId); }
  /** Stops all active computer-use automation on the host (emergency stop). */
  stopComputerUse(reason?: string, clientRequestId = newId()): Promise<CommandResult> {
    return this.command(
      {
        type: "stop_computer_use",
        ...(reason !== undefined && reason.trim().length > 0 ? { reason } : {}),
      },
      clientRequestId,
    );
  }
  /** Resumes computer use on the host after an explicit emergency stop. */
  resumeComputerUse(clientRequestId = newId()): Promise<CommandResult> {
    return this.command({ type: "resume_computer_use" }, clientRequestId);
  }
  watchKeepAwakeCapability(cb: (enabled: boolean | null) => void): () => void { return this.hostCapability.watch(cb, "keepAwakeWhileAgentsWork"); }
  /** True when the host advertises forge + git-actions support on `host_status.forge` (S12 / P3-G). */
  watchForgeCapability(cb: (enabled: boolean | null) => void): () => void { return this.hostCapability.watch(cb, "forge"); }
  /** True when the host advertises live VCS status/branch subscriptions and isolated upstream refresh. */
  watchVcsLiveStatusCapability(cb: (enabled: boolean | null) => void): () => void { return this.hostCapability.watch(cb, "vcsLiveStatus"); }
  /** Returns whether the current host status advertised `vcsLiveStatus: true`. */
  hasVcsLiveStatusCapability(): boolean { return this.vcsLiveStatusSupported === true; }
  /** True when the host advertises remote-thread Files, terminal, and Git/Version Control routing (`host_status.remotePanels`). */
  watchRemotePanelsCapability(cb: (enabled: boolean | null) => void): () => void { return this.hostCapability.watch(cb, "remotePanels"); }
  /** Returns whether the current host status advertised `remotePanels: true`. */
  hasRemotePanelsCapability(): boolean { return this.remotePanels; }
  /** True when the host advertises machine-scoped remote settings & providers (`host_status.remoteSettings`). */
  watchRemoteSettingsCapability(cb: (enabled: boolean | null) => void): () => void { return this.hostCapability.watch(cb, "remoteSettings"); }
  /** Returns whether the current host status advertised `remoteSettings: true`. */
  hasRemoteSettingsCapability(): boolean { return this.remoteSettings; }
  /** True when the host resolves remote `@thread` composer context records via cross-host peer reads. */
  watchRemoteThreadContextCapability(cb: (enabled: boolean | null) => void): () => void { return this.hostCapability.watch(cb, "remoteThreadContext"); }
  /** host_status.keybindings: this host keeps Settings > Shortcuts' rules in <dataDir>/keybindings.json (P6-K). */
  watchKeybindingsCapability(cb: (enabled: boolean | null) => void): () => void { return this.hostCapability.watch(cb, "keybindings"); }
  /** Whether this host advertises storage measurement. */
  watchStorageMeasureCapability(cb: (enabled: boolean | null) => void): () => void { return this.hostCapability.watch(cb, "storageMeasure"); }
  /** Measures this host's storage without changing it. */
  measureStorage(clientRequestId = newId()): Promise<CommandResult> {
    return this.command({ type: "measure_storage" }, clientRequestId, { readOnly: true });
  }
  /** This machine's custom keybindings and the file that holds them (`keybindings_get`). */
  getKeybindings(clientRequestId = newId()): Promise<CommandResult> {
    return this.command({ type: "keybindings_get" }, clientRequestId, { readOnly: true });
  }
  /** Replaces this machine's custom keybindings (`keybindings_save`); every local window then hears `keybindings_updated`.
   * `ifAbsent`: only when the host has no keybindings file yet; otherwise it answers the rules it keeps. */
  saveKeybindings(rules: ReadonlyArray<KeybindingEntry>, options?: { readonly ifAbsent?: boolean }, clientRequestId = newId()): Promise<CommandResult> {
    return this.command({ type: "keybindings_save", rules: rules.map((rule) => ({ ...rule })), ...(options?.ifAbsent === true ? { ifAbsent: true } : {}) }, clientRequestId);
  }
  /** Subscribes to `keybindings_updated` pushes (a save from any window on this machine). */
  watchKeybindingsUpdated(cb: (rules: ReadonlyArray<KeybindingEntry>) => void): () => void {
    this.keybindingsWatchers.add(cb);
    return () => { this.keybindingsWatchers.delete(cb); };
  }
  /** host_status.sshConnect: this host answers ssh_hosts_list / ssh_connect / ssh_forget (Add a machine). */
  watchSshConnectCapability(cb: (enabled: boolean | null) => void): () => void { return this.hostCapability.watch(cb, "sshConnect"); }
  /** host_status.machineIdentity: this host answers identity_read / identity_set (owner and machine name). */
  watchMachineIdentityCapability(cb: (enabled: boolean | null) => void): () => void { return this.hostCapability.watch(cb, "machineIdentity"); }
  /** host_status.tailnetPeers: this host answers tailnet_peers_list (this tailnet's machines not in this fleet yet). */
  watchTailnetPeersCapability(cb: (enabled: boolean | null) => void): () => void { return this.hostCapability.watch(cb, "tailnetPeers"); }
  /** host_status.codeJoin: this host answers code_join_start / code_join_finish / code_join_answer (Pen v1.10). */
  watchCodeJoinCapability(cb: (enabled: boolean | null) => void): () => void { return this.hostCapability.watch(cb, "codeJoin"); }
  getRemoteThreadContextSupported(): boolean | null { return this.remoteThreadContextSupported; }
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
  subscribePullRequest(
    input: {
      readonly cwd: string;
      readonly pullRequest: import("@goat2/contracts-rs").PullRequestRef;
      readonly threadId?: import("@goat2/contracts-rs").ThreadId;
      readonly machine?: MachineRef;
    },
    cb: (detail: import("@goat2/contracts-rs").PullRequestDetail) => void,
    onError?: (error: { readonly code: string; readonly message: string }) => void,
  ): () => void {
    const scope = this.panelThreadFields(input.threadId, input.machine);
    const watch: PullRequestWatch = {
      cwd: input.cwd,
      pullRequest: input.pullRequest,
      ...(scope.threadId !== undefined ? { threadId: scope.threadId } : {}),
      ...(scope.machine !== undefined ? { machine: scope.machine } : {}),
      subId: null,
      cb,
      ...(onError !== undefined ? { onError } : {}),
    };
    this.pullRequestWatches.add(watch);
    if (this.snapshot.connection === "open") this.subscribePullRequestWatch(watch);
    return () => {
      this.pullRequestWatches.delete(watch);
      if (watch.subId !== null) {
        this.pullRequestSubs.delete(watch.subId);
        if (this.snapshot.connection === "open") this.send({ type: "unsubscribe", subId: watch.subId });
        watch.subId = null;
      }
    };
  }
  protected subscribePullRequestWatch(watch: PullRequestWatch) {
    const scope = this.panelThreadFields(watch.threadId, watch.machine);
    if (scope.machine && !this.remotePanels) {
      if (this.remotePanelsSupported === false) {
        const err = this.remotePanelsOutdatedError(scope.machine);
        watch.onError?.({ code: err.reason, message: err.message });
      }
      return;
    }
    const subId = `pr-${++this.subCounter}`;
    watch.subId = subId;
    this.pullRequestSubs.set(subId, watch);
    this.send({
      type: "subscribe_pull_request",
      subId,
      cwd: watch.cwd,
      pullRequest: watch.pullRequest,
      ...(scope.threadId !== undefined ? { threadId: scope.threadId } : {}),
      ...(scope.machine !== undefined ? { machine: scope.machine } : {}),
    });
  }
  /** Live `subscribe_vcs_status` / `vcs_status_changed` subscription (OS watchers + automatic upstream fetch). */
  subscribeVcsStatus(
    input: {
      readonly cwd: string;
      readonly includePr?: boolean;
      readonly includeBranchChanges?: boolean;
      readonly threadId?: import("@goat2/contracts-rs").ThreadId;
      readonly machine?: MachineRef;
    },
    cb: (event: VcsStatusUpdateEvent) => void,
    onError?: (error: { readonly code: string; readonly message: string }) => void,
  ): () => void {
    const scope = this.panelThreadFields(input.threadId, input.machine);
    const watch: VcsStatusWatch = {
      cwd: input.cwd,
      ...(input.includePr !== undefined ? { includePr: input.includePr } : {}),
      ...(input.includeBranchChanges !== undefined ? { includeBranchChanges: input.includeBranchChanges } : {}),
      ...(scope.threadId !== undefined ? { threadId: scope.threadId } : {}),
      ...(scope.machine !== undefined ? { machine: scope.machine } : {}),
      subId: null,
      cb,
      ...(onError !== undefined ? { onError } : {}),
    };
    this.vcsStatusWatches.add(watch);
    if (this.snapshot.connection === "open") this.subscribeVcsStatusWatch(watch);
    return () => {
      this.vcsStatusWatches.delete(watch);
      if (watch.subId !== null) {
        this.vcsStatusSubs.delete(watch.subId);
        if (this.snapshot.connection === "open") this.send({ type: "unsubscribe", subId: watch.subId });
        watch.subId = null;
      }
    };
  }
  protected subscribeVcsStatusWatch(watch: VcsStatusWatch) {
    const scope = this.panelThreadFields(watch.threadId, watch.machine);
    if (scope.machine && !this.remotePanels) {
      if (this.remotePanelsSupported === false) {
        const err = this.remotePanelsOutdatedError(scope.machine);
        watch.onError?.({ code: err.reason, message: err.message });
      }
      return;
    }
    const subId = `vcs-${++this.subCounter}`;
    watch.subId = subId;
    this.vcsStatusSubs.set(subId, watch);
    this.send({
      type: "subscribe_vcs_status",
      subId,
      cwd: watch.cwd,
      ...(watch.includePr !== undefined ? { includePr: watch.includePr } : {}),
      ...(watch.includeBranchChanges !== undefined ? { includeBranchChanges: watch.includeBranchChanges } : {}),
      ...(scope.threadId !== undefined ? { threadId: scope.threadId } : {}),
      ...(scope.machine !== undefined ? { machine: scope.machine } : {}),
    });
  }
  /** Live `subscribe_vcs_branch` / `vcs_branch_changed` subscription (lightweight `.git/HEAD` watch). */
  subscribeVcsBranch(
    input: {
      readonly cwd: string;
      readonly threadId?: import("@goat2/contracts-rs").ThreadId;
      readonly machine?: MachineRef;
    },
    cb: (event: VcsBranchUpdateEvent) => void,
    onError?: (error: { readonly code: string; readonly message: string }) => void,
  ): () => void {
    const scope = this.panelThreadFields(input.threadId, input.machine);
    const watch: VcsBranchWatch = {
      cwd: input.cwd,
      ...(scope.threadId !== undefined ? { threadId: scope.threadId } : {}),
      ...(scope.machine !== undefined ? { machine: scope.machine } : {}),
      subId: null,
      cb,
      ...(onError !== undefined ? { onError } : {}),
    };
    this.vcsBranchWatches.add(watch);
    if (this.snapshot.connection === "open") this.subscribeVcsBranchWatch(watch);
    return () => {
      this.vcsBranchWatches.delete(watch);
      if (watch.subId !== null) {
        this.vcsBranchSubs.delete(watch.subId);
        if (this.snapshot.connection === "open") this.send({ type: "unsubscribe", subId: watch.subId });
        watch.subId = null;
      }
    };
  }
  protected subscribeVcsBranchWatch(watch: VcsBranchWatch) {
    const scope = this.panelThreadFields(watch.threadId, watch.machine);
    if (scope.machine && !this.remotePanels) {
      if (this.remotePanelsSupported === false) {
        const err = this.remotePanelsOutdatedError(scope.machine);
        watch.onError?.({ code: err.reason, message: err.message });
      }
      return;
    }
    const subId = `vcsb-${++this.subCounter}`;
    watch.subId = subId;
    this.vcsBranchSubs.set(subId, watch);
    this.send({
      type: "subscribe_vcs_branch",
      subId,
      cwd: watch.cwd,
      ...(scope.threadId !== undefined ? { threadId: scope.threadId } : {}),
      ...(scope.machine !== undefined ? { machine: scope.machine } : {}),
    });
  }
  /** Monotonic counter incremented on every WebSocket disconnect so live picture cards drop retained pixels. */
  getPreviewDisconnectEpoch(): number {
    return this.previewDisconnectEpoch;
  }
  /** Live `subscribe_preview_frames` / `preview_frame` subscription for desktop computer-use cards. */
  subscribePreviewFrames(
    input: PreviewFrameSubscribeInput,
    cb: (event: import("@goat2/contracts-rs").PreviewFrameEvent) => void,
    onDisconnect?: () => void,
  ): () => void {
    // A thread on another machine: its machine captures and gates the frames and this host relays them
    // (REMOTE_THREAD_OPS subscribe_preview_frames since remotePreview). Never this host's own desktop for it.
    const target = this.resolveThreadTarget(input.threadId, input.machine ?? undefined);
    const watch: PreviewFrameWatch = {
      threadId: target.threadId,
      remoteMachine: target.machine ?? null,
      ...(input.surface !== undefined ? { surface: input.surface } : {}),
      ...(input.tabId !== undefined ? { tabId: input.tabId } : {}),
      ...(input.bundleId !== undefined ? { bundleId: input.bundleId } : {}),
      ...(input.target !== undefined ? { target: input.target } : {}),
      ...(input.maxWidth !== undefined ? { maxWidth: input.maxWidth } : {}),
      ...(input.frameIntervalMs !== undefined ? { frameIntervalMs: input.frameIntervalMs } : {}),
      subId: null,
      cb,
      ...(onDisconnect ? { onDisconnect } : {}),
    };
    this.previewFrameWatches.add(watch);
    if (this.snapshot.connection === "open") this.subscribePreviewFrameWatch(watch);
    return () => {
      this.previewFrameWatches.delete(watch);
      if (watch.subId !== null) {
        this.previewFrameSubs.delete(watch.subId);
        if (this.snapshot.connection === "open") this.send({ type: "unsubscribe", subId: watch.subId });
        watch.subId = null;
      }
    };
  }
  protected subscribePreviewFrameWatch(watch: PreviewFrameWatch) {
    if (watch.remoteMachine && remoteThreadOp("subscribe_preview_frames", this.remoteHostCapabilities())?.remote !== "owner") return;
    const subId = `pf-${++this.subCounter}`;
    watch.subId = subId;
    this.previewFrameSubs.set(subId, watch);
    this.send({
      type: "subscribe_preview_frames",
      subId,
      threadId: watch.threadId,
      ...(watch.remoteMachine ? { machine: watch.remoteMachine } : {}),
      ...(watch.surface !== undefined ? { surface: watch.surface } : {}),
      ...(watch.tabId !== undefined ? { tabId: watch.tabId } : {}),
      ...(watch.bundleId !== undefined ? { bundleId: watch.bundleId } : {}),
      ...(watch.target !== undefined ? { target: watch.target } : {}),
      ...(watch.maxWidth !== undefined ? { maxWidth: watch.maxWidth } : {}),
      ...(watch.frameIntervalMs !== undefined ? { frameIntervalMs: watch.frameIntervalMs } : {}),
    });
  }
  /** Subscribe to authoritative `live_view_control_changed` updates pushed by the host. */
  subscribeLiveViewControl(
    cb: (control: import("@goat2/contracts-rs").LiveViewControlState) => void,
  ): () => void {
    this.liveViewControlListeners.add(cb);
    return () => {
      this.liveViewControlListeners.delete(cb);
    };
  }
  protected notifyLiveViewControlListeners(control: import("@goat2/contracts-rs").LiveViewControlState): void {
    for (const cb of this.liveViewControlListeners) {
      try { cb(control); }
      catch (error) { console.error("live_view_control_changed listener threw:", error); }
    }
  }
  /** Explicitly take interactive control of a live-view desktop or browser surface. */
  async liveViewTakeControl(input: LiveViewTargetInput): Promise<CommandResult> {
    const target = this.resolveThreadTarget(input.threadId, input.machine ?? undefined);
    const result = await this.command({
      type: "live_view_take_control",
      threadId: target.threadId,
      ...(target.machine ? { machine: target.machine } : {}),
      surface: input.surface,
      ...(input.tabId !== undefined ? { tabId: input.tabId } : {}),
    });
    if (result.ok && result.value?.liveViewControl) {
      this.notifyLiveViewControlListeners(result.value.liveViewControl);
    }
    return result;
  }
  /** Release interactive control of a live-view desktop or browser surface ("Give back"). */
  async liveViewReleaseControl(input: LiveViewTargetInput): Promise<CommandResult> {
    const target = this.resolveThreadTarget(input.threadId, input.machine ?? undefined);
    const result = await this.command({
      type: "live_view_release_control",
      threadId: target.threadId,
      ...(target.machine ? { machine: target.machine } : {}),
      surface: input.surface,
      ...(input.tabId !== undefined ? { tabId: input.tabId } : {}),
    });
    if (result.ok && result.value?.liveViewControl) {
      this.notifyLiveViewControlListeners(result.value.liveViewControl);
    }
    return result;
  }
  /** Dispatch one interactive mouse/wheel/key/text/history/reload event while holding live-view control. */
  liveViewInput(
    input: LiveViewTargetInput & { readonly event: import("@goat2/contracts-rs").LiveViewInputEvent },
  ): Promise<CommandResult> {
    const reqId = newId();
    if (this.snapshot.connection !== "open") {
      return Promise.resolve({
        type: "command_result",
        reqId,
        ok: false,
        error: {
          code: "unavailable",
          reason: "disconnected",
          message: "Lost the connection to the host before it answered.",
          retryable: true,
        },
      });
    }
    const target = this.resolveThreadTarget(input.threadId, input.machine ?? undefined);
    return new Promise<CommandResult>((resolve) => {
      const timer = setTimeout(() => {
        if (!this.pending.delete(reqId)) return;
        this.pendingReadOnly.delete(reqId);
        resolve({
          type: "command_result",
          reqId,
          ok: false,
          error: {
            code: "timeout",
            reason: "client_timeout",
            message: "Timed out waiting for live view input acknowledgement.",
            retryable: true,
          },
        });
      }, this.commandTimeoutMs);
      this.pendingReadOnly.add(reqId);
      this.pending.set(reqId, (result) => {
        clearTimeout(timer);
        this.pendingReadOnly.delete(reqId);
        resolve(result);
      });
      this.send({
        type: "live_view_input",
        reqId,
        threadId: target.threadId,
        ...(target.machine ? { machine: target.machine } : {}),
        surface: input.surface,
        ...(input.tabId !== undefined ? { tabId: input.tabId } : {}),
        event: input.event,
      });
    });
  }
}

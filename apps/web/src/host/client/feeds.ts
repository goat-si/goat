// HostClient layer 5: providers, thread starts and tracked mutations, storage cleanup, projects, fleet, inbox, machine open state, machine interest and usage.
import type { RemoteSettingsFeedState } from "../remoteSettingsFeeds.ts";
import type { RemoteStorageCleanupFeed } from "../remoteStorageCleanup.ts";
import type { StorageCleanupRun, StorageCleanupSettingsPatch } from "../wire.ts";
import type { SourceControlCloneProtocol } from "@goat2/contracts-rs";
import { remoteThreadContextUnsupportedError } from "../remoteThreadContextCapability.ts";
import { getWebLocale } from "../../i18n/index.ts";
import type { CommandBody, CommandResult, ThreadId, UsageLedgerSnapshot } from "../wire.ts";
import type { ServerProviderEntry } from "../../providers/wire.ts";
import type { MachineInterest, MachineRef, WorkspaceRestoreMode } from "@goat2/contracts-rs";
import { backoffCeilingMs, type ElevatedMachineInterest, type MachineInterestHoldOptions } from "@goat2/client";
import { type ProjectsFeed, type ProjectClonesFeed, type FleetFeed, type InboxFeed, INBOX_MAX_RESYNC_ATTEMPTS, INBOX_RESYNC_BACKOFF, INBOX_PARTIAL_STALL_MS, type MachineOpenState, IDLE_MACHINE_OPEN_STATE, type ProviderFeedState, type StorageCleanupFeed, NO_STORAGE_CLEANUP, type CommandOptions, newId } from "./shared.ts";
import { HostClientWorkspace } from "./workspace.ts";
import type { FleetUsageFeed } from "./fleetUsageFeed.ts";
import type { AttentionWatcher } from "./attentionFeed.ts";
import type { MachineProjectsFeed } from "./remoteProjectsFeed.ts";

export abstract class HostClientFeeds extends HostClientWorkspace {
  /** Per-machine providers feed on a remote machine (capability-gated by `host_status.remoteSettings`). */
  onMachineProvidersRefused(machine: MachineRef, cb: (message: string) => void): () => void {
    return this.remoteSettingsFeeds.onProvidersRefused(machine, cb);
  }

  watchMachineProviders(machine: MachineRef, cb: (providers: ServerProviderEntry[]) => void): () => void {
    return this.remoteSettingsFeeds.watchProviders(machine, cb);
  }

  watchMachineProviderState(machine: MachineRef, cb: (state: ProviderFeedState) => void): () => void {
    return this.remoteSettingsFeeds.watchProviderState(machine, cb);
  }

  /** Per-machine settings feed on a remote machine (capability-gated by `host_status.remoteSettings`). */
  watchMachineSettings(machine: MachineRef, cb: (state: RemoteSettingsFeedState) => void): () => void {
    return this.remoteSettingsFeeds.watchSettings(machine, cb);
  }

  /** The host's provider list (providers frame): the latest list now, if any, and every change; resubscribes on reconnect. */
  /** Called when the host refuses the providers subscription (a build without the providers module). */
  onProvidersRefused(cb: (message: string) => void): () => void {
    this.providerRefusalWatchers.add(cb);
    return () => { this.providerRefusalWatchers.delete(cb); };
  }

  watchProviders(cb: (providers: ServerProviderEntry[]) => void): () => void {
    this.providerWatchers.add(cb);
    if (this.providerSubscribers() === 1) this.startProviders();
    else if (this.lastProviders) {
      try { cb(this.lastProviders); } catch (error) { console.warn("[goat2] providers watcher failed", error); }
    }
    return () => { if (this.providerWatchers.delete(cb)) this.releaseProviders(); };
  }

  /**
   * The providers feed as one immutable snapshot per transition, given at once to a new watcher. `live` means the
   * current subscription has sent a list: the transport is live, which says nothing about how fresh a provider's own
   * readings (usage) are. Shares the one wire subscription with watchProviders.
   */
  watchProviderState(cb: (state: ProviderFeedState) => void): () => void {
    this.providerFeedWatchers.add(cb);
    // The first subscriber's start publishes its first state; any later watcher is given the current one.
    if (this.providerSubscribers() === 1) this.startProviders();
    else {
      try { cb(this.providerFeed); } catch (error) { console.warn("[goat2] provider feed watcher failed", error); }
    }
    return () => { if (this.providerFeedWatchers.delete(cb)) this.releaseProviders(); };
  }

  protected providerSubscribers() { return this.providerWatchers.size + this.providerFeedWatchers.size; }
  private startProviders() {
    if (this.snapshot.connection === "open") this.subscribeProviders();
    else this.publishProviderFeed({ status: "disconnected", refusal: null });
  }
  private releaseProviders() {
    if (this.providerSubscribers() > 0) return;
    if (this.providersSubId && this.snapshot.connection === "open") this.send({ type: "unsubscribe", subId: this.providersSubId });
    this.providersSubId = null;
    this.providerFeed = {
      generation: this.providerFeed.generation + 1,
      status: "idle",
      providers: this.providerFeed.providers,
      refusal: null,
      providerHandoff: this.providerFeed.providerHandoff ?? false,
    };
  }
  protected publishProviderFeed(patch: Partial<ProviderFeedState>) {
    this.providerFeed = Object.freeze({ ...this.providerFeed, ...patch });
    if (this.providerFeedQueue) { this.providerFeedQueue.push(this.providerFeed); return; }
    const queue = this.providerFeedQueue = [this.providerFeed];
    try {
      for (let state = queue.shift(); state; state = queue.shift()) {
        for (const cb of [...this.providerFeedWatchers]) {
          if (!this.providerFeedWatchers.has(cb)) continue;
          try { cb(state); } catch (error) { console.warn("[goat2] provider feed watcher failed", error); }
        }
      }
    } finally { this.providerFeedQueue = null; }
  }
  protected subscribeProviders() {
    this.providersSubId = `providers-${++this.subCounter}`;
    this.publishProviderFeed({ generation: this.providerFeed.generation + 1, status: "connecting", refusal: null });
    this.send({ type: "subscribe_providers", subId: this.providersSubId });
  }

  getThreadWorkspaceStatus(threadId: string): Promise<CommandResult> {
    return this.command({ type: "get_thread_workspace_status", threadId });
  }

  listWorktrees(input: { repo?: string } = {}): Promise<CommandResult> {
    return this.command({ type: "list_worktrees", ...input });
  }

  subscribeStart = (listener: () => void) => { this.startListeners.add(listener); return () => { this.startListeners.delete(listener); }; };
  isStartPending = () => this.startAttempt?.pending != null;

  startThread(body: CommandBody<"start_thread">): Promise<CommandResult> {
    const unsupportedRemote = remoteThreadContextUnsupportedError(
      body.contextRecords ?? [],
      this.remoteThreadContextSupported,
      getWebLocale(),
    );
    if (unsupportedRemote) {
      return Promise.resolve({
        type: "command_result",
        reqId: newId(),
        ok: false,
        error: {
          code: "failed_precondition",
          reason: "remote_thread_context_unsupported",
          message: unsupportedRemote,
          retryable: false,
        },
      });
    }
    const fingerprint = JSON.stringify(body);
    const attempt = this.startAttempt;
    // The wire does not identify a host process, so even a reconnected host with the
    // same card epoch cannot prove it still has this in-memory reservation.
    const uncertainId = this.uncertainStarts.get(fingerprint);
    if (uncertainId) {
      return Promise.resolve({ type: "command_result", reqId: newId(), ok: false, error: { code: "unknown_outcome", reason: "unknown_outcome", message: `This thread may have started. Check the sidebar for it. This draft cannot be started again, but you can start a different draft. Request key: ${uncertainId}`, retryable: false } });
    }
    if (attempt && attempt.fingerprint !== fingerprint) {
      return Promise.resolve({ type: "command_result", reqId: newId(), ok: false, error: { code: "unknown_outcome", reason: "unknown_outcome", message: "The previous thread start is still pending. Wait for its result before starting another.", retryable: false } });
    }
    if (attempt?.pending) return attempt.pending;
    const current = { fingerprint, id: newId(), pending: null as Promise<CommandResult> | null };
    this.startAttempt = current;
    current.pending = this.command(body, current.id).then(result => {
      current.pending = null;
      if (!result.ok && (result.error?.code === "unknown_outcome" || result.error?.reason === "unknown_outcome")) {
        this.uncertainStarts.set(fingerprint, current.id);
        result = { ...result, error: { ...result.error!, code: "unknown_outcome", message: `This thread may have started. Check the sidebar for it. This draft cannot be started again, but you can start a different draft. Request key: ${current.id}`, retryable: false } };
      }
      this.startAttempt = null;
      for (const listener of this.startListeners) listener();
      return result;
    });
    for (const listener of this.startListeners) listener();
    return current.pending;
  }

  /** Identical pending mutations share one request; after an unknown outcome the same action is refused, because a
   * reconnected host cannot prove whether the first request applied. */
  protected trackedMutation(body: CommandBody, requestedId?: string, options?: CommandOptions): Promise<CommandResult> {
    const fingerprint = JSON.stringify(body);
    const attempt = this.mutationAttempts.get(fingerprint) ?? { id: requestedId ?? newId(), pending: null, uncertain: false };
    if (attempt.pending) return attempt.pending;
    if (attempt.uncertain) {
      return Promise.resolve({ type: "command_result", reqId: newId(), ok: false, error: { code: "unknown_outcome", reason: "unknown_outcome", message: `The previous action may have completed. Check its state before trying again. Request key: ${attempt.id}`, retryable: false } });
    }
    this.mutationAttempts.set(fingerprint, attempt);
    const pending = this.command(body, attempt.id, options).then((result) => {
      attempt.pending = null;
      if (!result.ok && (result.error?.code === "unknown_outcome" || result.error?.reason === "unknown_outcome")) attempt.uncertain = true;
      else this.mutationAttempts.delete(fingerprint);
      return result;
    });
    attempt.pending = pending;
    return pending;
  }

  deleteThread(threadId: string, machine?: { nodeId: string; name: string }): Promise<CommandResult> {
    return this.trackedMutation({ type: "delete_thread", threadId, ...(machine ? { machine } : {}) });
  }

  removeWorktree(target: { path: string; threadId?: never; machine?: never } | { threadId: string; path?: never; machine?: MachineRef }, opts: Pick<CommandBody<"remove_worktree">, "force" | "deleteBranch" | "deleteUnsavedBranch"> = {}): Promise<CommandResult> {
    return this.trackedMutation({ type: "remove_worktree", ...target, ...opts });
  }

  restoreThreadWorkspace(threadId: string, mode: WorkspaceRestoreMode): Promise<CommandResult> {
    return this.command({ type: "restore_thread_workspace", threadId, mode });
  }

  /** C5-37 storage cleanup report feed; the latest state is replayed to a new watcher. With `machine` (another
   * machine of this fleet), that machine's feed, sent only to a host advertising host_status.remoteStorage. */
  watchStorageCleanup(cb: (feed: StorageCleanupFeed) => void, machine?: MachineRef): () => void {
    if (machine) return this.watchMachineStorageCleanup(machine, cb);
    this.cleanupWatchers.add(cb);
    cb(this.cleanupFeed);
    if (this.cleanupWatchers.size === 1 && this.snapshot.connection === "open") this.subscribeStorageCleanup();
    return () => {
      this.cleanupWatchers.delete(cb);
      if (this.cleanupWatchers.size === 0 && this.cleanupSubId) {
        if (this.snapshot.connection === "open") this.send({ type: "unsubscribe", subId: this.cleanupSubId });
        this.cleanupSubId = null;
        this.cleanupFeed = NO_STORAGE_CLEANUP;
        this.resetCleanupRuns();
      }
    };
  }
  protected subscribeStorageCleanup() {
    this.cleanupSubId = "storage-cleanup-" + (++this.subCounter);
    this.send({ type: "subscribe_storage_cleanup", subId: this.cleanupSubId });
  }
  /** A closed or refused feed (or a host that restarted) numbers its runs afresh: forget what this one saw. */
  protected resetCleanupRuns() {
    this.cleanupRunEnds.clear();
    this.cleanupRunHighest = 0;
  }
  protected setCleanupFeed(feed: StorageCleanupFeed) {
    this.cleanupFeed = feed;
    for (const cb of this.cleanupWatchers) cb(feed);
  }
  async respondWorktreeCleanupPreview(input: { previewId: string; response: "seen" | "confirm" }): Promise<CommandResult> {
    const background = this.storageCleanupBackgroundSupported;
    const body: CommandBody = { type: "respond_worktree_cleanup_preview", previewId: input.previewId, response: input.response, ...(background ? { background: true } : {}) };
    if (!background) {
      // An older host answers a confirm after the whole run (scan, then move every matched worktree), which takes minutes
      // on a busy machine: keep it pending while connected. The panel offers no second confirm while one runs (seam
      // worktreeCleanup.tsx); after a lost connection the person may confirm the same preview again, which a reconnected
      // host runs for whatever still matches.
      return this.command(body, undefined, input.response === "confirm" ? { retainWhileConnected: true } : undefined);
    }
    // Lane WC: the host answers once the run is accepted (a confirm during a run joins it); a confirm then follows the
    // run on the cleanup feed, so its answer still means "done" (or carries the run's error), as on an older host.
    const result = await this.command(body);
    return input.response === "confirm" ? this.untilCleanupRunEnds(result) : result;
  }
  /** Settings > Storage Delete now: run_storage_cleanup, answered after the run (its report or its error). On a host
   * with background answers the request returns at once and the run is followed on the cleanup feed; an older host
   * answers after the run, so the request stays pending while connected. */
  async runStorageCleanup(machine?: MachineRef): Promise<CommandResult> {
    if (machine) return (await this.remoteStorage.run(machine)) as CommandResult;
    if (!this.storageCleanupBackgroundSupported) {
      return this.command({ type: "run_storage_cleanup" }, undefined, { retainWhileConnected: true });
    }
    return this.untilCleanupRunEnds(await this.command({ type: "run_storage_cleanup", background: true }));
  }
  /** A background cleanup answer, completed with the run's end from the cleanup feed: ok with the run's report, or the
   * run's error. A feed that closes first (connection lost) answers unknown_outcome, as a lost request would. */
  private async untilCleanupRunEnds(result: CommandResult): Promise<CommandResult> {
    const run = result.ok ? result.value?.storageCleanupRun : undefined;
    if (!result.ok || !run) return result;
    // A joined run may already have ended (its end is in the answer): that end is the outcome.
    const ended = run.state !== "running" ? run : await this.waitForStorageCleanupRun(run);
    if (ended === null) {
      return { type: "command_result", reqId: result.reqId, ok: false, error: { code: "unknown_outcome", reason: "no_answer", message: "Lost the connection while cleanup ran; it may still finish. Check before trying again.", retryable: false } };
    }
    if (ended.error) {
      return { type: "command_result", reqId: result.reqId, ok: false, error: { code: "internal", reason: "cleanup_failed", message: ended.error, retryable: true } };
    }
    // Only the report that run made (it names the run) is its report; an older or newer one is not.
    const { storageCleanupReport: _accepted, ...value } = result.value ?? {};
    const report = this.cleanupFeed.report?.runId === ended.runId ? this.cleanupFeed.report : null;
    return { ...result, value: { ...value, storageCleanupRun: ended, ...(report ? { storageCleanupReport: report } : {}) } };
  }
  /** Resolves with `run` once the cleanup feed shows it ended (also after the next run started: the host resends the
   * ends a subscriber missed, as far back as it keeps them), or null when its end can no longer arrive: a later run
   * shows up without it, or the feed is refused or closes first. */
  private waitForStorageCleanupRun(run: StorageCleanupRun): Promise<StorageCleanupRun | null> {
    const runId = run.runId;
    if (this.snapshot.connection !== "open") return Promise.resolve(null);
    const known = this.cleanupRunEnds.get(runId);
    if (known) return Promise.resolve(known);
    return new Promise((resolve) => {
      let settled = false;
      let registering = true;
      let stop: (() => void) | null = null;
      const settle = (value: StorageCleanupRun | null) => {
        if (settled) return;
        settled = true;
        resolve(value);
        if (stop) queueMicrotask(stop);
      };
      const check = (feed: StorageCleanupFeed) => {
        const ended = this.cleanupRunEnds.get(runId);
        if (ended) return settle(ended);
        if (feed.run?.runId === runId && feed.run.state !== "running") return settle(feed.run);
        // A later run without this one's end: the host no longer keeps it (or it was never sent).
        if (this.cleanupRunHighest > run.number) return settle(null);
        // Not ready with no subscription: refused, or the connection closed (both reset the feed).
        if (!feed.ready && this.cleanupSubId === null) settle(null);
      };
      stop = this.watchStorageCleanup((feed) => {
        // The replay during registration comes before this watch subscribed; judge the state after it.
        if (!registering) check(feed);
      });
      registering = false;
      check(this.cleanupFeed);
      if (settled) queueMicrotask(stop);
    });
  }
  /** Another machine's cleanup feed with why it is not live (refusal), for Settings > Storage on that machine. */
  watchMachineStorageCleanup(machine: MachineRef, cb: (feed: RemoteStorageCleanupFeed) => void): () => void {
    return this.remoteStorage.watch(machine, cb);
  }
  /** v1 WorktreeCleanupPreviewPanel's Turn off: update_settings with a storageCleanup patch (C5-37). */
  updateStorageCleanupSettings(storageCleanup: StorageCleanupSettingsPatch, machine?: MachineRef): Promise<CommandResult> {
    return this.command({ type: "update_settings", storageCleanup, ...(machine ? { machine } : {}) });
  }
  /** Update one or more host settings fields via `update_settings` (e.g. `computerUseEnabled`). */
  updateSettings(patch: Omit<CommandBody<"update_settings">, "type">, clientRequestId?: string): Promise<CommandResult> {
    return this.command({ type: "update_settings", ...patch }, clientRequestId);
  }

  watchProjectClones(cb: (feed: ProjectClonesFeed) => void): () => void {
    this.projectCloneWatchers.add(cb);
    if (this.projectCloneWatchers.size === 1 && this.snapshot.connection === "open") this.subscribeProjectClones();
    else if (this.lastProjectClones) cb(this.lastProjectClones);
    return () => {
      this.projectCloneWatchers.delete(cb);
      if (this.projectCloneWatchers.size > 0) return;
      if (this.projectClonesSubId && this.snapshot.connection === "open") this.send({ type: "unsubscribe", subId: this.projectClonesSubId });
      this.projectClonesSubId = null;
    };
  }
  protected subscribeProjectClones() {
    this.projectClonesSubId = `project-clones-${++this.subCounter}`;
    this.send({ type: "subscribe_project_clones", subId: this.projectClonesSubId });
  }
  protected publishProjectClones(feed: ProjectClonesFeed) {
    this.lastProjectClones = feed;
    for (const cb of this.projectCloneWatchers) cb(feed);
  }
  cloneProject(input: { remoteUrl: string; destinationPath: string; title?: string; protocol?: SourceControlCloneProtocol }, clientRequestId?: string): Promise<CommandResult> {
    return this.command({ type: "clone_project", ...input }, clientRequestId);
  }
  cancelProjectClone(cloneId: string, clientRequestId?: string): Promise<CommandResult> {
    return this.command({ type: "cancel_project_clone", cloneId }, clientRequestId);
  }

  /**
   * The host's projects; the latest feed is replayed to a new watcher. With `machine`: that machine's own projects,
   * read there by this host (remoteProjectsFeed.ts), with the relay's state.
   */
  watchProjects(cb: (feed: ProjectsFeed) => void): () => void;
  watchProjects(cb: (feed: MachineProjectsFeed) => void, machine: MachineRef): () => void;
  watchProjects(cb: ((feed: ProjectsFeed) => void) | ((feed: MachineProjectsFeed) => void), machine?: MachineRef): () => void {
    if (machine) return this.remoteProjectsFeed.watch(machine, cb as (feed: MachineProjectsFeed) => void);
    return this.watchLocalProjects(cb as (feed: ProjectsFeed) => void);
  }
  private watchLocalProjects(cb: (feed: ProjectsFeed) => void): () => void {
    this.projectWatchers.add(cb);
    if (this.projectWatchers.size === 1 && this.snapshot.connection === "open") this.subscribeProjects();
    else if (this.lastProjects) cb(this.lastProjects);
    return () => {
      this.projectWatchers.delete(cb);
      if (this.projectWatchers.size > 0) return;
      if (this.projectsSubId && this.snapshot.connection === "open") this.send({ type: "unsubscribe", subId: this.projectsSubId });
      this.projectsSubId = null;
    };
  }
  protected subscribeProjects() {
    this.projectsSubId = `projects-${++this.subCounter}`;
    this.send({ type: "subscribe_projects", subId: this.projectsSubId });
  }
  protected publishProjects(feed: ProjectsFeed) {
    this.lastProjects = feed;
    for (const cb of this.projectWatchers) cb(feed);
  }

  /**
   * The fleet; the latest feed is replayed to a new watcher. One subscription however many views watch; it is renewed
   * only on reconnect (never on focus or visibility), and the last snapshot stays shown meanwhile.
   */
  watchFleet(cb: (feed: FleetFeed) => void): () => void {
    this.fleetWatchers.add(cb);
    if (this.fleetWatchers.size === 1 && this.fleetSubId === null && this.snapshot.connection === "open") this.subscribeFleet();
    if (this.lastFleet) cb(this.lastFleet);
    return () => {
      this.fleetWatchers.delete(cb);
      if (this.fleetWatchers.size > 0) return;
      if (this.fleetSubId && this.snapshot.connection === "open") this.send({ type: "unsubscribe", subId: this.fleetSubId });
      this.fleetSubId = null;
    };
  }
  protected subscribeFleet() {
    this.fleetSubId = `fleet-${++this.subCounter}`;
    this.send({ type: "subscribe_fleet", subId: this.fleetSubId });
  }

  /**
   * Every machine's provider limits (subscribe_fleet_usage, fleetUsageFeed.ts); the latest feed is replayed to a new
   * watcher. An offline machine keeps its last readings with its state and lastSeenAt.
   */
  watchFleetUsage(cb: (feed: FleetUsageFeed) => void): () => void {
    return this.fleetUsageFeed.watch(cb);
  }
  protected publishFleet(feed: FleetFeed) {
    this.lastFleet = feed;
    for (const cb of this.fleetWatchers) cb(feed);
  }

  /**
   * The host's bot attention events (`subscribe_attention`, attentionFeed.ts). Shared across watchers, resumed after a
   * reconnect from the newest sequence seen, unsubscribed when the last watcher leaves.
   */
  watchAttention(watcher: AttentionWatcher): () => void {
    return this.attentionFeed.watch(watcher);
  }

  /**
   * The host's canonical decision inbox (`subscribe_inbox`, `acceptParts: true`). Shared across watchers,
   * renewed on reconnect, and unsubscribed cleanly when the last watcher leaves.
   */
  watchInbox(cb: (feed: InboxFeed) => void): () => void {
    this.inboxWatchers.add(cb);
    if (this.inboxWatchers.size === 1 && this.inboxSubId === null && this.snapshot.connection === "open") {
      this.inboxResyncAttempts = 0;
      this.subscribeInbox();
    }
    if (this.lastInbox !== null) cb(this.lastInbox);
    return () => {
      this.inboxWatchers.delete(cb);
      if (this.inboxWatchers.size > 0) return;
      this.clearInboxResyncTimer();
      this.clearInboxPartial();
      this.inboxResyncAttempts = 0;
      this.lastInbox = null;
      if (this.inboxSubId && this.snapshot.connection === "open") {
        this.send({ type: "unsubscribe", subId: this.inboxSubId });
      }
      this.inboxSubId = null;
    };
  }
  private clearInboxPartialStallTimer() {
    if (this.inboxPartialStallTimer !== null) {
      clearTimeout(this.inboxPartialStallTimer);
      this.inboxPartialStallTimer = null;
    }
  }
  protected clearInboxPartial() {
    this.clearInboxPartialStallTimer();
    this.inboxPartial = null;
  }
  protected armInboxPartialStallTimer(snapshotId: string, subId: string) {
    this.clearInboxPartialStallTimer();
    this.inboxPartialStallTimer = setTimeout(() => {
      this.inboxPartialStallTimer = null;
      if (
        this.inboxPartial !== null &&
        this.inboxPartial.snapshotId === snapshotId &&
        this.inboxSubId === subId
      ) {
        this.scheduleInboxResync(`Timed out waiting for next inbox snapshot part for ${snapshotId}.`);
      }
    }, INBOX_PARTIAL_STALL_MS);
  }
  protected clearInboxResyncTimer() {
    if (this.inboxResyncTimer !== null) {
      clearTimeout(this.inboxResyncTimer);
      this.inboxResyncTimer = null;
    }
  }
  protected subscribeInbox() {
    this.clearInboxResyncTimer();
    this.clearInboxPartial();
    this.inboxSubId = `inbox-${++this.subCounter}`;
    this.send({ type: "subscribe_inbox", subId: this.inboxSubId, acceptParts: true });
  }
  protected scheduleInboxResync(reason: string) {
    this.clearInboxResyncTimer();
    this.clearInboxPartial();
    const staleSubId = this.inboxSubId;
    this.inboxSubId = null;
    if (staleSubId && this.snapshot.connection === "open") {
      this.send({ type: "unsubscribe", subId: staleSubId });
    }
    if (this.inboxWatchers.size === 0 || this.snapshot.connection !== "open") return;
    this.inboxResyncAttempts += 1;
    if (this.inboxResyncAttempts > INBOX_MAX_RESYNC_ATTEMPTS) {
      this.publishInbox({ loaded: false, items: [], unavailable: reason });
      return;
    }
    const delayMs = backoffCeilingMs(this.inboxResyncAttempts - 1, INBOX_RESYNC_BACKOFF);
    this.inboxResyncTimer = setTimeout(() => {
      this.inboxResyncTimer = null;
      if (this.inboxWatchers.size > 0 && this.snapshot.connection === "open" && this.inboxSubId === null) {
        this.subscribeInbox();
      }
    }, delayMs);
  }
  protected publishInbox(feed: InboxFeed) {
    this.lastInbox = feed;
    for (const cb of [...this.inboxWatchers]) {
      if (this.inboxWatchers.has(cb)) cb(feed);
    }
  }

  /** Connect or reuse a remote machine's Pen 2 link and fetch its status. */
  override openMachine(machine: MachineRef, clientRequestId = newId()): Promise<CommandResult> {
    const nodeId = machine.nodeId;
    const gen = (this.machineOpenGen.get(nodeId) ?? 0) + 1;
    this.machineOpenGen.set(nodeId, gen);
    this.setMachineOpenState(nodeId, { status: "opening", machine });
    const pending = this.command({ type: "open_machine", machine }, clientRequestId);
    return pending.then((result) => {
      if (this.machineOpenGen.get(nodeId) === gen) {
        if (result.ok) {
          this.setMachineOpenState(nodeId, { status: "open", machine });
        } else {
          this.setMachineOpenState(nodeId, {
            status: "error",
            machine,
            error: result.error ?? {
              code: "unknown_outcome",
              reason: "open_machine_failed",
              message: "Could not connect to this machine.",
              retryable: true,
            },
          });
        }
      }
      return result;
    });
  }

  /** Latest `open_machine` status for `nodeId` on the current host connection. */
  getMachineOpenState(nodeId: string): MachineOpenState {
    return this.machineOpenStates.get(nodeId) ?? IDLE_MACHINE_OPEN_STATE;
  }

  /** Subscribe to `open_machine` status transitions for `nodeId`. */
  watchMachineOpenState(nodeId: string, cb: () => void): () => void {
    let watchers = this.machineOpenWatchers.get(nodeId);
    if (!watchers) {
      watchers = new Set();
      this.machineOpenWatchers.set(nodeId, watchers);
    }
    watchers.add(cb);
    return () => {
      watchers?.delete(cb);
      if (watchers && watchers.size === 0) {
        this.machineOpenWatchers.delete(nodeId);
      }
    };
  }

  private setMachineOpenState(nodeId: string, next: MachineOpenState): void {
    this.machineOpenStates.set(nodeId, next);
    const watchers = this.machineOpenWatchers.get(nodeId);
    if (!watchers) return;
    for (const cb of [...watchers]) cb();
  }

  protected override clearMachineOpenState(nodeId: string): void {
    const gen = (this.machineOpenGen.get(nodeId) ?? 0) + 1;
    this.machineOpenGen.set(nodeId, gen);
    if (!this.machineOpenStates.delete(nodeId)) return;
    const watchers = this.machineOpenWatchers.get(nodeId);
    if (!watchers) return;
    for (const cb of [...watchers]) cb();
  }

  protected resetMachineOpenStates(): void {
    const affected = new Set<string>([
      ...this.machineOpenStates.keys(),
      ...this.machineOpenGen.keys(),
    ]);
    for (const nodeId of affected) {
      this.machineOpenGen.set(nodeId, (this.machineOpenGen.get(nodeId) ?? 0) + 1);
    }
    if (this.machineOpenStates.size === 0) return;
    const notified = [...this.machineOpenStates.keys()];
    this.machineOpenStates.clear();
    for (const nodeId of notified) {
      const watchers = this.machineOpenWatchers.get(nodeId);
      if (!watchers) continue;
      for (const cb of [...watchers]) cb();
    }
  }

  /** Revert (or undo a revert of) a thread's workspace checkpoint via `revert_checkpoint`. */
  revertCheckpoint(
    input:
      | {
          readonly threadId: ThreadId;
          readonly turn: number;
          readonly restoreFiles: boolean;
          readonly undo?: false;
        }
      | {
          readonly threadId: ThreadId;
          readonly restoreFiles: boolean;
          readonly undo: true;
        },
    clientRequestId?: string,
  ): Promise<CommandResult> {
    const body =
      input.undo === true
        ? ({
            type: "revert_checkpoint",
            threadId: input.threadId,
            restoreFiles: input.restoreFiles,
            undo: true,
          } as const)
        : ({
            type: "revert_checkpoint",
            threadId: input.threadId,
            turn: input.turn,
            restoreFiles: input.restoreFiles,
          } as const);
    return clientRequestId === undefined ? this.command(body) : this.command(body, clientRequestId);
  }

  /** Elevate (`focus`/`visible`) or demote (`summary`) this UI connection's interest in a remote machine. */
  override setMachineInterest(machine: MachineRef, level: MachineInterest, clientRequestId = newId()): Promise<CommandResult> {
    return this.command({ type: "set_machine_interest", machine, level }, clientRequestId);
  }

  /** Hold elevated interest in a remote machine until the returned release callback runs. */
  holdMachineInterest(
    machine: MachineRef,
    level: ElevatedMachineInterest,
    options?: MachineInterestHoldOptions,
  ): () => void {
    return this.machineInterest.hold(machine, level, options);
  }

  /** Inform the machine-interest coordinator whether the document is hidden. */
  setDocumentHidden(hidden: boolean): void {
    this.machineInterest.setDocumentHidden(hidden);
  }

  /**
   * Ref-counted lazy subscription to the host's local CLI usage ledger (`subscribe_usage`).
   * Subscribes on the first watcher, re-subscribes on reconnect while watchers > 0, and
   * unsubscribes when the last watcher unmounts. Older hosts returning `unknown_frame` or
   * `not_available` are tolerated cleanly without disrupting the connection.
   */
  watchUsageLedger(): () => void {
    this.usageWatchers += 1;
    if (this.usageWatchers === 1 && this.usageSubId === null && this.snapshot.connection === "open") {
      this.subscribeUsage();
    }
    let active = true;
    return () => {
      if (!active) return;
      active = false;
      this.usageWatchers = Math.max(0, this.usageWatchers - 1);
      if (this.usageWatchers > 0) return;
      if (this.usageSubId !== null && this.snapshot.connection === "open") {
        this.send({ type: "unsubscribe", subId: this.usageSubId });
      }
      this.usageSubId = null;
    };
  }
  protected subscribeUsage() {
    this.usageSubId = `usage-${++this.subCounter}`;
    this.send({ type: "subscribe_usage", subId: this.usageSubId });
  }

  /**
   * Requests a fresh scan of the host's local CLI usage ledger (`query_usage { refresh: true }`).
   * Updates `snapshot.usageLedger` on reply and resolves to `null` cleanly on older hosts or disconnect.
   */
  refreshUsageLedger(): Promise<UsageLedgerSnapshot | null> {
    if (this.snapshot.connection !== "open") return Promise.resolve(null);
    const reqId = newId();
    return new Promise((resolve) => {
      const timer = setTimeout(() => {
        if (!this.usagePending.delete(reqId)) return;
        resolve(null);
      }, this.commandTimeoutMs);
      this.usagePending.set(reqId, { resolve, timer });
      this.send({ type: "query_usage", reqId, refresh: true });
    });
  }
}

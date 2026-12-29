import { orchestrationChangeCommand, type ThreadGroupsFeed } from "../threadGroups.ts";
import type { GroupRollups } from "../groupRollups.ts";
import type { OrchestrationRequest } from "@goat2/contracts-rs";
// HostClient layer 5: providers, thread starts and tracked mutations, storage cleanup, projects, fleet, inbox, machine open state, machine interest and usage.
// The feed logic is @goat2/client feedCommands.ts; this layer gives it slots over the HostClient fields and the socket.
import { type RemoteSettingsFeedState } from "../remoteSettingsFeeds.ts";
import { type RemoteStorageCleanupFeed } from "../remoteStorageCleanup.ts";
import type { CommandBody, CommandResult } from "../wire.ts";
import type { MachineInterest, MachineRef, ServerProviderEntry, SourceControlCloneProtocol, StorageCleanupRun, StorageCleanupSettingsPatch, UsageLedgerSnapshot, WorkspaceRestoreMode } from "@goat2/contracts-rs";
import * as Feeds from "../feedCommands.ts";
import { parseScopedUsageLedgerCommandValue, type ScopedUsageLedger } from "../usageLedger.ts";
import type { HostTimer } from "./platform.ts";
import { type ElevatedMachineInterest, type MachineInterestHoldOptions } from "../machineInterest.ts";
import { type ProjectsFeed, type ProjectClonesFeed, type FleetFeed, type InboxFeed, INBOX_MAX_RESYNC_ATTEMPTS, INBOX_RESYNC_BACKOFF, INBOX_PARTIAL_STALL_MS, type MachineOpenState, IDLE_MACHINE_OPEN_STATE, type ProviderFeedState, type StorageCleanupFeed, NO_STORAGE_CLEANUP, type CommandOptions, newId } from "../clientSharedTypes.ts";
import { HostClientWorkspace } from "./workspace.ts";
import { HostClientState } from "./state.ts";
import { commandTimeoutFor } from "../settingsCommands.ts";
import { type FleetUsageFeed } from "../fleetUsageFeed.ts";
import { type AttentionWatcher } from "../attentionFeed.ts";
import { type MachineProjectsFeed } from "../remoteProjectsFeed.ts";

type Timer = HostTimer;
const INBOX_POLICY: Feeds.InboxResyncPolicy = { maxAttempts: INBOX_MAX_RESYNC_ATTEMPTS, backoff: INBOX_RESYNC_BACKOFF, partialStallMs: INBOX_PARTIAL_STALL_MS };

export abstract class HostClientFeeds extends HostClientWorkspace {
  private feedSlotsCache: ReturnType<HostClientFeeds["makeFeedSlots"]> | null = null;
  /** The feed slots: accessors over the HostClient fields the other layers also read (state.ts). */
  private get feedSlots() { return (this.feedSlotsCache ??= this.makeFeedSlots()); }
  private makeFeedSlots() {
    const c = this;
    const link: Feeds.FeedLink = { isOpen: c.connectionOpen, send: c.sendFrame, nextSubId: c.nextSubId, onWatcherError: (label, error) => c.platform.warn(label, error) };
    const providers: Feeds.ProviderFeedSlot<ServerProviderEntry> = {
      listWatchers: c.providerWatchers, stateWatchers: c.providerFeedWatchers,
      get lastList() { return c.lastProviders; }, set lastList(v) { c.lastProviders = v; },
      get state() { return c.providerFeed; }, set state(v) { c.providerFeed = v; },
      get queue() { return c.providerFeedQueue; }, set queue(v) { c.providerFeedQueue = v; },
      get subId() { return c.providersSubId; }, set subId(v) { c.providersSubId = v; },
    };
    const projects: Feeds.ReplayedFeedSlot<ProjectsFeed> = { watchers: c.projectWatchers, get last() { return c.lastProjects; }, set last(v) { c.lastProjects = v; }, get subId() { return c.projectsSubId; }, set subId(v) { c.projectsSubId = v; } };
    const clones: Feeds.ReplayedFeedSlot<ProjectClonesFeed> = { watchers: c.projectCloneWatchers, get last() { return c.lastProjectClones; }, set last(v) { c.lastProjectClones = v; }, get subId() { return c.projectClonesSubId; }, set subId(v) { c.projectClonesSubId = v; } };
    const fleet: Feeds.ReplayedFeedSlot<FleetFeed> = { watchers: c.fleetWatchers, get last() { return c.lastFleet; }, set last(v) { c.lastFleet = v; }, get subId() { return c.fleetSubId; }, set subId(v) { c.fleetSubId = v; } };
    const inbox: Feeds.InboxFeedSlot<Timer> = {
      watchers: c.inboxWatchers,
      get last() { return c.lastInbox; }, set last(v) { c.lastInbox = v; },
      get subId() { return c.inboxSubId; }, set subId(v) { c.inboxSubId = v; },
      get partial() { return c.inboxPartial; }, set partial(v) { c.inboxPartial = v; },
      get stallTimer() { return c.inboxPartialStallTimer; }, set stallTimer(v) { c.inboxPartialStallTimer = v; },
      get resyncTimer() { return c.inboxResyncTimer; }, set resyncTimer(v) { c.inboxResyncTimer = v; },
      get resyncAttempts() { return c.inboxResyncAttempts; }, set resyncAttempts(v) { c.inboxResyncAttempts = v; },
    };
    const usage: Feeds.UsageFeedSlot<UsageLedgerSnapshot, Timer> = { pending: c.usagePending, get watchers() { return c.usageWatchers; }, set watchers(v) { c.usageWatchers = v; }, get subId() { return c.usageSubId; }, set subId(v) { c.usageSubId = v; } };
    const cleanup: Feeds.StorageCleanupSlot = {
      watchers: c.cleanupWatchers, empty: NO_STORAGE_CLEANUP, runEnds: c.cleanupRunEnds,
      get subId() { return c.cleanupSubId; }, set subId(v) { c.cleanupSubId = v; },
      get feed() { return c.cleanupFeed; }, set feed(v) { c.cleanupFeed = v; },
      get runHighest() { return c.cleanupRunHighest; }, set runHighest(v) { c.cleanupRunHighest = v; },
    };
    const start: Feeds.StartThreadSlot = { uncertain: c.uncertainStarts, listeners: c.startListeners, get attempt() { return c.startAttempt; }, set attempt(v) { c.startAttempt = v; } };
    const machineOpen: Feeds.MachineOpenSlot = { states: c.machineOpenStates, gens: c.machineOpenGen, watchers: c.machineOpenWatchers };
    return { link, providers, projects, clones, fleet, inbox, inboxDeps: { link, timers: c.timers, policy: INBOX_POLICY }, usage, cleanup, start, machineOpen };
  }

  watchThreadGroups(cb: (feed: ThreadGroupsFeed) => void): () => void { return this.threadGroupsFeed.watch(cb); }
  watchGroupRollups(cb: (rollups: GroupRollups) => void): () => void { return this.groupRollupsFeed.watch(cb); }
  /** untilSeq: latestSeq of the row on screen. A refusal is for the person to see, never to repeat with a newer row. */
  markGroupRead(groupKey: string, untilSeq: number, machine?: MachineRef) { return this.groupRollupsFeed.markRead(groupKey, untilSeq, machine); }
  changeOrchestration(request: OrchestrationRequest, clientRequestId?: string): Promise<CommandResult> { return this.trackedMutation(orchestrationChangeCommand(request), clientRequestId); }

  /** Per-machine providers feed on a remote machine (capability-gated by `host_status.remoteSettings`). */
  onMachineProvidersRefused(machine: MachineRef, cb: (message: string) => void): () => void { return this.remoteSettingsFeeds.onProvidersRefused(machine, cb); }
  watchMachineProviders(machine: MachineRef, cb: (providers: ServerProviderEntry[]) => void): () => void { return this.remoteSettingsFeeds.watchProviders(machine, cb); }
  watchMachineProviderState(machine: MachineRef, cb: (state: ProviderFeedState) => void): () => void { return this.remoteSettingsFeeds.watchProviderState(machine, cb); }
  /** Per-machine settings feed on a remote machine (capability-gated by `host_status.remoteSettings`). */
  watchMachineSettings(machine: MachineRef, cb: (state: RemoteSettingsFeedState) => void): () => void { return this.remoteSettingsFeeds.watchSettings(machine, cb); }

  /** Called when the host refuses the providers subscription (a build without the providers module). */
  onProvidersRefused(cb: (message: string) => void): () => void {
    this.providerRefusalWatchers.add(cb);
    return () => { this.providerRefusalWatchers.delete(cb); };
  }
  /** The host's provider list (providers frame): the latest list now, if any, and every change; resubscribes on reconnect. */
  watchProviders(cb: (providers: ServerProviderEntry[]) => void): () => void { return Feeds.watchProviderList(this.feedSlots.providers, this.feedSlots.link, cb); }
  /** The providers feed as one immutable snapshot per transition, given at once to a new watcher; `live` means the
   * transport is live, not that a provider's own readings are fresh. Shares the one wire subscription with watchProviders. */
  watchProviderState(cb: (state: ProviderFeedState) => void): () => void { return Feeds.watchProviderFeed(this.feedSlots.providers, this.feedSlots.link, cb); }
  protected providerSubscribers() { return Feeds.providerSubscriberCount(this.feedSlots.providers); }
  protected publishProviderFeed(patch: Partial<ProviderFeedState>) { Feeds.publishProviderFeed(this.feedSlots.providers, this.feedSlots.link, patch); }
  protected subscribeProviders() { Feeds.subscribeProviderFeed(this.feedSlots.providers, this.feedSlots.link); }

  getThreadWorkspaceStatus(threadId: string): Promise<CommandResult> { return this.command({ type: "get_thread_workspace_status", threadId }); }
  listWorktrees(input: { repo?: string } = {}): Promise<CommandResult> { return this.command({ type: "list_worktrees", ...input }); }

  subscribeStart = (listener: () => void) => { this.startListeners.add(listener); return () => { this.startListeners.delete(listener); }; };
  isStartPending = () => this.startAttempt?.pending != null;
  /** start_thread once per draft (@goat2/client startThreadOnce); context a remote machine cannot take is refused first. */
  startThread(body: CommandBody<"start_thread">): Promise<CommandResult> {
    const refusal = () => this.platform.remoteThreadContextError(body.contextRecords ?? [], this.hostFlags.remoteThreadContextSupported);
    return Feeds.startThreadOnce(this.feedSlots.start, body, { command: (b, id) => this.command(b, id), newId, refusal });
  }
  /** Identical pending mutations share one request; after an unknown outcome the same action is refused, because a
   * reconnected host cannot prove whether the first request applied. */
  protected trackedMutation(body: CommandBody, requestedId?: string, options?: CommandOptions): Promise<CommandResult> {
    return Feeds.trackedMutationOnce(this.mutationAttempts, body, requestedId, { command: (b, id) => this.command(b, id, options), newId });
  }
  deleteThread(threadId: string, machine?: { nodeId: string; name: string }): Promise<CommandResult> { return this.trackedMutation({ type: "delete_thread", threadId, ...(machine ? { machine } : {}) }); }
  removeWorktree(target: { path: string; threadId?: never; machine?: never } | { threadId: string; path?: never; machine?: MachineRef }, opts: Pick<CommandBody<"remove_worktree">, "force" | "deleteBranch" | "deleteUnsavedBranch"> = {}): Promise<CommandResult> {
    return this.trackedMutation({ type: "remove_worktree", ...target, ...opts });
  }
  restoreThreadWorkspace(threadId: string, mode: WorkspaceRestoreMode): Promise<CommandResult> { return this.command({ type: "restore_thread_workspace", threadId, mode }); }
  /** P5-09: removes a linked worktree's build output (the row's buildArtifacts folders); identical pending requests share one. */
  cleanWorktreeBuildArtifacts(path: string): Promise<CommandResult> { return this.trackedMutation({ type: "clean_worktree_build_artifacts", path }); }

  /** C5-37 storage cleanup report feed; the latest state is replayed to a new watcher. With `machine` (another
   * machine of this fleet), that machine's feed, sent only to a host advertising host_status.remoteStorage. */
  watchStorageCleanup(cb: (feed: StorageCleanupFeed) => void, machine?: MachineRef): () => void {
    if (machine) return this.watchMachineStorageCleanup(machine, cb);
    return Feeds.watchStorageCleanupFeed(this.feedSlots.cleanup, this.feedSlots.link, cb);
  }
  protected subscribeStorageCleanup() { Feeds.subscribeStorageCleanupFeed(this.feedSlots.cleanup, this.feedSlots.link); }
  /** A closed or refused feed (or a host that restarted) numbers its runs afresh: forget what this one saw. */
  protected resetCleanupRuns() { Feeds.resetStorageCleanupRuns(this.feedSlots.cleanup); }
  protected setCleanupFeed(feed: StorageCleanupFeed) { Feeds.setStorageCleanupFeed(this.feedSlots.cleanup, feed); }
  /** An older host answers a confirm after the whole run (minutes on a busy machine), so it stays pending while connected;
   * a host with background answers (lane WC) answers at once and the confirm follows its run on the cleanup feed. */
  async respondWorktreeCleanupPreview(input: { previewId: string; response: "seen" | "confirm" }): Promise<CommandResult> {
    const background = this.hostFlags.storageCleanupBackgroundSupported;
    const { body, retainWhileConnected } = Feeds.respondWorktreeCleanupPreviewRequest(input, background);
    if (!background) return this.command(body, undefined, retainWhileConnected ? { retainWhileConnected } : undefined);
    const result = await this.command(body);
    return input.response === "confirm" ? this.untilCleanupRunEnds(result) : result;
  }
  /** Settings > Storage Delete now: run_storage_cleanup, answered after the run (its report or its error); an older host
   * answers after the run, so the request stays pending while connected. */
  async runStorageCleanup(machine?: MachineRef): Promise<CommandResult> {
    if (machine) return (await this.remoteStorage.run(machine)) as CommandResult;
    if (!this.hostFlags.storageCleanupBackgroundSupported) return this.command({ type: "run_storage_cleanup" }, undefined, { retainWhileConnected: true });
    return this.untilCleanupRunEnds(await this.command({ type: "run_storage_cleanup", background: true }));
  }
  private untilCleanupRunEnds(result: CommandResult): Promise<CommandResult> { return Feeds.untilStorageCleanupRunEnds(this.feedSlots.cleanup, this.feedSlots.link, result); }
  private waitForStorageCleanupRun(run: StorageCleanupRun): Promise<StorageCleanupRun | null> { return Feeds.waitForStorageCleanupRun(this.feedSlots.cleanup, this.feedSlots.link, run); }
  /** Another machine's cleanup feed with why it is not live (refusal), for Settings > Storage on that machine. */
  watchMachineStorageCleanup(machine: MachineRef, cb: (feed: RemoteStorageCleanupFeed) => void): () => void { return this.remoteStorage.watch(machine, cb); }
  /** v1 WorktreeCleanupPreviewPanel's Turn off: update_settings with a storageCleanup patch (C5-37). */
  updateStorageCleanupSettings(storageCleanup: StorageCleanupSettingsPatch, machine?: MachineRef): Promise<CommandResult> {
    return this.command({ type: "update_settings", storageCleanup, ...(machine ? { machine } : {}) });
  }
  /** Update one or more host settings fields via `update_settings` (e.g. `computerUseEnabled`). */
  updateSettings(patch: Omit<CommandBody<"update_settings">, "type">, clientRequestId?: string): Promise<CommandResult> {
    return this.command({ type: "update_settings", ...patch }, clientRequestId);
  }

  watchProjectClones(cb: (feed: ProjectClonesFeed) => void): () => void { return Feeds.watchReplayedFeed(this.feedSlots.clones, this.feedSlots.link, "project_clones", cb); }
  protected subscribeProjectClones() { Feeds.subscribeReplayedFeed(this.feedSlots.clones, this.feedSlots.link, "project_clones"); }
  protected publishProjectClones(feed: ProjectClonesFeed) { Feeds.publishReplayedFeed(this.feedSlots.clones, feed); }
  cloneProject(input: { remoteUrl: string; destinationPath: string; title?: string; protocol?: SourceControlCloneProtocol }, clientRequestId?: string): Promise<CommandResult> {
    return this.command({ type: "clone_project", ...input }, clientRequestId);
  }
  cancelProjectClone(cloneId: string, clientRequestId?: string): Promise<CommandResult> { return this.command({ type: "cancel_project_clone", cloneId }, clientRequestId); }

  /** The host's projects; the latest feed is replayed to a new watcher. With `machine`: that machine's own projects,
   * read there by this host (remoteProjectsFeed.ts), with the relay's state. */
  watchProjects(cb: (feed: ProjectsFeed) => void): () => void;
  watchProjects(cb: (feed: MachineProjectsFeed) => void, machine: MachineRef): () => void;
  watchProjects(cb: ((feed: ProjectsFeed) => void) | ((feed: MachineProjectsFeed) => void), machine?: MachineRef): () => void {
    if (machine) return this.remoteProjectsFeed.watch(machine, cb as (feed: MachineProjectsFeed) => void);
    return Feeds.watchReplayedFeed(this.feedSlots.projects, this.feedSlots.link, "projects", cb as (feed: ProjectsFeed) => void);
  }
  /** Asks for this host's projects again after it refused them. */
  retryProjects(): void {
    if (this.projectWatchers.size === 0 || !this.feedSlots.link.isOpen()) return;
    this.projectsSubId = Feeds.unsubscribeFeed(this.feedSlots.link, this.projectsSubId);
    this.subscribeProjects();
  }
  protected subscribeProjects() { Feeds.subscribeReplayedFeed(this.feedSlots.projects, this.feedSlots.link, "projects"); }
  protected publishProjects(feed: ProjectsFeed) { Feeds.publishReplayedFeed(this.feedSlots.projects, feed); }

  /** The fleet; the latest feed is replayed to a new watcher. One subscription however many views watch; it is renewed
   * only on reconnect (never on focus or visibility), and the last snapshot stays shown meanwhile. */
  watchFleet(cb: (feed: FleetFeed) => void): () => void { return Feeds.watchReplayedFeed(this.feedSlots.fleet, this.feedSlots.link, "fleet", cb); }
  protected subscribeFleet() { Feeds.subscribeReplayedFeed(this.feedSlots.fleet, this.feedSlots.link, "fleet"); }
  protected publishFleet(feed: FleetFeed) { Feeds.publishReplayedFeed(this.feedSlots.fleet, feed); }
  /** Compact fleet summary (`subscribe_fleet_summary` -> `fleet_summary`/`fleet_delta`) for shell consumers that do not
   * need per-machine telemetry samples, alerts, or offload plans. Falls back to `subscribe_fleet` on older hosts. */
  watchFleetSummary(cb: (feed: FleetFeed) => void): () => void { return this.fleetSummaryFeed.watch(cb); }
  /** Every machine's provider limits (subscribe_fleet_usage, fleetUsageFeed.ts); the latest feed is replayed to a new
   * watcher. An offline machine keeps its last readings with its state and lastSeenAt. */
  watchFleetUsage(cb: (feed: FleetUsageFeed) => void): () => void { return this.fleetUsageFeed.watch(cb); }
  /** The host's bot attention events (`subscribe_attention`, attentionFeed.ts): shared across watchers, resumed after a
   * reconnect from the newest sequence seen, unsubscribed when the last watcher leaves. */
  watchAttention(watcher: AttentionWatcher): () => void { return this.attentionFeed.watch(watcher); }

  /** The host's canonical decision inbox (`subscribe_inbox`, `acceptParts: true`): shared across watchers, renewed on
   * reconnect, and unsubscribed cleanly when the last watcher leaves. */
  watchInbox(cb: (feed: InboxFeed) => void): () => void { return Feeds.watchInboxFeed(this.feedSlots.inbox, this.feedSlots.inboxDeps, cb); }
  protected clearInboxPartial() { Feeds.clearInboxPartial(this.feedSlots.inbox, this.timers); }
  protected armInboxPartialStallTimer(snapshotId: string, subId: string) { Feeds.armInboxPartialStall(this.feedSlots.inbox, this.feedSlots.inboxDeps, snapshotId, subId); }
  protected clearInboxResyncTimer() { Feeds.clearInboxResync(this.feedSlots.inbox, this.timers); }
  protected subscribeInbox() { Feeds.subscribeInboxFeed(this.feedSlots.inbox, this.feedSlots.link, this.timers); }
  protected scheduleInboxResync(reason: string) { Feeds.scheduleInboxResync(this.feedSlots.inbox, this.feedSlots.inboxDeps, reason); }
  protected publishInbox(feed: InboxFeed) { Feeds.publishInboxFeed(this.feedSlots.inbox, feed); }

  /** Connect or reuse a remote machine's Pen 2 link and fetch its status. */
  override openMachine(machine: MachineRef, clientRequestId = newId()): Promise<CommandResult> {
    return Feeds.openMachineTracked(this.feedSlots.machineOpen, machine, () => this.command({ type: "open_machine", machine }, clientRequestId));
  }
  /** Latest `open_machine` status for `nodeId` on the current host connection. */
  getMachineOpenState(nodeId: string): MachineOpenState { return this.machineOpenStates.get(nodeId) ?? IDLE_MACHINE_OPEN_STATE; }
  /** Subscribe to `open_machine` status transitions for `nodeId`. */
  watchMachineOpenState(nodeId: string, cb: () => void): () => void { return Feeds.watchMachineOpen(this.feedSlots.machineOpen, nodeId, cb); }
  protected override clearMachineOpenState(nodeId: string): void { Feeds.clearMachineOpen(this.feedSlots.machineOpen, nodeId); }
  protected resetMachineOpenStates(): void { Feeds.resetMachineOpens(this.feedSlots.machineOpen); }

  /** Revert (or undo a revert of) a thread's workspace checkpoint via `revert_checkpoint`. */
  revertCheckpoint(input: Feeds.RevertCheckpointInput, clientRequestId?: string): Promise<CommandResult> {
    const body = Feeds.revertCheckpointCommand(input);
    return clientRequestId === undefined ? this.command(body) : this.command(body, clientRequestId);
  }
  /** Elevate (`focus`/`visible`) or demote (`summary`) this UI connection's interest in a remote machine. */
  override setMachineInterest(machine: MachineRef, level: MachineInterest, clientRequestId = newId()): Promise<CommandResult> {
    return this.command({ type: "set_machine_interest", machine, level }, clientRequestId);
  }
  /** Hold elevated interest in a remote machine until the returned release callback runs. */
  holdMachineInterest(machine: MachineRef, level: ElevatedMachineInterest, options?: MachineInterestHoldOptions): () => void { return this.machineInterest.hold(machine, level, options); }
  /** Inform the machine-interest coordinator whether the document is hidden. */
  setDocumentHidden(hidden: boolean): void { this.machineInterest.setDocumentHidden(hidden); }

  /** Ref-counted lazy subscription to the host's local CLI usage ledger (`subscribe_usage`), renewed on reconnect;
   * older hosts answering `unknown_frame` or `not_available` are tolerated (frames.ts). */
  watchUsageLedger(): () => void { return Feeds.watchUsageLedgerFeed(this.feedSlots.usage, this.feedSlots.link); }
  protected subscribeUsage() { Feeds.subscribeUsageLedgerFeed(this.feedSlots.usage, this.feedSlots.link); }
  /** A fresh scan of the local CLI usage ledger (`query_usage { refresh: true }`): the snapshot frames.ts stores in
   * `snapshot.usageLedger`, or null on an older host, a timeout or a disconnect. */
  refreshUsageLedger(): Promise<UsageLedgerSnapshot | null> {
    return Feeds.refreshUsageLedgerOnce(this.feedSlots.usage, { link: this.feedSlots.link, timers: this.timers, newId, timeoutMs: this.commandTimeoutMs });
  }
  /** Another machine's CLI usage ledger, or the whole fleet's merged, with the machines it covers (query_usage with
   * `machine` or `fleet`; only while host_status.remoteUsageLedger is true). Never touches `snapshot.usageLedger`;
   * null on an older host, a refusal, a timeout or a disconnect. */
  queryScopedUsageLedger(target: Feeds.UsageLedgerTarget, options: { readonly refresh?: boolean } = {}): Promise<ScopedUsageLedger | null> {
    const timeoutMs = commandTimeoutFor(this.commandTimeoutMs, HostClientState.DEFAULT_COMMAND_TIMEOUT_MS, Feeds.SCOPED_USAGE_LEDGER_COMMAND_TIMEOUT_MS);
    return Feeds.queryScopedUsageLedgerOnce(this.feedSlots.usage, { link: this.feedSlots.link, timers: this.timers, newId, timeoutMs }, target, { ...options, parse: parseScopedUsageLedgerCommandValue });
  }
}

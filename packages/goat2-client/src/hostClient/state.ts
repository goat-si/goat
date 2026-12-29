import { createChunkedCowMap, createStreamingDeltaDraft, type ChunkedCowMap, type StreamingDeltaDraft } from "../chunkedCow.ts";
import type { ThreadView } from "../hostStore.ts";
import { ThreadGroupsFeedController } from "../threadGroups.ts";
import { GroupRollupsFeed } from "../groupRollups.ts";
// HostClient layer 0: every piece of client state (fields in their original order) and the transport, cache and outbox.
import { HostCapabilityFeed } from "../computerUsePermissions.ts";
import { RemoteSettingsFeedRegistry } from "../remoteSettingsFeeds.ts";
import { RemoteStorageCleanupRegistry } from "../remoteStorageCleanup.ts";
import { HostStatusFeed } from "../hostStatus.ts";
import { ArtifactsFeedController } from "../artifactsFeed.ts";
import { Outbox } from "../outbox.ts";
import type { CardWatcherEntry } from "../snapshotCache.ts";
import type { HostClientOptions, HostClientPlatform, HostClientTransport, HostTimer, JoinedFeed } from "./platform.ts";
import type { TimerPort } from "../ports.ts";
import { VcsReadGates } from "../vcsReadGate.ts";
import type { CommandBody, CommandResult, FrameOf } from "../wire.ts";
import type { ClientFrame, HostFrame, HostSettings, HostSettingsReadIssue, ServerProviderEntry, StorageCleanupRun, ThreadCard, ThreadId, UsageLedgerSnapshot } from "@goat2/contracts-rs";
import type { AgentCursorSnapshot, ClientAppearanceSettings, KeybindingEntry, SignInChangeKind, GitActionProgressEvent, MachineInterest, MachineRef } from "@goat2/contracts-rs";
import { MachineInterestCoordinator } from "../machineInterest.ts";
import { RemoteThreadRecovery } from "../remoteThreadRecovery.ts";
/** A `notification_dismissed` host frame (N-2). */
export type NotificationDismissedFrame = FrameOf<HostFrame, "notification_dismissed">;
import { UNKNOWN_HOST_STATUS_FLAGS, type HostStatusFlags } from "../hostStatusFlags.ts";
import { createMachineCounterStore } from "../fleetCounters.ts";
import { type InboxPartial } from "../inboxSnapshot.ts";
import { PhonesFeedController } from "../phonesFeed.ts";
import { PullRequestRefreshesFeedController } from "../pullRequestRefreshes.ts";
import { MemoryStatusFeedController } from "../memoryFeed.ts";
import { FleetSummaryFeedController } from "../fleetSummaryFeed.ts";
import { FleetUsageFeedController } from "../fleetUsageFeed.ts";
import { AttentionFeedController } from "../attentionFeed.ts";
import { RemoteProjectsFeedController } from "../remoteProjectsFeed.ts";
import { type FleetUpdateCommandType } from "../fleetUpdateRpc.ts";
import { type WorkspaceFileScope, type ProjectsFeed, type ProjectClonesFeed, type FleetFeed, type InboxFeed, type MachineOpenState, type ProviderFeedState, type StorageCleanupFeed, NO_STORAGE_CLEANUP, type CommandOptions, type AgentCursorFrameEvent, type VcsAnswer, type CacheStorage, type HostSnapshot, newId, type TerminalWatch, type WorkspaceWatch } from "../clientSharedTypes.ts";
import { type BrowserOwnerEvent } from "../threadCommands.ts";
import { type PullRequestWatch, type VcsStatusWatch, type VcsBranchWatch, type PreviewFrameWatch } from "../watchCommands.ts";

export abstract class HostClientState {
  protected transport: HostClientTransport;
  /** The runtime this client runs in (platform.ts): timers, animation frames, traces, i18n copy and console. */
  protected readonly platform: HostClientPlatform;
  /** The platform's timers, looked up on every call (the registries below take them before the constructor body runs). */
  protected readonly timers: TimerPort<HostTimer> = {
    setTimeout: (run, ms) => this.platform.timers.setTimeout(run, ms),
    clearTimeout: (handle) => this.platform.timers.clearTimeout(handle),
  };
  protected readonly cardsWaitForStatus: boolean;
  protected intentionallyClosed = false;
  protected snapshot!: HostSnapshot;
  protected lastNotifiedSnapshot!: HostSnapshot;
  protected listeners = new Set<() => void>();
  protected readonly threadListeners = new Map<string, Set<() => void>>();
  protected readonly toolOutputListeners = new Map<string, Set<() => void>>();
  protected readonly cardsListeners = new Set<() => void>();
  /** Chunked CoW streaming delta draft buffering high-frequency text_append frames until flush. */
  protected readonly streamDraft: StreamingDeltaDraft = createStreamingDeltaDraft();
  /** Chunked CoW mirror of published ThreadViews for O(chunks) structural diffing. */
  protected threadChunks: ChunkedCowMap<ThreadView> = createChunkedCowMap<ThreadView>();
  protected lastNotifiedThreadChunks: ChunkedCowMap<ThreadView> = this.threadChunks;
  /** The exact `state.threads` reference that `threadChunks` currently mirrors (avoids redundant full-map diffing). */
  protected threadChunksSyncedRef: Readonly<Record<string, ThreadView>> | null = null;
  /** Monotonic version incremented on every publishCards() so subscribeCards still wakes when cardsShared === false. */
  protected cardsPublishVersion = 0;
  protected lastNotifiedCardsPublishVersion = 0;
  /** Threads no view shows any more, oldest first (their lines are dropped past CLOSED_THREADS_KEPT). */
  protected closedThreads: string[] = [];
  protected watched = new Map<string, number>();
  /** Watched local threads known unfenced when a card replay began; a follow-up to them need not wait for catch-up. */
  protected replayKnownUnfenced = new Set<string>();
  /** True while reconnect resubscribes watched threads, so no input goes out ahead of their subscriptions. */
  protected resubscribingThreads = false;
  protected pending = new Map<string, (r: CommandResult) => void>();
  /** vcs_diff / vcs_patch reads in flight (lane P3-D), by reqId: answered by their frame, an error naming it, or timeout. */
  protected vcsPending = new Map<string, { resolve: (frame: VcsAnswer) => void; reject: (error: Error) => void; timer: HostTimer }>();
  /** Keeps diff reads within each serving machine's busy limit (#5672, vcsReadGate.ts). */
  protected readonly vcsReads = new VcsReadGates();
  protected agentPages = new Map<string, { resolve: ((page: FrameOf<HostFrame, "page">) => void) | null; reject: ((error: Error) => void) | null; timer?: HostTimer }>();
  protected threadFinds = new Map<string, { resolve: (frame: FrameOf<HostFrame, "thread_find_matches">) => void; reject: (error: Error & { code?: string }) => void; timer: HostTimer }>();
  protected subCounter = 0;
  /** Thread subscriptions sent with a cursor whose thread_caught_up has not come yet (G28: their kept lines are checked
   * against the host's replay rule there). */
  protected resumedSubs = new Set<string>();
  protected terminalWatches = new Set<TerminalWatch>();
  protected terminalSubs = new Map<string, TerminalWatch>();
  protected terminalScopes = new Map<string, { readonly threadId: string; readonly machine?: MachineRef }>();
  protected terminalInput = new Map<string, { tail: Promise<void>; pendingUnits: number; overflowed?: boolean }>();
  /** Files tab folder watches (subscribe_workspace, lane P3-F): resubscribed with their latest set on reconnect. */
  protected workspaceWatches = new Set<WorkspaceWatch>();
  protected workspaceSubs = new Map<string, WorkspaceWatch>();
  protected workspaceChangeListeners = new Set<(cwd: string, scope?: WorkspaceFileScope | null) => void>();
  protected providerWatchers = new Set<(providers: ServerProviderEntry[]) => void>();
  protected providersSubId: string | null = null;
  protected providerRefusalWatchers = new Set<(message: string) => void>();
  protected lastProviders: ServerProviderEntry[] | null = null;
  /** The providers feed as one snapshot per transition (watchProviderState); its watchers share the one wire subscription. */
  protected providerFeed: ProviderFeedState = { generation: 0, status: "idle", providers: null, refusal: null, providerHandoff: false };
  protected providerFeedWatchers = new Set<(state: ProviderFeedState) => void>();
  /** Snapshots published while watchers are being called (a watcher caused a transition): delivered in order after. */
  protected providerFeedQueue: ProviderFeedState[] | null = null;
  protected projectWatchers = new Set<(feed: ProjectsFeed) => void>();
  protected projectsSubId: string | null = null;
  protected lastProjects: ProjectsFeed | null = null;
  protected projectCloneWatchers = new Set<(feed: ProjectClonesFeed) => void>();
  protected projectClonesSubId: string | null = null;
  protected lastProjectClones: ProjectClonesFeed | null = null;
  protected fleetWatchers = new Set<(feed: FleetFeed) => void>();
  protected fleetSubId: string | null = null;
  protected lastFleet: FleetFeed | null = null;
  /** Host ThreadCounters order (#4495) of the fleet feed: every snapshot passes it before it is published. */
  protected readonly fleetCounters = createMachineCounterStore();
  protected inboxWatchers = new Set<(feed: InboxFeed) => void>();
  protected inboxSubId: string | null = null;
  protected lastInbox: InboxFeed | null = null;
  protected inboxPartial: InboxPartial | null = null;
  protected inboxPartialStallTimer: HostTimer | null = null;
  protected inboxResyncAttempts = 0;
  protected inboxResyncTimer: HostTimer | null = null;
  /** Ref-counted CLI usage ledger subscription (subscribe_usage / query_usage). */
  protected usageWatchers = 0;
  protected usageSubId: string | null = null;
  protected usagePending = new Map<string, import("../feedCommands.ts").UsagePendingEntry<UsageLedgerSnapshot, HostTimer>>();
  /** What a feed that follows the connection needs: a way to send, and subscription ids of its own. */
  protected readonly sendFrame = (frame: ClientFrame) => this.send(frame);
  protected readonly connectionOpen = (): boolean => this.snapshot.connection === "open";
  protected readonly nextSubId = (prefix: string) => `${prefix}-${++this.subCounter}`;
  /** Feeds whose code loads after the client (HostClientConnection.joinFeed). */
  protected readonly joinedFeeds: JoinedFeed[] = [];
  protected readonly hostStatusFeed = new HostStatusFeed(this.sendFrame, () => this.nextSubId("host-status"));
  /** Remote thread views whose machine could not be reached: each subscribes again from its cursor after a backoff. */
  protected readonly remoteThreadRecovery = new RemoteThreadRecovery<HostTimer>(this.timers, (threadId) => this.resumeRemoteThreadView(threadId));
  /** The latest host_status flags (@goat2/client readHostStatusFlags), published in stages by the status watcher. */
  protected hostFlags: HostStatusFlags = UNKNOWN_HOST_STATUS_FLAGS;
  protected readonly hostCapability = new HostCapabilityFeed(this.hostStatusFeed);
  /** In-flight forward-compatible read reqIds settled immediately if an older host replies with unscoped `bad_frame`. */
  protected readonly forwardReadReqIds = new Set<string>();
  /** In-flight appearance read/update reqIds isolated so an unsupported appearance `bad_frame` never fails concurrent skill/app reads. */
  protected readonly appearanceReqIds = new Set<string>();
  protected readonly clientSettingsReqIds = new Map<string, "client_settings_get" | "client_settings_update">();
  /** In-flight fleet update reqIds mapped to command name so unscoped `bad_frame` matches accurately. */
  protected readonly fleetUpdateReqIds = new Map<string, FleetUpdateCommandType>();
  protected readonly pullRequestWatches = new Set<PullRequestWatch>();
  protected readonly pullRequestSubs = new Map<string, PullRequestWatch>();
  protected readonly vcsStatusWatches = new Set<VcsStatusWatch>();
  protected readonly vcsStatusSubs = new Map<string, VcsStatusWatch>();
  protected readonly vcsBranchWatches = new Set<VcsBranchWatch>();
  protected readonly vcsBranchSubs = new Map<string, VcsBranchWatch>();
  protected readonly previewFrameWatches = new Set<PreviewFrameWatch>();
  protected readonly previewFrameSubs = new Map<string, PreviewFrameWatch>();
  protected readonly liveViewControlListeners = new Set<(control: import("@goat2/contracts-rs").LiveViewControlState) => void>();
  /** "Remote viewer active": remote viewers' control of this machine's live views (live_view_remote_changed). */
  protected readonly liveViewRemoteListeners = new Set<(state: import("@goat2/contracts-rs").LiveViewRemoteState) => void>();
  /** One listener per machine and watched board (subscribeBoard), fed by board_update frames. */
  protected readonly boardListeners = new Map<string, (update: import("@goat2/contracts-rs").BoardUpdate) => void>();
  /** Real-time alert pushed to Desktop UI & Owner phones when a temporary web session connects. */
  protected readonly tempWebAlertListeners = new Set<(alert: import("@goat2/contracts-rs").TemporaryWebSessionAlert) => void>();
  protected previewDisconnectEpoch = 0;
  /** Paired phones (lane R-E, phones.ts): subscribed only while host_status says the host serves phones. */
  protected readonly phonesFeed = new PhonesFeedController(this.sendFrame, this.nextSubId, this.hostStatusFeed);
  /** Pull request refresh epochs (C-3b, pullRequestRefreshes.ts): subscribed while host_status says threadPrTracking. */
  protected readonly pullRequestRefreshesFeed = new PullRequestRefreshesFeedController(this.sendFrame, this.nextSubId, this.hostStatusFeed);
  /** Durable artifacts per machine (GOAT Artifacts P1-D, artifacts.ts): subscribed while a view uses a machine. */
  protected readonly artifactsFeed = new ArtifactsFeedController(this.sendFrame, this.nextSubId, this.hostStatusFeed, (frame) => this.command(frame), {
    setTimeout: (run, ms) => this.platform.timers.setTimeout(run, ms),
    clearTimeout: (timer) => this.platform.timers.clearTimeout(timer),
  });
  /** Live memory status feed (MS-H subscribe_memory -> memory_status). */
  protected readonly memoryFeed = new MemoryStatusFeedController(this.sendFrame, () => this.nextSubId("memory"), this.timers);
  /** Compact fleet summary feed (subscribe_fleet_summary -> fleet_summary / fleet_delta) for shell consumers. */
  protected readonly fleetSummaryFeed = new FleetSummaryFeedController(this.sendFrame, this.nextSubId, this.fleetCounters);
  /** Every machine's provider limits (fleetUsageFeed.ts): subscribed only while host_status.fleetUsage says the host serves it. */
  protected readonly fleetUsageFeed = new FleetUsageFeedController(this.sendFrame, this.nextSubId, this.hostStatusFeed);
  /** The host's bot attention events (attentionFeed.ts): one cursor-resumed subscription while anything watches. */
  protected readonly attentionFeed = new AttentionFeedController(this.sendFrame, this.nextSubId);
  /** Another machine's projects (remoteProjectsFeed.ts): subscribed only while host_status.remoteProjects says the host routes them. */
  protected readonly threadGroupsFeed = new ThreadGroupsFeedController(this.sendFrame, this.nextSubId, this.hostStatusFeed);
  /** Exact counts per group (groupRollups.ts): rows come with a zero-idle cards subscription and with group pages. */
  protected readonly groupRollupsFeed = new GroupRollupsFeed((body) => this.command(body));
  protected readonly remoteProjectsFeed = new RemoteProjectsFeedController(this.sendFrame, this.nextSubId, this.hostStatusFeed);
  /** Per-machine remote settings & providers feeds (P1 machine-scoped settings). */
  protected readonly remoteSettingsFeeds = new RemoteSettingsFeedRegistry<ServerProviderEntry>({
    isOpen: this.connectionOpen,
    capability: () => this.hostFlags.remoteSettingsSupported,
    send: this.sendFrame,
    nextSubId: this.nextSubId,
  }, {
    sanitizeProviders: (raw) => this.platform.sanitizeProviders(raw),
    onWatcherError: (error) => this.platform.error("Remote host settings watcher failed", error),
  });
  /** Per-machine Settings > Storage cleanup feeds and runs (R2 remote parity S4). */
  protected readonly remoteStorage = new RemoteStorageCleanupRegistry({
    isOpen: this.connectionOpen,
    capability: () => this.hostFlags.remoteStorageSupported,
    send: this.sendFrame,
    nextSubId: this.nextSubId,
    newKey: () => newId(),
    command: (frame, clientRequestId) => this.command(frame, clientRequestId),
  }, this.timers);
  /** Per-machine `open_machine` status & error tracking, keyed by `machine.nodeId`. */
  protected machineOpenStates = new Map<string, MachineOpenState>();
  protected machineOpenGen = new Map<string, number>();
  protected machineOpenWatchers = new Map<string, Set<() => void>>();
  /** Per-machine Pen 2 interest holds (@goat2/client machineInterest.ts, open once per elevation): keeps unselected remote
   * machines at summary. Made in the constructor, which asks the platform whether the window starts hidden. */
  protected readonly machineInterest: MachineInterestCoordinator;
  // C5-37 storage cleanup feed (P5-W serves it): ready once the host answers subscribe_storage_cleanup with a report
  // frame; a host without it refuses the subscription (not_available), and the cleanup UI stays absent.
  protected cleanupWatchers = new Set<(feed: StorageCleanupFeed) => void>();
  protected cleanupSubId: string | null = null;
  protected cleanupFeed: StorageCleanupFeed = NO_STORAGE_CLEANUP;
  /** Cleanup runs that ended, by id (the last 32): a waiter finds its run's end even after the next run started. */
  protected cleanupRunEnds = new Map<string, StorageCleanupRun>();
  /** The highest cleanup run number this connection saw: runs never overlap, so a higher one means every lower run ended. */
  protected cleanupRunHighest = 0;
  /** Host settings feed (subscribe_settings): watchers, the live subscription, and its last answer or refusal. */
  protected settingsWatchers = new Set<(settings: HostSettings | null) => void>();
  protected settingsSubId: string | null = null;
  /** This machine's custom keybindings pushed by the host after every saved change (`keybindings_updated`). */
  protected keybindingsWatchers = new Set<(rules: ReadonlyArray<KeybindingEntry>) => void>();
  /** A sign-in this machine runs changed (`sign_in_changed`): an MCP server or the GitHub App; re-read that status. */
  protected signInChangedWatchers = new Set<(kind: SignInChangeKind) => void>();
  /** Cross-device notification dismissals (`notification_dismissed`, N-2). */
  protected notificationDismissedWatchers = new Set<(frame: NotificationDismissedFrame) => void>();
  /** Live appearance updates pushed by the host (`appearance_updated` frame). */
  protected appearanceWatchers = new Set<(appearance: ClientAppearanceSettings) => void>();
  protected lastAppearance: ClientAppearanceSettings | null = null;
  /** High-frequency agent cursor frames dispatched outside HostSnapshot to stay within 60fps budgets. */
  protected agentCursorWatchers = new Set<(event: AgentCursorFrameEvent) => void>();
  protected agentCursorResetWatchers = new Set<(threadId: ThreadId | null) => void>();
  protected lastAgentCursors = new Map<string, AgentCursorFrameEvent>();
  protected threadAgentCursors = new Map<string, Map<string, AgentCursorSnapshot>>();
  protected threadAgentCursorWatchers = new Map<string, Set<() => void>>();
  protected browserOwnerWatchers = new Set<(event: BrowserOwnerEvent) => void>();
  protected browserOwners = new Map<string, Map<string, FrameOf<HostFrame, "browser_tab_owner">>>();
  protected browserOwnersUnreadable = new Set<string>();
  protected browserOwnersReady = new Map<string, FrameOf<HostFrame, "browser_tab_owners_caught_up">>();
  /** The host's settings, or null while unknown or refused (a host without the settings feed). */
  protected lastSettings: HostSettings | null = null;
  protected clientPresenceSeq = 0;
  protected lastClientPresence: Omit<FrameOf<ClientFrame, "set_client_presence">, "type" | "seq"> | null = null;
  /** Whether the connected host injects external MCP servers into engine sessions (W4-3 Slice 2). */
  protected lastExternalMcpInjectionEnabled = false;
  /** What of the connected host's settings file was not read (#5720), or null when it read whole. */
  protected lastSettingsReadIssue: HostSettingsReadIssue | null = null;
  readonly outbox: Outbox;
  protected outboxSending = false;
  protected outboxLastSendEnd = 0;
  getOutboxLastSendEnd = () => this.outboxLastSendEnd;
  protected readonly cache: CacheStorage | null;
  /** The cards subscription whose first full sync is in the cache. */
  protected cacheSavedFor: string | null = null;
  /** A full reset dropped cards the host has not sent again yet; cards from the cache or before a reconnect are whole. */
  protected cardsDropped = false;
  /** Machines whose own reset dropped their cards, with the time (Date.now) cache saves stop waiting for them. */
  protected readonly machinesDropped = new Map<string, number>();
  protected static readonly DEFAULT_COMMAND_TIMEOUT_MS = 15000;
  commandTimeoutMs = HostClientState.DEFAULT_COMMAND_TIMEOUT_MS;
  vcsTimeoutMs = 30000;
  /** A thread on another machine: how long its git_status may take before the panel shows an error with Retry. Above the
   * host's own bound on a peer request (DEFAULT_PEER_RPC_TIMEOUT, 30 s, goat2-host-core remote_dispatch.rs:68), so
   * the host's own answer (an offline machine) normally arrives first; this one covers a host that never answers. */
  remoteGitStatusTimeoutMs = 40000;
  protected pendingReadOnly = new Set<string>();
  protected gitActionProgressListeners = new Map<string, (event: GitActionProgressEvent) => void>();
  /** The current subscribe_cards was sent without a cursor (a cold start from the cache): the host answers "from the
   * start" with every current card and no cards_reset. Its cards replace the cached ones whatever their cardSeq (after
   * a host crash the index starts a new epoch whose cardSeqs begin low again), and cached cards and bots it does not
   * send are dropped at cards_caught_up. */
  protected fullSync: { subId: string; cards: Set<string>; bots: Set<string> } | null = null;

  // Cards (owner 2026-11-30, perf.md #14 / P5-N): card_changed / card_removed go into a private draft map, copied on its
  // first write only if the published map left the client (copy on write, below) and then changed in place, and the
  // snapshot is rebuilt at most once per animation frame (or CARD_PUBLISH_MS while no frame runs, CARD_PUBLISH_HIDDEN_MS
  // while the document is hidden), and at once before any other frame or read. A 10,000-card reset is one copy
  // instead of 10,000, and a card that did not change keeps its object, so its row does not re-render. The resume cursor
  // still moves only at cards_caught_up: the host can send live cards out of cardSeq order (each thread publishes under
  // its own lock), so following the newest card could skip an older one for good across a reconnect.
  protected cardDraft: { cards: Record<string, ThreadCard>; ids: Set<string>; clearEnded: Map<string, ThreadCard>; orderChanged: boolean } | null = null;
  protected cardPublishTimer: HostTimer | null = null;
  protected cardPublishFrame: number | null = null;
  // Copy on write (owner 2026-11-30, P5-N's hidden-window find): the published card map is copied only if it left the
  // client (getSnapshot, the cache) since it was published; while nobody has seen it, later cards are written into it in
  // place, so a publish costs the changed cards, not all of them. Whoever read a map keeps an unchanged one.
  protected cardsShared = true;
  protected connectionListeners = new Set<() => void>();
  protected cardWatchers = new Set<CardWatcherEntry<HostTimer>>();
  /** Set while a card draft is published: its cards already woke the card watchers (writeCard). */
  protected cardChangeIds: Set<string> | undefined;
  /** When any card watcher last woke: watchers share this clock after their first look, so the readers that wake while
   * the window is hidden (notifications, the dock badge) read the cards in the same tick, and the copy-on-write card map
   * is copied at most once per interval for all of them (review P2 on c647dd7). */
  protected cardWakeAt = -Infinity;
  protected notifyScheduled = false;
  protected toolOutputTimer: HostTimer | null = null;
  protected startAttempt: { fingerprint: string; id: string; pending: Promise<CommandResult> | null } | null = null;
  protected uncertainStarts = new Map<string, string>();
  protected startListeners = new Set<() => void>();
  protected mutationAttempts = new Map<string, { id: string; pending: Promise<CommandResult> | null; uncertain: boolean }>();


  // Implemented by the layers above; the field initializers above call them lazily.
  protected abstract send(frame: ClientFrame): void;
  protected abstract resumeRemoteThreadView(threadId: string): void;
  protected abstract loadWatchedDescendants(opened?: string): void;
  abstract command<T extends CommandBody>(body: T, clientRequestId?: string, options?: CommandOptions): Promise<CommandResult>;
  abstract openMachine(machine: MachineRef, clientRequestId?: string): Promise<CommandResult>;
  abstract setMachineInterest(machine: MachineRef, level: MachineInterest, clientRequestId?: string): Promise<CommandResult>;
  protected abstract clearMachineOpenState(nodeId: string): void;

  constructor(transport: HostClientTransport, opts: HostClientOptions) {
    this.transport = transport;
    this.platform = opts.platform;
    this.cardsWaitForStatus = opts.cardsWaitForStatus === true;
    this.cache = opts.cache;
    this.machineInterest = new MachineInterestCoordinator(
      {
        openMachine: (machine) => {
          void this.openMachine(machine);
        },
        setMachineInterest: (machine, level) => {
          if (level === "summary") {
            this.clearMachineOpenState(machine.nodeId);
          }
          void this.setMachineInterest(machine, level);
        },
      },
      { initialHidden: this.platform.documentHidden() },
    );
    this.outbox = new Outbox(opts.outbox, newId, undefined, { onTrace: (event) => this.platform.recordSendTrace(event), quotedReplySupported: () => this.hostFlags.quotedReplySupported === true });
  }
}

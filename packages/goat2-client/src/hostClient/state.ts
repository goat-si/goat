import { createChunkedCowMap, createStreamingDeltaDraft, type ChunkedCowMap, type StreamingDeltaDraft } from "../chunkedCow.ts";
import type { ThreadView } from "../hostStore.ts";
import { ThreadGroupsFeedController } from "../threadGroups.ts";
import { GroupRollupsFeed } from "../groupRollups.ts";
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
  protected readonly platform: HostClientPlatform;
  /** Delegates to `this.platform.timers` lazily because field initializers below run before the constructor body. */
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
  protected readonly streamDraft: StreamingDeltaDraft = createStreamingDeltaDraft();
  protected threadChunks: ChunkedCowMap<ThreadView> = createChunkedCowMap<ThreadView>();
  protected lastNotifiedThreadChunks: ChunkedCowMap<ThreadView> = this.threadChunks;
  protected threadChunksSyncedRef: Readonly<Record<string, ThreadView>> | null = null;
  /** Incremented on every publishCards() so subscribeCards still wakes when cardsShared === false. */
  protected cardsPublishVersion = 0;
  protected lastNotifiedCardsPublishVersion = 0;
  protected closedThreads: string[] = [];
  protected watched = new Map<string, number>();
  /** Watched local threads known unfenced when a card replay began; follow-ups need not wait for catch-up. */
  protected replayKnownUnfenced = new Set<string>();
  /** True while reconnect resubscribes watched threads so input does not outrace subscriptions. */
  protected resubscribingThreads = false;
  protected pending = new Map<string, (r: CommandResult) => void>();
  protected vcsPending = new Map<string, { resolve: (frame: VcsAnswer) => void; reject: (error: Error) => void; timer: HostTimer }>();
  protected readonly vcsReads = new VcsReadGates();
  protected agentPages = new Map<string, { resolve: ((page: FrameOf<HostFrame, "page">) => void) | null; reject: ((error: Error) => void) | null; timer?: HostTimer }>();
  protected threadFinds = new Map<string, { resolve: (frame: FrameOf<HostFrame, "thread_find_matches">) => void; reject: (error: Error & { code?: string }) => void; timer: HostTimer }>();
  protected subCounter = 0;
  /** Cursor-resumed thread subscriptions awaiting thread_caught_up to verify replayRule. */
  protected resumedSubs = new Set<string>();
  protected terminalWatches = new Set<TerminalWatch>();
  protected terminalSubs = new Map<string, TerminalWatch>();
  protected terminalScopes = new Map<string, { readonly threadId: string; readonly machine?: MachineRef }>();
  protected terminalInput = new Map<string, { tail: Promise<void>; pendingUnits: number; overflowed?: boolean }>();
  protected workspaceWatches = new Set<WorkspaceWatch>();
  protected workspaceSubs = new Map<string, WorkspaceWatch>();
  protected workspaceChangeListeners = new Set<(cwd: string, scope?: WorkspaceFileScope | null) => void>();
  protected providerWatchers = new Set<(providers: ServerProviderEntry[]) => void>();
  protected providersSubId: string | null = null;
  protected providerRefusalWatchers = new Set<(message: string) => void>();
  protected lastProviders: ServerProviderEntry[] | null = null;
  protected providerFeed: ProviderFeedState = { generation: 0, status: "idle", providers: null, refusal: null, providerHandoff: false };
  protected providerFeedWatchers = new Set<(state: ProviderFeedState) => void>();
  /** Buffers re-entrant provider transitions triggered synchronously inside a watcher callback. */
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
  protected readonly fleetCounters = createMachineCounterStore();
  protected inboxWatchers = new Set<(feed: InboxFeed) => void>();
  protected inboxSubId: string | null = null;
  protected lastInbox: InboxFeed | null = null;
  protected inboxPartial: InboxPartial | null = null;
  protected inboxPartialStallTimer: HostTimer | null = null;
  protected inboxResyncAttempts = 0;
  protected inboxResyncTimer: HostTimer | null = null;
  protected usageWatchers = 0;
  protected usageSubId: string | null = null;
  protected usagePending = new Map<string, import("../feedCommands.ts").UsagePendingEntry<UsageLedgerSnapshot, HostTimer>>();
  protected readonly sendFrame = (frame: ClientFrame) => this.send(frame);
  protected readonly connectionOpen = (): boolean => this.snapshot.connection === "open";
  protected readonly nextSubId = (prefix: string) => `${prefix}-${++this.subCounter}`;
  protected readonly joinedFeeds: JoinedFeed[] = [];
  protected readonly hostStatusFeed = new HostStatusFeed(this.sendFrame, () => this.nextSubId("host-status"));
  protected readonly remoteThreadRecovery = new RemoteThreadRecovery<HostTimer>(this.timers, (threadId) => this.resumeRemoteThreadView(threadId));
  protected hostFlags: HostStatusFlags = UNKNOWN_HOST_STATUS_FLAGS;
  protected readonly hostCapability = new HostCapabilityFeed(this.hostStatusFeed);
  /** Tracked separately so an older host's unscoped `bad_frame` settles only the matching feature's reqIds. */
  protected readonly forwardReadReqIds = new Set<string>();
  protected readonly appearanceReqIds = new Set<string>();
  protected readonly clientSettingsReqIds = new Map<string, "client_settings_get" | "client_settings_update">();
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
  protected readonly liveViewRemoteListeners = new Set<(state: import("@goat2/contracts-rs").LiveViewRemoteState) => void>();
  protected readonly boardListeners = new Map<string, (update: import("@goat2/contracts-rs").BoardUpdate) => void>();
  protected readonly tempWebAlertListeners = new Set<(alert: import("@goat2/contracts-rs").TemporaryWebSessionAlert) => void>();
  protected previewDisconnectEpoch = 0;
  protected readonly phonesFeed = new PhonesFeedController(this.sendFrame, this.nextSubId, this.hostStatusFeed);
  protected readonly pullRequestRefreshesFeed = new PullRequestRefreshesFeedController(this.sendFrame, this.nextSubId, this.hostStatusFeed);
  protected readonly artifactsFeed = new ArtifactsFeedController(this.sendFrame, this.nextSubId, this.hostStatusFeed, (frame) => this.command(frame), {
    setTimeout: (run, ms) => this.platform.timers.setTimeout(run, ms),
    clearTimeout: (timer) => this.platform.timers.clearTimeout(timer),
  });
  protected readonly memoryFeed = new MemoryStatusFeedController(this.sendFrame, () => this.nextSubId("memory"), this.timers);
  protected readonly fleetSummaryFeed = new FleetSummaryFeedController(this.sendFrame, this.nextSubId, this.fleetCounters);
  protected readonly fleetUsageFeed = new FleetUsageFeedController(this.sendFrame, this.nextSubId, this.hostStatusFeed);
  protected readonly attentionFeed = new AttentionFeedController(this.sendFrame, this.nextSubId);
  protected readonly threadGroupsFeed = new ThreadGroupsFeedController(this.sendFrame, this.nextSubId, this.hostStatusFeed);
  protected readonly groupRollupsFeed = new GroupRollupsFeed((body) => this.command(body));
  protected readonly remoteProjectsFeed = new RemoteProjectsFeedController(this.sendFrame, this.nextSubId, this.hostStatusFeed);
  protected readonly remoteSettingsFeeds = new RemoteSettingsFeedRegistry<ServerProviderEntry>({
    isOpen: this.connectionOpen,
    capability: () => this.hostFlags.remoteSettingsSupported,
    send: this.sendFrame,
    nextSubId: this.nextSubId,
  }, {
    sanitizeProviders: (raw) => this.platform.sanitizeProviders(raw),
    onWatcherError: (error) => this.platform.error("Remote host settings watcher failed", error),
  });
  protected readonly remoteStorage = new RemoteStorageCleanupRegistry({
    isOpen: this.connectionOpen,
    capability: () => this.hostFlags.remoteStorageSupported,
    send: this.sendFrame,
    nextSubId: this.nextSubId,
    newKey: () => newId(),
    command: (frame, clientRequestId) => this.command(frame, clientRequestId),
  }, this.timers);
  protected machineOpenStates = new Map<string, MachineOpenState>();
  protected machineOpenGen = new Map<string, number>();
  protected machineOpenWatchers = new Map<string, Set<() => void>>();
  protected readonly machineInterest: MachineInterestCoordinator;
  protected cleanupWatchers = new Set<(feed: StorageCleanupFeed) => void>();
  protected cleanupSubId: string | null = null;
  protected cleanupFeed: StorageCleanupFeed = NO_STORAGE_CLEANUP;
  protected cleanupRunEnds = new Map<string, StorageCleanupRun>();
  /** Runs never overlap, so a higher run number implies every lower run has ended. */
  protected cleanupRunHighest = 0;
  protected settingsWatchers = new Set<(settings: HostSettings | null) => void>();
  protected settingsSubId: string | null = null;
  protected keybindingsWatchers = new Set<(rules: ReadonlyArray<KeybindingEntry>) => void>();
  protected signInChangedWatchers = new Set<(kind: SignInChangeKind) => void>();
  protected notificationDismissedWatchers = new Set<(frame: NotificationDismissedFrame) => void>();
  protected appearanceWatchers = new Set<(appearance: ClientAppearanceSettings) => void>();
  protected lastAppearance: ClientAppearanceSettings | null = null;
  /** Dispatched outside HostSnapshot to stay within 60fps budgets. */
  protected agentCursorWatchers = new Set<(event: AgentCursorFrameEvent) => void>();
  protected agentCursorResetWatchers = new Set<(threadId: ThreadId | null) => void>();
  protected lastAgentCursors = new Map<string, AgentCursorFrameEvent>();
  protected threadAgentCursors = new Map<string, Map<string, AgentCursorSnapshot>>();
  protected threadAgentCursorWatchers = new Map<string, Set<() => void>>();
  protected browserOwnerWatchers = new Set<(event: BrowserOwnerEvent) => void>();
  protected browserOwners = new Map<string, Map<string, FrameOf<HostFrame, "browser_tab_owner">>>();
  protected browserOwnersUnreadable = new Set<string>();
  protected browserOwnersReady = new Map<string, FrameOf<HostFrame, "browser_tab_owners_caught_up">>();
  protected lastSettings: HostSettings | null = null;
  protected clientPresenceSeq = 0;
  protected lastClientPresence: Omit<FrameOf<ClientFrame, "set_client_presence">, "type" | "seq"> | null = null;
  protected lastExternalMcpInjectionEnabled = false;
  protected lastSettingsReadIssue: HostSettingsReadIssue | null = null;
  readonly outbox: Outbox;
  protected outboxSending = false;
  protected outboxLastSendEnd = 0;
  getOutboxLastSendEnd = () => this.outboxLastSendEnd;
  protected readonly cache: CacheStorage | null;
  protected cacheSavedFor: string | null = null;
  protected cardsDropped = false;
  /** Machines whose reset dropped cards, mapped to the deadline (Date.now) when cache saves stop waiting. */
  protected readonly machinesDropped = new Map<string, number>();
  protected static readonly DEFAULT_COMMAND_TIMEOUT_MS = 15000;
  commandTimeoutMs = HostClientState.DEFAULT_COMMAND_TIMEOUT_MS;
  vcsTimeoutMs = 30000;
  /** Above the host's 30s peer RPC timeout so host offline errors normally win over client timeout. */
  remoteGitStatusTimeoutMs = 40000;
  protected pendingReadOnly = new Set<string>();
  protected gitActionProgressListeners = new Map<string, (event: GitActionProgressEvent) => void>();
  /** Cold-start subscribe_cards without a cursor: replaces cached cards regardless of cardSeq and prunes unseen ones at cards_caught_up. */
  protected fullSync: { subId: string; cards: Set<string>; bots: Set<string> } | null = null;

  // Batched card writes flush per frame/timer; resume cursor only advances at cards_caught_up because live cards can arrive out of cardSeq order.
  protected cardDraft: { cards: Record<string, ThreadCard>; ids: Set<string>; clearEnded: Map<string, ThreadCard>; orderChanged: boolean } | null = null;
  protected cardPublishTimer: HostTimer | null = null;
  protected cardPublishFrame: number | null = null;
  /** True once the published card map has been exposed externally (getSnapshot/cache) and must be copied before mutation. */
  protected cardsShared = true;
  protected connectionListeners = new Set<() => void>();
  protected cardWatchers = new Set<CardWatcherEntry<HostTimer>>();
  protected cardChangeIds: Set<string> | undefined;
  /** Shared wake clock so background card watchers read in the same tick and copy-on-write copies at most once per interval. */
  protected cardWakeAt = -Infinity;
  protected notifyScheduled = false;
  protected toolOutputTimer: HostTimer | null = null;
  protected startAttempt: { fingerprint: string; id: string; pending: Promise<CommandResult> | null } | null = null;
  protected uncertainStarts = new Map<string, string>();
  protected startListeners = new Set<() => void>();
  protected mutationAttempts = new Map<string, { id: string; pending: Promise<CommandResult> | null; uncertain: boolean }>();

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

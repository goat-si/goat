// HostClient layer 0: every piece of client state (fields in their original order) and the transport, cache and outbox.
import { HostCapabilityFeed } from "../computerUsePermissions.ts";
import { RemoteSettingsFeedRegistry } from "../remoteSettingsFeeds.ts";
import { RemoteStorageCleanupRegistry } from "../remoteStorageCleanup.ts";
import { HostStatusFeed } from "../hostStatus.ts";
import { ArtifactsFeedController } from "../artifacts.ts";
import type { StorageCleanupRun } from "../wire.ts";
import { Outbox, type OutboxStorage } from "../outbox.ts";
import type { Transport } from "../transport.ts";
import type { ClientFrame, CommandBody, CommandResult, FrameOf, HostFrame, HostSettings, ThreadCard, ThreadId, UsageLedgerSnapshot } from "../wire.ts";
import type { ServerProviderEntry } from "../../providers/wire.ts";
import type { AgentCursorSnapshot, ClientAppearanceSettings, DecisionItem, KeybindingEntry, GitActionProgressEvent, MachineInterest, MachineRef } from "@goat2/contracts-rs";
import { MachineInterestCoordinator, createMachineCounterStore, type RemoteHostCapabilities } from "@goat2/client";
import { PhonesFeedController } from "../phones.ts";
import { PullRequestRefreshesFeedController } from "../pullRequestRefreshes.ts";
import { MemoryStatusFeedController } from "../memory.ts";
import { FleetUsageFeedController } from "./fleetUsageFeed.ts";
import { AttentionFeedController } from "./attentionFeed.ts";
import { RemoteProjectsFeedController } from "./remoteProjectsFeed.ts";
import type { FleetUpdateCommandType } from "../fleetUpdateRpc.ts";
import { type WorkspaceFileScope, type ProjectsFeed, type ProjectClonesFeed, type FleetFeed, type InboxFeed, type MachineOpenState, type ProviderFeedState, type StorageCleanupFeed, NO_STORAGE_CLEANUP, type CommandOptions, type AgentCursorFrameEvent, type BrowserOwnerEvent, type VcsAnswer, type CacheStorage, type CardWatcher, type HostSnapshot, newId, type TerminalWatch, type WorkspaceWatch, type PullRequestWatch, type VcsStatusWatch, type VcsBranchWatch, type PreviewFrameWatch } from "./shared.ts";

export abstract class HostClientState {
  protected transport: Transport;
  protected intentionallyClosed = false;
  protected snapshot!: HostSnapshot;
  protected listeners = new Set<() => void>();
  /** Threads no view shows any more, oldest first (their lines are dropped past CLOSED_THREADS_KEPT). */
  protected closedThreads: string[] = [];
  protected watched = new Map<string, number>();
  /** Watched local threads known unfenced when a card replay began; a follow-up to them need not wait for catch-up. */
  protected replayKnownUnfenced = new Set<string>();
  /** True while reconnect resubscribes watched threads, so no input goes out ahead of their subscriptions. */
  protected resubscribingThreads = false;
  protected pending = new Map<string, (r: CommandResult) => void>();
  /** vcs_diff / vcs_patch reads in flight (lane P3-D), by reqId: answered by their frame, an error naming it, or timeout. */
  protected vcsPending = new Map<string, { resolve: (frame: VcsAnswer) => void; reject: (error: Error) => void; timer: ReturnType<typeof setTimeout> }>();
  protected agentPages = new Map<string, { resolve: ((page: FrameOf<HostFrame, "page">) => void) | null; reject: ((error: Error) => void) | null; timer?: ReturnType<typeof setTimeout> }>();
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
  protected inboxPartial: { readonly snapshotId: string; nextIndex: number; readonly items: DecisionItem[] } | null = null;
  protected inboxPartialStallTimer: ReturnType<typeof setTimeout> | null = null;
  protected inboxResyncAttempts = 0;
  protected inboxResyncTimer: ReturnType<typeof setTimeout> | null = null;
  /** Ref-counted CLI usage ledger subscription (subscribe_usage / query_usage). */
  protected usageWatchers = 0;
  protected usageSubId: string | null = null;
  protected usagePending = new Map<string, { resolve: (snapshot: UsageLedgerSnapshot | null) => void; timer: ReturnType<typeof setTimeout> }>();
  protected readonly hostStatusFeed = new HostStatusFeed((frame) => this.send(frame), () => "host-status-" + (++this.subCounter));
  protected workspaceFilesThreadScope = false;
  protected static readonly REMOTE_PANEL_COMMAND_TYPES = new Set<string>([
    "workspace_list_entries",
    "workspace_read_file",
    "workspace_write_file",
    "workspace_asset_url",
    "workspace_git_status",
    "workspace_search_entries",
    "workspace_search_contents",
    "terminal_open",
    "terminal_open_tui",
    "terminal_list",
    "terminal_close",
    "terminal_clear",
    "terminal_restart",
    "git_status",
    "git_run_action",
    "git_create_branch",
    "git_checkout_branch",
    "git_prepare_pull_request_thread",
    "git_delete_branch",
    "git_init",
    "publish_repository",
    "forge_providers",
    "pull_request_list",
    "pull_request_get",
    "pull_request_run_action",
    "pull_request_update",
    "pull_request_comment",
    "pull_request_update_comment",
    "pull_request_submit_review",
    "pull_request_reply_thread",
    "pull_request_set_thread_resolution",
    "pull_request_set_reaction",
    "pull_request_set_file_viewed",
    "pull_request_request_reviewers",
    "pull_request_set_labels",
    "pull_request_set_assignees",
    "pull_request_set_milestone",
    "pull_request_capabilities",
    "pull_request_reviewer_candidates",
    "pull_request_label_candidates",
    "pull_request_base_candidates",
    "pull_request_assignee_candidates",
    "pull_request_milestone_candidates",
    "pull_request_check_log",
    "pull_request_workflow_runs",
    "pull_request_deployments",
    "issue_get",
    "issue_comments",
    "issue_search",
    "issue_write",
    "pull_request_timeline",
    "pull_request_viewed_files",
    "pull_request_diff",
    "pull_request_diff_file_contents",
    "pull_request_linked_threads",
    "thread_pull_request",
    "link_thread_pull_request",
    "unlink_thread_pull_request",
  ]);
  protected static readonly REMOTE_SETTINGS_COMMAND_TYPES = new Set<string>([
    "update_settings",
    "refresh_providers",
    "set_provider_instance",
    "delete_provider_instance",
  ]);
  /** Provider setup for another machine: sent only when the host says it forwards these (host_status
   * remoteProviderSetup). An older host drops the unknown machine and would install or sign out on itself. */
  protected static readonly REMOTE_PROVIDER_SETUP_COMMAND_TYPES = new Set<string>([
    "provider_install_start",
    "provider_install_cancel",
    "provider_auth_logout",
  ]);
  /** Provider sign-in and ACP registry steps the host runs on another machine when its host_status
   * says remoteProviderFlows; the owning machine runs them with its own CLI and credential store. */
  static readonly REMOTE_PROVIDER_FLOW_COMMAND_TYPES: ReadonlySet<string> = new Set<string>([
    "provider_auth_start",
    "provider_auth_respond",
    "provider_auth_cancel",
    "accept_acp_registry_url_auth",
    "search_acp_registry",
    "prepare_acp_registry_agent",
    "list_acp_registry_sessions",
  ]);
  /** Settings > Skills & MCP for another machine: sent only when the host says it forwards these (host_status
   * remoteSkillsMcp). An older host drops the unknown machine and would act on itself. A rescan with a thread is the
   * composer's thread skills path (remoteSkills), gated elsewhere. */
  /** Settings > Bots & Channels frames a client sends with machine only when host_status.remoteBots. */
  protected static readonly REMOTE_BOT_COMMAND_TYPES = new Set<string>([
    "list_bots", "create_bot", "update_bot", "archive_bot", "restore_bot", "delete_bot", "slack_channel",
  ]);
  protected static readonly REMOTE_SKILLS_MCP_COMMAND_TYPES = new Set<string>([
    "rescan_global_skills",
    "remove_global_skill",
    "patch_mcp_server",
    "remove_mcp_server",
  ]);
  /** The host_status remote* flags (@goat2/client extractRemoteHostCapabilities) of the latest status; null without one.
   * The fields below that read a remote* flag derive from it. */
  protected remoteCaps: RemoteHostCapabilities | null = null;
  protected remotePanels = false;
  protected remotePanelsSupported: boolean | null = null;
  protected vcsLiveStatusSupported: boolean | null = null;
  protected remoteSettings = false;
  protected remoteSettingsSupported: boolean | null = null;
  protected remoteProviderSetup = false;
  /** host_status.remoteProviderFlows: this host runs provider steps on another machine; null until a status. */
  protected remoteProviderFlowsSupported: boolean | null = null;
  /** host_status.remoteStorage: Settings > Storage frames for another machine are forwarded; null before a status. */
  protected remoteStorageSupported: boolean | null = null;
  protected remoteSkillsMcp = false;
  /** host_status.remoteMcpEdit: this host adds and changes MCP servers on another machine (upsert_mcp_server). */
  protected remoteMcpEdit = false;
  /** host_status.remoteSourceControl: this host runs Settings > Source Control on another machine (forge_providers
   * without a thread, forge_github_app). */
  protected remoteSourceControl = false;
  /** host_status.remoteComputerUse: this host reads another machine's computer-use permissions and its threads'
   * always-allowed apps (computer_use_permissions, list_computer_use_apps, revoke_computer_use_app with machine). */
  protected remoteComputerUse = false;
  /** host_status.remoteDevices: this host runs Settings > Devices on another machine (device_settings with machine). */
  protected remoteDevices = false;
  /** host_status.remoteMemory: this host runs Settings > Memory on another machine (memory frames with machine). */
  protected remoteMemory = false;
  /** host_status.remoteSecrets: this host runs Settings > Security & System > Secrets on another machine (secret frames with machine). */
  protected remoteSecrets = false;
  protected remoteArtifacts = false;
  /** host_status.remoteBots: this host runs Settings > Bots & Channels on another machine (bot and Slack frames with machine). */
  protected remoteBots = false;
  /** host_status.remoteFleetRouting: this host runs Fleet > Routing's Remote MCP Connect on another machine (fleet_routing with machine). */
  protected remoteFleetRouting = false;
  protected remoteThreadContextSupported: boolean | null = null;
  /** S5c-C1b host_status.botModelPolicy: one-reply overrides, approved fallbacks, actualExecution; null before a status. */
  protected botModelPolicySupported: boolean | null = null;
  /** The host forwards mark_read for another machine's thread (host_status remoteMarkRead); null until a status. */
  protected remoteMarkReadSupported: boolean | null = null;
  /** The host forwards the other thread commands naming another machine (host_status remoteThreadCommands). */
  protected remoteThreadCommandsSupported: boolean | null = null;
  /** The host forwards delete_thread / archive_thread for another machine's thread (host_status remoteDeleteArchive). */
  protected remoteDeleteArchiveSupported: boolean | null = null;
  /** The host's host_status.softDeleteReceipts: false = delete is permanent; null until a status or from an older host. */
  protected softDeleteReceiptsValue: boolean | null = null;
  /** host_status.botChatTabs (#4246): the host opens, closes and reopens bot chat tabs (bot_chat_tab). */
  protected botChatTabsValue = false;
  /** The host carries a remote thread's secret answer to its machine (host_status remoteSecretAnswers). */
  protected remoteSecretAnswersSupported: boolean | null = null;
  /** The host serves images and files of another machine's thread (host_status remoteAssets). */
  protected remoteAssetsSupported: boolean | null = null;
  /** The host reads a remote thread's skills from its machine (host_status remoteSkills). */
  protected remoteSkillsSupported: boolean | null = null;
  /** The host forwards a side chat start and fork_thread for another machine's thread (host_status remoteSideChatFork). */
  protected remoteSideChatForkSupported: boolean | null = null;
  /** The host forwards reorder_pinned_thread and stop_held_turn for another machine's thread (host_status remoteMoreThreadCommands). */
  protected remoteMoreThreadCommandsSupported: boolean | null = null;
  protected remoteThreadWorkspaceSupported: boolean | null = null;
  protected remoteMergeAndReceiptsSupported: boolean | null = null;
  protected remoteRemoveWorktreeSupported: boolean | null = null;
  /** The host forwards Approve & Run of another machine's setup script or Git hook (host_status remoteWorktreeScripts). */
  protected remoteWorktreeScriptsSupported: boolean | null = null;
  /** host_status.storageCleanupBackground: cleanup commands may ask for an answer at once (lane WC). */
  protected storageCleanupBackgroundSupported = false;
  /** The host marks checkpoint-reverted turns itself (host_status checkpointRevertMarkers, backlog P1.md:318). */
  protected checkpointRevertMarkersSupported: boolean | null = null;
  /** The host relays a remote thread's live preview frames from its machine (host_status remotePreview). */
  protected remotePreviewSupported: boolean | null = null;
  /** The host takes a typed answer to a durable decision (host_status decisionFreeText). */
  protected decisionFreeTextSupported: boolean | null = null;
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
  protected previewDisconnectEpoch = 0;
  /** Paired phones (lane R-E, phones.ts): subscribed only while host_status says the host serves phones. */
  protected readonly phonesFeed = new PhonesFeedController((frame) => this.send(frame), (prefix) => `${prefix}-${++this.subCounter}`, this.hostStatusFeed);
  /** Pull request refresh epochs (C-3b, pullRequestRefreshes.ts): subscribed while host_status says threadPrTracking. */
  protected readonly pullRequestRefreshesFeed = new PullRequestRefreshesFeedController((frame) => this.send(frame), (prefix) => `${prefix}-${++this.subCounter}`, this.hostStatusFeed);
  /** Durable artifacts per machine (GOAT Artifacts P1-D, artifacts.ts): subscribed while a view uses a machine. */
  protected readonly artifactsFeed = new ArtifactsFeedController((frame) => this.send(frame), (prefix) => `${prefix}-${++this.subCounter}`, this.hostStatusFeed, (frame) => this.command(frame));
  /** Live memory status feed (MS-H subscribe_memory -> memory_status). */
  protected readonly memoryFeed = new MemoryStatusFeedController((frame) => this.send(frame), () => `memory-${++this.subCounter}`);
  /** Every machine's provider limits (fleetUsageFeed.ts): subscribed only while host_status.fleetUsage says the host serves it. */
  protected readonly fleetUsageFeed = new FleetUsageFeedController((frame) => this.send(frame), (prefix) => `${prefix}-${++this.subCounter}`, this.hostStatusFeed);
  /** The host's bot attention events (attentionFeed.ts): one cursor-resumed subscription while anything watches. */
  protected readonly attentionFeed = new AttentionFeedController((frame) => this.send(frame), (prefix) => `${prefix}-${++this.subCounter}`);
  /** Another machine's projects (remoteProjectsFeed.ts): subscribed only while host_status.remoteProjects says the host routes them. */
  protected readonly remoteProjectsFeed = new RemoteProjectsFeedController((frame) => this.send(frame), (prefix) => `${prefix}-${++this.subCounter}`, this.hostStatusFeed);
  /** Per-machine remote settings & providers feeds (P1 machine-scoped settings). */
  protected readonly remoteSettingsFeeds = new RemoteSettingsFeedRegistry({
    isOpen: () => this.snapshot.connection === "open",
    capability: () => this.remoteSettingsSupported,
    send: (frame) => this.send(frame),
    nextSubId: (prefix) => `${prefix}-${++this.subCounter}`,
  });
  /** Per-machine Settings > Storage cleanup feeds and runs (R2 remote parity S4). */
  protected readonly remoteStorage = new RemoteStorageCleanupRegistry({
    isOpen: () => this.snapshot.connection === "open",
    capability: () => this.remoteStorageSupported,
    send: (frame) => this.send(frame),
    nextSubId: (prefix) => `${prefix}-${++this.subCounter}`,
    newKey: () => newId(),
    command: (frame, clientRequestId) => this.command(frame, clientRequestId),
  });
  /** Per-machine `open_machine` status & error tracking, keyed by `machine.nodeId`. */
  protected machineOpenStates = new Map<string, MachineOpenState>();
  protected machineOpenGen = new Map<string, number>();
  protected machineOpenWatchers = new Map<string, Set<() => void>>();
  /** Per-machine Pen 2 interest holds (@goat2/client machineInterest.ts, open once per elevation): keeps unselected remote machines at summary. */
  protected readonly machineInterest = new MachineInterestCoordinator(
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
    { initialHidden: typeof document !== "undefined" && document.visibilityState === "hidden" },
  );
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
  protected browserOwnersReady = new Map<string, string | undefined>();
  /** The host's settings, or null while unknown or refused (a host without the settings feed). */
  protected lastSettings: HostSettings | null = null;
  /** Whether the connected host injects external MCP servers into engine sessions (W4-3 Slice 2). */
  protected lastExternalMcpInjectionEnabled = false;
  readonly outbox: Outbox;
  protected outboxSending = false;
  protected outboxLastSendEnd = 0;
  getOutboxLastSendEnd = () => this.outboxLastSendEnd;
  protected readonly cache: CacheStorage | null;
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
  protected cardPublishTimer: ReturnType<typeof setTimeout> | null = null;
  protected cardPublishFrame: number | null = null;
  // Copy on write (owner 2026-11-30, P5-N's hidden-window find): the published card map is copied only if it left the
  // client (getSnapshot, the cache) since it was published; while nobody has seen it, later cards are written into it in
  // place, so a publish costs the changed cards, not all of them. Whoever read a map keeps an unchanged one.
  protected cardsShared = true;
  protected connectionListeners = new Set<() => void>();
  protected cardWatchers = new Set<CardWatcher>();
  /** Set while a card draft is published: its cards already woke the card watchers (writeCard). */
  protected cardChangeIds: Set<string> | undefined;
  /** When any card watcher last woke: watchers share this clock after their first look, so the readers that wake while
   * the window is hidden (notifications, the dock badge) read the cards in the same tick, and the copy-on-write card map
   * is copied at most once per interval for all of them (review P2 on c647dd7). */
  protected cardWakeAt = -Infinity;
  protected notifyScheduled = false;
  protected toolOutputTimer: ReturnType<typeof setTimeout> | null = null;
  protected startAttempt: { fingerprint: string; id: string; pending: Promise<CommandResult> | null } | null = null;
  protected uncertainStarts = new Map<string, string>();
  protected startListeners = new Set<() => void>();
  protected mutationAttempts = new Map<string, { id: string; pending: Promise<CommandResult> | null; uncertain: boolean }>();


  // Implemented by the layers above; the field initializers above call them lazily.
  protected abstract send(frame: ClientFrame): void;
  abstract command<T extends CommandBody>(body: T, clientRequestId?: string, options?: CommandOptions): Promise<CommandResult>;
  abstract openMachine(machine: MachineRef, clientRequestId?: string): Promise<CommandResult>;
  abstract setMachineInterest(machine: MachineRef, level: MachineInterest, clientRequestId?: string): Promise<CommandResult>;
  protected abstract clearMachineOpenState(nodeId: string): void;

  constructor(transport: Transport, opts: { outbox: OutboxStorage; cache: CacheStorage | null; demo: string | null }) {
    this.transport = transport;
    this.cache = opts.cache;
    this.outbox = new Outbox(opts.outbox, newId);
  }
}

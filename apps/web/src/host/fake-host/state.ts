// FakeHost layer 1: every field (in the original declaration order, so initialisation order is unchanged), the
// constructor, and the emit / log / run helpers the command layers share.
import type { FakeCleanupScene } from "./threadCleanup.ts";
import {
effectiveThreadCwd
} from "../threadCwd.ts";
import type { StorageCleanupReport,StorageCleanupRun } from "../wire.ts";
import type { BotWorkRow,ProjectCloneSnapshot,StorageCompaction,StorageMeasurement,VaultFenceHostStatus,WorktreeInventory } from "@goat2/contracts-rs";
import type { ConnectionState } from "../transport.ts";
import { type InheritedHistory,type InheritedHistoryCursor,type InheritedHistorySegment } from "@goat2/contracts-rs";
import type { KeybindingEntry } from "@goat2/contracts-rs";
import type { AccountJoinApprovalRequest,AttachmentUploadRequest,ClientAppearanceSettings,ComputerUsePermissions,FleetSnapshot,MachineIdentity,MachineInvite,MachineRef,ManagedSecretEntry,PhoneInvite,PhoneRow,PoolOwner,Project,SshHostEntry,TailnetPeerList,CodeJoinRequest,CodeJoinOutcome } from "@goat2/contracts-rs";
import { FakeTerminals } from "../fakeTerminals.ts";
import { FakeMemory } from "../fakeMemory.ts";
import { FakeArtifacts } from "../fakeArtifacts.ts";
import { FakeProactiveStore } from "./proactive.ts";
import type { FakeOnePassword } from "./onePasswordScene.ts";
import { createDefaultFakeCodexHooksState, type FakeCodexHooksState } from "./codexHooks.ts";
import { DEFAULT_PROACTIVE_BOT_SETTINGS, isProviderReadyForSelection, resolveCatalogFreshness } from "@goat2/client";
import { persistenceEnabled, supportsPersistence } from "@goat2/client/persistence";
import { modelSelectionsEqual } from "../../providers/modelTraits.ts";
import type { ProactiveBotSettings } from "@goat2/contracts-rs";
import { createProject,deleteProject,openProjectFolder,updateProject,type ProjectOutcome } from "../fakeProjects.ts";
import { FakeFleetUpdateController } from "../fleetUpdateRpc.ts";
import type { ServerProviderEntry } from "../../providers/wire.ts";
import type { ClientFrame,CommandResult,CommandValue,DesktopAppsListing,DevImportReport,DevImportStatus,GlobalSkillEntry,HostFrame,HostSettings,ThreadCard,ThreadDeleteReceipt,UsageLedgerSnapshot } from "../wire.ts";
import { TUI_HOLDS,FAKE_TUI_PROGRAMS,type Ev,type StopAgentTarget,type StopAgentResult,type FakeThread,type FakeWorld,type FakeOptions } from "./types.ts";
import { fakeHostCounters,encodedBytes,inheritedContext,line,item,defaultFakeHostSettings } from "./helpers.ts";


export abstract class FakeHostState {
  /** Demo preset "routines" (host_status.remoteRoutines); null: a host without scheduled tasks. */
  routines: import("../fakeRoutines.ts").FakeRoutines | null = null;
  /** Demo preset "external-jobs" (host_status.externalJobs); null: a host without them. */
  externalJobs: import("../fakeExternalJobs.ts").FakeExternalJobs | null = null;
  protected reviewedDeployments = new Set<number>();
  protected demoIssueCreationTimes = new Map<number, string>();
  // Cursor tokens are opaque in the fake; a stable token is assigned to each complete lineage.
  protected lineageTokens = new Map<string, string>();
  protected deleteReceipts = new Map<string, { receipt: ThreadDeleteReceipt; snapshot: FakeThread }>();
  protected deleteReceiptCounter = 0;
  /** What delete_finished_threads finds in the threads' folders, and which deletes fail. */
  readonly cleanupScene: FakeCleanupScene = { folders: {}, failures: {} };
  protected readonly forgeScopes = new Map<string, string>();
  protected restoredWorktrees = new Set<string>();
  protected worktreeInventory: WorktreeInventory | null = null;
  protected appearance: ClientAppearanceSettings = { themeMode: "system", customThemes: [] };
  protected clientSettings: import("../../onboarding/welcomeSettings.ts").WelcomeSettings = {};
  protected appearanceSyncSupported = true;
  protected themeStudioSupported = true;
  /** Tests: update_appearance refused (all, or those whose theme CSS contains cssIncludes), as the host refuses CSS. */
  protected appearanceUpdateRefusal: { readonly message: string; readonly cssIncludes?: string } | null = null;
  /** Tests: update_appearance answered only once this settles (a slow host). */
  protected appearanceUpdateGate: Promise<void> | null = null;
  /** Settings > Shortcuts' custom rules as goat2-host keeps them in <dataDir>/keybindings.json (P6-K). */
  protected keybindings: KeybindingEntry[] = [];
  /** Whether <dataDir>/keybindings.json exists (any save creates it, even of an empty list). */
  protected keybindingsFileExists = false;
  protected keybindingsServed = true;
  /** Opt-in demo scene (`?fake=bot-channels` or `enableBotChannelsScene()`): off by default, matching `slackChannel`. */
  protected botChannelsServed = false;
  protected codexHooksState: FakeCodexHooksState = createDefaultFakeCodexHooksState();
  protected worktreeRemovalAvailable = true;
  /** The worktree-cleanup scenes serve C5-37 storage cleanup with a preview; every other scene refuses it (not_available). */
  protected cleanupServed = false;
  protected cleanupSubs = new Set<string>();
  /** Lane WC: host_status.storageCleanupBackground, background confirms and storage_cleanup_run frames. Off until
   * serveCleanupRuns(), as on an older host that answers a confirm after its run. */
  protected cleanupRunsServed = false;
  /** The remote-checkpoints scene: host_status remotePanels, remoteThreadCommands and remoteSideChatFork, and a ready
   * checkpoint turn list from `vcs_diff` (scope turn), as a host that forwards a remote thread's checkpoints does. */
  protected remoteCheckpointsServed = false;
  protected cleanupRunHeld = false;
  protected cleanupRun: StorageCleanupRun | null = null;
  protected cleanupRunSeq = 0;
  protected cleanupReport: StorageCleanupReport | null = null;
  state: ConnectionState = "connecting";
  /** E2E-only injected directory replies; absent entries retain the demo's unavailable response. */
  browseDirectories: Record<string, import("@goat2/contracts-rs").DirectoryBrowse> = {};
  browseErrors: Record<string, NonNullable<CommandResult['error']>> = {};
  /** New folder in the demo Files tree: the folders made per workspace (cwd), workspace-relative. */
  createdWorkspaceFolders = new Map<string, Set<string>>();
  /** Tests only: when set, mark_read is refused with this error code. */
  refuseMarkRead: string | null = null;
  protected frameCbs = new Set<(f: HostFrame) => void>();
  protected stateCbs = new Set<(s: ConnectionState) => void>();
  protected cardSubs = new Set<string>();
  protected threadSubs = new Map<string, string>(); // subId -> threadId
  /** subId -> the other machine a thread subscription named: its live lines name that machine too, as its replay does. */
  protected threadSubMachines = new Map<string, MachineRef>();
  protected browserOwners = new Map<string, Map<string, { generation: number; owner: string; sequence: number }>>();
  protected browserOwnerSequence = 0;
  protected browserOwnerEpoch = "fake-owner-epoch";
  protected providerSubs = new Map<string, () => void>(); // subId -> stop
  protected providerSubEmitters = new Map<string, (list: ServerProviderEntry[]) => void>();
  protected lastProviders: ServerProviderEntry[] = [];
  protected deletedProviders = new Set<string>();
  protected settingsSubs = new Set<string>();
  protected projectSubs = new Set<string>();
  /** subscribe_projects with machine: subId -> that machine's nodeId. */
  protected remoteProjectSubs = new Map<string, string>();
  protected projectCloneSubs = new Set<string>();
  protected projectClones: ProjectCloneSnapshot[] = [];
  projectCloneHandler: ((frame: Extract<ClientFrame, { type: "clone_project" }>) => Omit<CommandResult, "reqId">) | null = null;
  cancelProjectCloneHandler: ((frame: Extract<ClientFrame, { type: "cancel_project_clone" }>) => Omit<CommandResult, "reqId">) | null = null;
  protected hostStatusSubs = new Set<string>();
  protected fleetSubs = new Set<string>();
  protected fleetSummarySubs = new Map<string, number>();
  protected usageSubs = new Set<string>();
  protected previewFrameSubs = new Map<string, { readonly threadId: string; readonly bundleId?: string; readonly target?: string }>();
  protected usageLedgerOverride: UsageLedgerSnapshot | null = null;
  protected usageRefused: { code: string; message: string } | null = null;
  protected computerUseState: { emergencyStopped: boolean; reason: string | null; stoppedAt: number | null } = {
    emergencyStopped: false,
    reason: null,
    stoppedAt: null,
  };
  protected settings: HostSettings = defaultFakeHostSettings();
  /** In-memory secret store for FakeHost external MCP servers (never emitted on settings frames). */
  protected mcpSecrets = new Map<string, string>();
  protected globalSkillsDir = "/demo/.goat/skills";
  protected globalSkills: GlobalSkillEntry[] = [];
  readonly terminals = new FakeTerminals({
    schedule: (run) => this.schedule(run),
    deliver: (frame) => this.deliver(frame),
  });
  // rerun: a state-free command (handoff_take_over) reserves its key for conflict checks but is never replayed.
  protected results = new Map<string, { args: string; result: Omit<CommandResult, "reqId">; rerun?: boolean }>();
  protected checkpointUndo = new Map<string, { readonly turn: number }>();
  protected linkedPullRequests = new Map<string, Array<import("@goat2/contracts-rs").PullRequestSummary>>();
  protected terminalOpens = new Map<string, { args: string; result: Omit<CommandResult, "reqId"> }>();
  /** P3-T TUI hand-off: the TUI terminal holding each thread's session (released when it ends or is closed). */
  protected tuiTerminals = new Map<string, string>();
  protected queueHeldByThread = new Map<string, boolean>();
  protected queueRevisionByThread = new Map<string, number>();
  protected readonly opts: Required<Omit<FakeOptions, "fleetUpdates">>;
  protected readonly fleetUpdates: FakeFleetUpdateController;
  protected closed = false;
  protected uploadScene = false;
  uploadHttpBase: string | null = null;
  protected restoreUploadXhr: (() => void) | null = null;
  protected uploadSeq = 0;
  protected uploads = new Map<string, { threadId: string | null; draft: boolean; attachment: AttachmentUploadRequest; attachmentId: string; expiresAt: number; bytes?: Uint8Array }>();
  readonly world: FakeWorld;
  /** Every client frame received (tests). */
  readonly received: ClientFrame[] = [];

  /** R-D identity alerts as goat2-host raises them (e2e/fleet.spec.ts): a second paired machine and two refused Pen
   * nodes, one claiming that machine's device id (holder) and one with no holder. The demo still answers trust_machine
   * and forget_machine not_available. */
  protected fleetAlerts = false;
  /** e2e (G27): demo machines with given load per core and memory share instead of this device's sample. */
  protected fleetRows: ReadonlyArray<{ name: string; loadPerCore: number; memoryShare: number }> | null = null;
  /** Screen tests and e2e (composer machine picker): serve this exact fleet snapshot from now on. */
  protected fleetOverride: FleetSnapshot | null = null;
  /** Demo preset phone-scan (#4675): a phone that scans each new pairing QR shortly after it is shown. */
  protected phoneAutoScan: { readonly name: string; readonly platform: string; readonly code: string } | null = null;
  /** E2E (usage fleet): each machine's own provider list by node id, as goat2-host relays a remote machine's
   * subscribe_providers; `local` replaces this host's own list. Serves host_status.remoteSettings so the client opens
   * per-machine provider feeds. Off until serveFleetProviders(). */
  protected fleetProviders: { readonly local: ServerProviderEntry[] | null; readonly byNode: Readonly<Record<string, ServerProviderEntry[]>> } | null = null;
  /** Other machines' CLI usage ledgers for query_usage machine / fleet; off (an older host) until serveRemoteUsageLedgers(). */
  protected remoteUsageLedgers: { readonly byNode: Readonly<Record<string, import("./usageScope.ts").FakeMachineLedger>>; readonly local: import("@goat2/contracts-rs").MachineRef } | null = null;

  /** R-D phones as goat2-host serves them (e2e/fleet.spec.ts): host_status.phones, the list, one live invite, waiting
   * pairings. Off until servePhones(), as on a host without Pen. */
  protected phonesServed = false;
  /** Whether this machine has a relay a phone may dial (signed in). Without one a phone reaches it only over Pen's
   * direct listener, so with connections on this network off create_phone_invite is refused (phones.rs NoPath). */
  protected phoneRelay = true;
  /** create_phone_invite calls the host took (tests read them). */
  phoneInviteCalls = 0;
  protected phoneSubs = new Set<string>();
  protected machineCheck: { readonly runId: string; readonly phoneName: string; readonly code: string; readonly expiresAt: number } | null = null;
  protected onePassword: FakeOnePassword | null = null;
  protected vaultFence: VaultFenceHostStatus | null = null;
  /** Why the host does not take the switch, when it does not. */
  refuseVaultFence: string | null = null;
  protected phoneList: PhoneRow[] = [];
  protected phoneInvite: PhoneInvite | null = null;
  protected phonePairings = new Map<string, { inviteId: string; name: string; platform: string; code: string; expiresAt: string }>();
  protected phoneSeq = 0;
  /** goat2_p7_host_events S5/S2 as goat2-host serves them with GOAT2_BOT_WATCHDOG: host_status.botWorkLedger and
   * botStallAlerts (unless advertise is false: rows from a host that does not say it keeps the ledger), then the bot's
   * rows on the cards subscription (bot_work_changed). */
  protected botWatchdog = false;
  /** B-14: host_status.botTools and botSkillsDenylist, as goat2-host serves them with GOAT2_BOT_TOOLS ([serveBotTools]). */
  protected botToolsServed = false;
  protected botWorkRows = new Map<string, BotWorkRow[]>();
  /** work_stall_wait commands the host took (tests read them). */
  readonly stallWaits: Array<{ threadId: string; runId: string; lastActivityAt: string }> = [];
  /** work_stall_stop commands the host took (S2b), and whether host_status.botStallStop is advertised with the watchdog. */
  readonly stallStops: Array<{ threadId: string; runId: string; lastActivityAt: string }> = [];
  botStallStopServed = true;
  /** A worker starts a new run (its stall notice is about the old one). */
  protected runSeq = 0;
  protected diskUsageSceneLevel: "ok" | "elevated" | "critical" | null = null;
  /** Scene "storage-measure": host_status.storageMeasure and the measure_storage answer (null: a host without it). */
  protected storageMeasurement: StorageMeasurement | null = null;
  /** Scene "storage-measure": host_status.storageCompact and the compact_storage answer (null: a host without it). */
  protected storageCompaction: StorageCompaction | null = null;
  protected memory: FakeMemory | null = null;
  protected readonly proactiveStore = new FakeProactiveStore();
  /** GOAT Artifacts P1-D (scene "artifacts"): host_status.artifacts and remoteArtifacts, the artifact frames and feed
   * answered from fakeArtifacts.ts. Off until enabled, as on a host without the store. */
  protected artifacts: FakeArtifacts | null = null;
  /** Connections on this network as goat2-host reports them (host_status.lanConnections, docs/design/pen-lan-off.md):
   * the person's setting from update_settings, Add a machine leases from lan_lease, Windows relay only, and the
   * relayless reason while the setting is on. Off until serveLanConnections(). directModes: the host reports the
   * person's direct mode (lanConnections.mode, TS-1 HostSettings.directMode); without it, a host from before TS-1. */
  protected lanScene: { readonly relayOnly: boolean; readonly relayless: boolean; readonly bindError: string | null; holdListener: boolean; readonly leases: Set<string>; readonly directModes: boolean } | null = null;
  readonly lanLeaseCalls: Array<{ readonly leaseId: string; readonly release: boolean }> = [];
  protected devImportStatus: DevImportStatus | null = null;
  protected devImportReport: DevImportReport | null = null;
  protected managedSecrets: ManagedSecretEntry[] | null = null;
  protected managedSecretSeq = 0;
  protected keepAwakeSupported = false;
  protected computerUsePermissionsFixture: ComputerUsePermissions | null = null;
  protected computerUseAppsByThread: Map<string, string[]> | null = null;
  protected desktopAppsListing: DesktopAppsListing | null = null;
  /** G37 multi-root skills (workspace, user-global roots, built-ins) that `rescan_global_skills` lists next to
   * `<dataDir>/skills`; null serves a host before multi-root listing (goat skills only). */
  protected composerSkillRoots: GlobalSkillEntry[] | null = null;

  /** Part 10 (PRD part10 index.md done conditions 2-3): this machine's names and Tailscale state as goat2-host answers
   * identity_read, advertised with host_status.machineIdentity. Off until serveMachineIdentity(), as on a host without
   * Pen. setTailscale() changes what the next identity_read says, as the host reads Tailscale again on every call. */
  protected machineIdentity: MachineIdentity | null = null;

  /** This tailnet's machines not in this fleet yet, as goat2-host answers tailnet_peers_list (host_status.tailnetPeers).
   * Off until serveTailnetPeers(); the host reads Tailscale again on every call, so a later serveTailnetPeers() is
   * what the next list says. */
  protected tailnetPeers: TailnetPeerList | null = null;

  /** Joining with a six-digit code as goat2-host answers it (host_status.codeJoin, Pen v1.10): code_join_start answers
   * `code`, code_join_finish with confirm ends with `outcome` (joined makes machineIdentity.machines 2), without
   * confirm with cancelled; `waiting` is what host_status.codeJoins lists, and code_join_answer takes a request out.
   * Every code join command lands in codeJoinCalls. Off until serveCodeJoin(). */
  protected codeJoinScene: { code: string; nodeId: string; outcome: CodeJoinOutcome; waiting: CodeJoinRequest[] } | null = null;
  readonly codeJoinCalls: Array<Record<string, unknown>> = [];
  protected accountJoinApprovals: AccountJoinApprovalRequest[] = [];
  protected poolOwner: PoolOwner | null = null;
  readonly accountJoinCalls: Array<Record<string, unknown>> = [];
  protected machineInviteScene: { invite?: MachineInvite; createError?: string; joinError?: string; joinedMachines?: number } | null = null;
  readonly machineInviteCalls: Array<Record<string, unknown>> = [];

  /** Add a machine over SSH as goat2-host answers it (host_status.sshConnect): the hosts it lists, a host key to review
   * first, then the machine joins the fleet and the fleet feed shows it. Off until serveSshConnect(). */
  protected sshScene: { hosts: SshHostEntry[]; joins: Record<string, MachineRef>; trusted: Set<string> } | null = null;
  protected joinedMachines: MachineRef[] = [];
  /** Tests: host_status frames wait (a reconnect before the host's first status) until releaseHostStatus(). */
  protected hostStatusHeld = false;
  /** Idle sends waiting out the start window, per thread. */
  protected starts = new Map<string, { inputIds: string[]; timer: ReturnType<typeof setTimeout> }>();

  constructor(world: FakeWorld, opts: FakeOptions = {}) {
    this.world = world;
    if (world.globalSkillsDir !== undefined) this.globalSkillsDir = world.globalSkillsDir;
    if (world.globalSkills !== undefined) this.globalSkills = world.globalSkills.map((s) => ({ ...s }));
    const { fleetUpdates, ...baseOpts } = opts;
    this.opts = { connect: "open", latency: 0, runStepMs: 400, startDelayMs: 0, planModeEnabled: false, now: () => new Date().toISOString(), ...baseOpts };
    if (!this.opts.planModeEnabled) {
      for (const t of Object.values(world.threads)) {
        if (t.card.interactionMode === "plan" || t.card.engine.interactionMode === "plan") {
          t.card = { ...t.card, interactionMode: "default", engine: { ...t.card.engine, interactionMode: "default" } };
        }
      }
    }
    this.fleetUpdates = new FakeFleetUpdateController(fleetUpdates);
    if (world.cleanupPreview) {
      this.cleanupServed = true;
      const now = this.opts.now();
      this.cleanupReport = { trigger: "automatic", startedAt: now, finishedAt: now, entries: [], counts: { removed: 0, kept: 0, failed: 0 }, omittedCount: 0, bytesFreed: 0, worktreePreview: { id: "preview-demo", plannedCount: 3, startedAt: now, seenAt: null, activatesAt: null, requiresConfirmation: world.cleanupPreview.requiresConfirmation } };
    }
    if (this.opts.connect === "open") setTimeout(() => this.setState("open"), 0);
    if (typeof window !== "undefined") (window as unknown as { __goat2FakeHost?: FakeHostState }).__goat2FakeHost = this; // e2e reaches the demo host
  }
  protected inheritedHistory(threadId: string, cursor?: InheritedHistoryCursor, limit = 500, budget = 256 * 1024): InheritedHistory | undefined {
    const target = this.world.threads[threadId];
    if (!target?.card.forkedFrom) {
      if (cursor) throw new Error("invalid inherited cursor");
      return undefined;
    }
    const incomplete = (): InheritedHistory => ({ status: "incomplete", detail: "Inherited history is unavailable.", segments: [] });
    const lineage: Array<{ source: FakeThread; link: NonNullable<ThreadCard["forkedFrom"]> }> = [];
    const seen = new Set([threadId]);
    let current: FakeThread | undefined = target;
    while (current?.card.forkedFrom) {
      const link: NonNullable<ThreadCard["forkedFrom"]> = current.card.forkedFrom;
      const source: FakeThread | undefined = this.world.threads[link.threadId];
      if (!source || seen.has(link.threadId) || link.epoch !== source.card.epoch || seen.size > 64 || link.seq < 1 || !source.lines.some((line) => line.seq === link.seq)) return incomplete();
      seen.add(link.threadId);
      lineage.unshift({ source, link });
      current = source;
    }
    const lineageKey = JSON.stringify(lineage.map(({ link }) => link));
    let hash = this.lineageTokens.get(lineageKey);
    if (!hash) { hash = (this.lineageTokens.size + 1).toString(16).padStart(64, "0"); this.lineageTokens.set(lineageKey, hash); }
    let index = cursor?.segment ?? lineage.length - 1;
    const initial = lineage[index];
    if (!initial) throw new Error("invalid inherited cursor");
    let through = cursor?.through ?? initial.link.seq;
    if (cursor && (cursor.v !== 1 || cursor.threadId !== threadId || cursor.epoch !== target.card.epoch || cursor.lineageHash !== hash || !Number.isInteger(index) || index < 0 || index >= lineage.length || !Number.isInteger(through) || through < 1 || through > initial.link.seq)) throw new Error("invalid inherited cursor");
    for (;;) {
      const segment = lineage[index];
      if (!segment) throw new Error("invalid inherited cursor");
      const { source, link } = segment;
      const selected = source.lines.filter((line) => line.seq <= through).slice(-limit);
      if (selected.length === 0) {
        if (index === 0) return { status: "resolved", segments: [] };
        index--;
        const previous = lineage[index];
        if (!previous) throw new Error("invalid inherited cursor");
        through = previous.link.seq;
        continue;
      }
      while (selected.length > 0) {
        const firstLine = selected[0];
        if (!firstLine) break;
        const first = firstLine.seq;
        const context = inheritedContext(source.lines, first, selected);
        if (context === null) return incomplete();
        const previous = lineage[index - 1];
        if (index > 0 && !previous) throw new Error("invalid inherited cursor");
        const next = first > 1 ? { segment: index, through: first - 1 } : previous ? { segment: index - 1, through: previous.link.seq } : undefined;
        const segment: InheritedHistorySegment = { threadId: link.threadId, epoch: source.card.epoch, through, contextLines: context, lines: selected };
        const answer: InheritedHistory = { status: "resolved", segments: [segment], ...(next ? { nextCursor: { v: 1, threadId, epoch: target.card.epoch, lineageHash: hash, ...next } } : {}) };
        if (encodedBytes(answer) <= budget) return answer;
        if (selected.length === 1) return incomplete();
        selected.shift();
      }
    }
  }
  protected setState(s: ConnectionState) {
    this.state = s;
    for (const cb of this.stateCbs) cb(s);
  }
  protected emit(f: HostFrame) {
    if (this.closed || this.state !== "open") return;
    this.schedule(() => this.deliver(f));
  }
  protected deliver(f: HostFrame) {
    if (!this.closed && this.state === "open") for (const cb of this.frameCbs) cb(f);
  }
  protected schedule(run: () => void) {
    if (this.opts.latency > 0) setTimeout(run, this.opts.latency); else queueMicrotask(run);
  }

  protected ok(value: CommandValue = {}): Omit<CommandResult, "reqId"> { return { type: "command_result", ok: true, value }; }

  /** Lane RP: what the real host answers before it relays Add project to another machine of the fleet. */
  protected remoteAddProjectRefusal(nodeId: string, name: string): Omit<CommandResult, "reqId"> | null {
    const options = this.world.machineOptions?.[nodeId];
    const label = name.trim() || nodeId;
    if (!options) return { type: "command_result", ok: false, error: { code: "unavailable", reason: "remote_unreachable", message: label + " is offline or unreachable", retryable: true } };
    if (!options.addProject) return { type: "command_result", ok: false, error: { code: "failed_precondition", reason: "remote_outdated", message: label + " runs an older GOAT 2 that cannot add projects from another machine; update it from Fleet", retryable: false } };
    return null;
  }

  /** Lane RP: open_project_folder / create_project on another machine: the project joins that machine's options. */
  protected remoteProjectCommand(frame: Extract<ClientFrame, { type: "create_project" | "open_project_folder" }>, machine: MachineRef, now: string): Omit<CommandResult, "reqId"> {
    const refused = this.remoteAddProjectRefusal(machine.nodeId, machine.name);
    const machineOptions = this.world.machineOptions;
    const options = machineOptions?.[machine.nodeId];
    if (refused || !machineOptions || !options) return refused ?? this.fail("not_available", "This machine is not in the demo.");
    const projects = [...options.projects];
    const home = this.world.machineBrowse?.[machine.nodeId]?.["~/"]?.parentPath;
    const expand = (root: string) => (root.startsWith("~/") && home ? home + "/" + root.slice(2) : root);
    const newId = () => { let id: string; do id = "prj-" + machine.nodeId + "-" + ++fakeHostCounters.project; while (projects.some((p) => p.id === id)); return id; };
    // That machine's folders are the ones its browse listing knows; open_project_folder of another is the real host's
    // workspace_root_not_found (the palette then offers Create & Add).
    const folders = new Set(Object.values(this.world.machineBrowse?.[machine.nodeId] ?? {}).flatMap((l) => [l.parentPath, ...l.entries.map((e) => e.fullPath)]));
    if (frame.type === "open_project_folder" && !folders.has(expand(frame.workspaceRoot).replace(/\/+$/, ""))) {
      return { type: "command_result", ok: false, error: { code: "not_found", reason: "workspace_root_not_found", message: "Workspace folder not found.", retryable: false } };
    }
    const outcome = frame.type === "create_project"
      ? createProject(projects, { ...frame, ...(frame.workspaceRoot !== undefined ? { workspaceRoot: expand(frame.workspaceRoot) } : {}) }, now, newId)
      : openProjectFolder(projects, { ...frame, workspaceRoot: expand(frame.workspaceRoot) }, now, newId);
    if (!("value" in outcome)) return { type: "command_result", ok: false, error: outcome.error };
    machineOptions[machine.nodeId] = { ...options, projects };
    return this.ok(outcome.value);
  }

  /** delete_thread's recovery receipt and removal. */
  protected softDelete(t: FakeThread, now: string): ThreadDeleteReceipt {
    const deletedMs = Date.parse(now);
    const receiptId = `del-fake-${++this.deleteReceiptCounter}`;
    const receipt: ThreadDeleteReceipt = {
      receiptId,
      threadId: t.card.id,
      ...(t.card.title ? { title: t.card.title } : {}),
      ...(t.card.projectId ? { projectId: t.card.projectId } : {}),
      ...(t.card.workspace?.branch ? { branch: t.card.workspace.branch } : {}),
      deletedAt: now,
      expiresAt: new Date((Number.isFinite(deletedMs) ? deletedMs : Date.now()) + 7 * 24 * 60 * 60 * 1000).toISOString(),
    };
    this.deleteReceipts.set(receiptId, {
      receipt,
      snapshot: { card: { ...t.card }, lines: [...t.lines], ...(t.assets ? { assets: { ...t.assets } } : {}) },
    });
    this.removeThread(t.card.id);
    return receipt;
  }

  /** delete_thread's removal: pending starts and timers of the thread go with it, card subscribers get card_removed. */
  protected removeThread(threadId: string) {
    const pending = this.starts.get(threadId);
    if (pending) { clearTimeout(pending.timer); this.starts.delete(threadId); }
    delete this.world.threads[threadId];
    const cardSeq = ++fakeHostCounters.cardSeq;
    for (const subId of this.cardSubs) this.emit({ type: "card_removed", subId, threadId, cardSeq });
  }

  protected liveProjects(): Project[] { return (this.world.projects ?? []).filter((p) => p.deletedAt === null); }

  /** C5-15 project commands; a change sends the projects feed again, as goat2-host's projects module does. */
  protected projectCommand(frame: Extract<ClientFrame, { type: "create_project" | "update_project" | "delete_project" | "open_project_folder" }>, now: string): Omit<CommandResult, "reqId"> {
    if ((frame.type === "create_project" || frame.type === "open_project_folder") && frame.machine) return this.remoteProjectCommand(frame, frame.machine, now);
    if (this.world.projectsRefused !== undefined) return this.fail("not_available", "Projects are unavailable.");
    const projects = (this.world.projects ??= []);
    const newId = () => { let id: string; do id = `prj-demo-${++fakeHostCounters.project}`; while (projects.some((p) => p.id === id)); return id; };
    let outcome: ProjectOutcome;
    switch (frame.type) {
      case "create_project": {
        const home = this.browseDirectories["~/"]?.parentPath;
        const workspaceRoot = frame.workspaceRoot?.startsWith("~/") && home ? `${home}/${frame.workspaceRoot.slice(2)}` : frame.workspaceRoot;
        const missingPaths = Object.entries(this.browseErrors).filter(([path, error]) => {
          const resolved = path.startsWith("~/") && home ? `${home}/${path.slice(2)}` : path;
          return error.code === "not_found" && resolved.replace(/\/+$/, "") === workspaceRoot?.replace(/\/+$/, "");
        });
        if (missingPaths.length && !frame.createWorkspaceRootIfMissing) return { type: "command_result", ok: false, error: { code: "not_found", reason: "workspace_root_not_found", message: "Workspace folder not found.", retryable: false } };
        outcome = createProject(projects, workspaceRoot === undefined ? frame : { ...frame, workspaceRoot }, now, newId);
        if ("value" in outcome) for (const [path] of missingPaths) delete this.browseErrors[path];
        break;
      }
      case "update_project": outcome = updateProject(projects, frame, now); break;
      case "open_project_folder": {
        const home = this.browseDirectories["~/"]?.parentPath;
        const missing = Object.entries(this.browseErrors).some(([path, error]) => {
          const resolved = path.startsWith("~/") && home ? `${home}/${path.slice(2)}` : path;
          const requested = frame.workspaceRoot.startsWith("~/") && home ? `${home}/${frame.workspaceRoot.slice(2)}` : frame.workspaceRoot;
          return error.code === "not_found" && resolved.replace(/\/+$/, "") === requested.replace(/\/+$/, "");
        });
        if (missing) return { type: "command_result", ok: false, error: { code: "not_found", reason: "workspace_root_not_found", message: "Workspace folder not found.", retryable: false } };
        outcome = openProjectFolder(projects, frame, now, newId); break;
      }
      case "delete_project": {
        const threadIds = Object.values(this.world.threads).filter((t) => t.card.projectId === frame.projectId).map((t) => t.card.id);
        outcome = deleteProject(projects, frame, threadIds, now);
        // A forced delete deletes the project's threads first (ProjectDeleteInput).
        if ("value" in outcome) for (const id of threadIds) this.removeThread(id);
        break;
      }
    }
    if ("error" in outcome) return { type: "command_result", ok: false, error: outcome.error };
    if (outcome.changed) for (const subId of this.projectSubs) this.emit({ type: "projects", subId, projects: this.liveProjects() });
    return this.ok(outcome.value);
  }

  /** Like goat2-host (core/actor.rs check_tui_free): the thread's session is held while its TUI terminal runs. */
  protected tuiHolds(threadId: string): boolean {
    const terminalId = this.tuiTerminals.get(threadId);
    if (terminalId === undefined) return false;
    if (this.terminals.live(terminalId)) return true;
    this.tuiTerminals.delete(threadId);
    return false;
  }

  /** terminal_open_tui with goat2-host's refusals in its order and words (commands.rs grid check, actor.rs open_tui). */
  protected openTui(frame: Extract<ClientFrame, { type: "terminal_open_tui" }>): Omit<CommandResult, "reqId"> {
    if (!frame.cols || !frame.rows) return this.fail("invalid_request", "cols and rows must be at least 1");
    const t = this.world.threads[frame.threadId];
    if (!t) return this.fail("thread_not_found", "No such thread.");
    if (this.activeRun(t) || this.queued(t).length || this.openRequestIds(t).size) {
      return this.fail("not_allowed", "Wait for the current run and queued or background work to finish before opening the session in the terminal.");
    }
    if (this.tuiHolds(t.card.id)) return this.fail("not_allowed", TUI_HOLDS);
    const native = t.card.engineRef;
    if (!native) return this.fail("not_allowed", "Send a message in this thread to create an engine session first.");
    if (native.driver !== "codex" && native.driver !== "claudeAgent") return this.fail("not_available", "This engine has no terminal UI to resume");
    // The summary as goat2-host lists it: argv[0] the program's absolute path, then the display arguments ("resume <id>"
    // for Codex, "--resume <id>" for Claude; tui_tests.rs), and hc's title, empty until the program sets one
    // (herdr-core v0.1.22 terminals.rs creates the record with an empty title; only an OSC title changes it).
    const shell = [FAKE_TUI_PROGRAMS[native.driver], native.driver === "codex" ? "resume" : "--resume", native.id];
    const cwd = effectiveThreadCwd(t.card);
    if (!cwd) return this.fail("invalid_request", "Thread has no working directory.");
    const terminal = this.terminals.open({ threadId: t.card.id, cols: frame.cols, rows: frame.rows, shell }, cwd, {
      title: "", banner: `GOAT demo terminal UI: ${shell.join(" ")}\r\n`,
    });
    this.tuiTerminals.set(t.card.id, terminal.terminalId);
    return this.ok({ threadId: t.card.id, terminal });
  }
  protected fail(reason: "thread_not_found" | "request_not_found" | "not_queued" | "invalid_request" | "not_allowed" | "stale_run" | "not_available" | "thread_running", message: string): Omit<CommandResult, "reqId"> {
    const code = reason === "not_available" ? "unavailable" as const : reason === "stale_run" ? "conflict" as const : reason === "not_queued" || reason === "thread_running" ? "failed_precondition" as const : reason === "invalid_request" ? "invalid_request" as const : reason === "not_allowed" ? "permission_denied" as const : "not_found" as const;
    return { type: "command_result", ok: false, error: { code, reason, message, retryable: false } };
  }

  protected unavailable(reason: string, code: "not_found" | "unavailable", message: string): Omit<CommandResult, "reqId"> {
    return { type: "command_result", ok: false, error: { code, reason, message, retryable: false } };
  }

  // ------------------------------------------------------------ log helpers
  protected currentQueueRevision(t: FakeThread): number {
    return this.queueRevisionByThread.get(t.card.id) ?? 0;
  }
  protected bumpQueueRevision(t: FakeThread): number {
    const next = this.currentQueueRevision(t) + 1;
    this.queueRevisionByThread.set(t.card.id, next);
    return next;
  }
  protected isQueueHeld(threadId: string): boolean {
    return this.queueHeldByThread.get(threadId) === true;
  }
  protected setQueueHeld(t: FakeThread, held: boolean): number {
    if (this.isQueueHeld(t.card.id) === held) return this.currentQueueRevision(t);
    this.queueHeldByThread.set(t.card.id, held);
    const rev = this.bumpQueueRevision(t);
    this.touch(t, { queueHeld: held, queueRevision: rev });
    return rev;
  }
  protected queueSnapshot(t: FakeThread): import("@goat2/contracts-rs").ThreadQueueSnapshot {
    return {
      threadId: t.card.id,
      queueRevision: this.currentQueueRevision(t),
      held: this.isQueueHeld(t.card.id),
      queuedInputs: this.queuedItems(t),
    };
  }
  protected queuedItems(t: FakeThread): import("@goat2/contracts-rs").QueuedInput[] {
    const byId = new Map<string, import("@goat2/contracts-rs").QueuedInput>();
    let order: string[] = [];
    for (const l of t.lines) {
      if (l.type === "checkpoint") {
        byId.clear();
        order = [];
        for (const q of l.fold.queuedInputs) {
          byId.set(q.inputId, q);
          order.push(q.inputId);
        }
      } else if (l.type === "input.accepted") {
        const q: import("@goat2/contracts-rs").QueuedInput = {
          inputId: l.inputId,
          text: l.text,
          mode: l.mode,
          source: l.from,
          ...(l.attachments ? { attachments: l.attachments } : {}),
          ...(l.contextRecords ? { contextRecords: l.contextRecords } : {}),
          ...(l.quotedMessage ? { quotedMessage: l.quotedMessage } : {}),
        };
        byId.set(l.inputId, q);
        order.push(l.inputId);
      } else if (l.type === "input.changed") {
        if (l.cancelled) {
          byId.delete(l.inputId);
          order = order.filter((id) => id !== l.inputId);
        } else {
          const prev = byId.get(l.inputId);
          if (prev) {
            byId.set(l.inputId, {
              ...prev,
              ...(l.text !== undefined ? { text: l.text } : {}),
              ...(l.mode !== undefined ? { mode: l.mode } : {}),
            });
          }
          if (l.position !== undefined) {
            const idx = order.indexOf(l.inputId);
            if (idx !== -1) {
              order.splice(idx, 1);
              order.splice(Math.max(0, Math.min(order.length, l.position)), 0, l.inputId);
            }
          }
        }
      } else if (l.type === "input.delivered" && l.outcome === "accepted") {
        byId.delete(l.inputId);
        order = order.filter((id) => id !== l.inputId);
      } else if (l.type === "run.started") {
        for (const id of l.inputIds) byId.delete(id);
        order = order.filter((id) => !l.inputIds.includes(id));
      }
    }
    return order.map((id) => byId.get(id)).filter((x): x is import("@goat2/contracts-rs").QueuedInput => x !== undefined);
  }
  protected append(t: FakeThread, ev: Ev) {
    const l = line((t.lines.at(-1)?.seq ?? 0) + 1, this.opts.now(), ev);
    t.lines.push(l);
    const selectionChanged = ev.type === "thread.changed" && ev.modelSelection &&
      !modelSelectionsEqual(ev.modelSelection, t.card.engine.modelSelection);
    if (t.card.persistencePausedRunId && (selectionChanged || ev.type === "input.accepted" ||
        ev.type === "run.started" || ev.type === "session.cleared")) {
      const { persistencePausedRunId: _paused, ...card } = t.card;
      t.card = card;
    }
    const touchesQueue =
      ev.type === "input.accepted" ||
      ev.type === "input.changed" ||
      ev.type === "input.delivered" ||
      (ev.type === "run.started" && ev.inputIds.length > 0);
    if (touchesQueue) {
      const rev = this.bumpQueueRevision(t);
      t.card = { ...t.card, queueRevision: rev, appliedSeq: l.seq, cardSeq: ++fakeHostCounters.cardSeq };
      for (const sub of this.cardSubs) this.emit({ type: "card_changed", subId: sub, card: t.card });
    }
    for (const [subId, threadId] of this.threadSubs) {
      if (threadId !== t.card.id) continue;
      const machine = this.threadSubMachines.get(subId);
      this.emit({ type: "thread_event", subId, threadId, line: l, ...(machine ? { machine } : {}) } as HostFrame);
    }
  }
  protected touch(t: FakeThread, patch: Partial<ThreadCard>) {
    const held = this.isQueueHeld(t.card.id);
    const rev = this.currentQueueRevision(t);
    // As serve_card (goat2-host-core card_overlay.rs): queueHeld only while held, queueRevision only once above 0, so a
    // routine frame keeps the card's shape and the sidebar's quiet rule (threads/quietCards.ts) holds.
    const { queueHeld: _qh, queueRevision: _qr, ...baseCard } = t.card;
    t.card = {
      ...baseCard,
      ...(held ? { queueHeld: true } : {}),
      ...(rev > 0 ? { queueRevision: rev } : {}),
      ...patch,
      updatedAt: this.opts.now(),
      appliedSeq: t.lines.at(-1)?.seq ?? 0,
      cardSeq: ++fakeHostCounters.cardSeq,
    };
    for (const sub of this.cardSubs) this.emit({ type: "card_changed", subId: sub, card: t.card });
  }
  protected activeRun(t: FakeThread): string | null {
    let run: string | null = null;
    for (const l of t.lines) {
      if (l.type === "run.started") run = l.runId;
      if (l.type === "run.finished" && l.runId === run) run = null;
    }
    return run;
  }
  /** Stop: end the active run as interrupted and hold the queue (nothing waiting starts until resume_queue or a send).
   * The thread's own children are left alone. */
  protected stopRun(t: FakeThread, pause = false) {
    const run = this.activeRun(t);
    if (run) {
      this.append(t, { type: "run.finished", runId: run, outcome: "interrupted",
        ...(pause ? { stoppedBy: "persistence_pause", reason: "Paused" } : { reason: "Stopped" }) });
      const { activeRunId: _run, activeRunStartedAt: _at, ...card } = t.card;
      t.card = pause ? { ...card, persistencePausedRunId: run } : card;
    }
    // A Stop inside the start window: the start does not happen, the inputs wait (host: input.changed startsRun false).
    const pending = this.starts.get(t.card.id);
    if (pending) {
      clearTimeout(pending.timer);
      this.starts.delete(t.card.id);
      for (const id of pending.inputIds) this.append(t, { type: "input.changed", inputId: id, startsRun: false });
    }
    // Automatically pause an active goal on USER_STOP, matching host actor semantics.
    let goalPatch: Partial<ThreadCard> = {};
    if (!pause && t.card.goal?.status === "active") {
      const pausedGoal = { ...t.card.goal, status: "paused" as const };
      this.append(t, { type: "goal.updated", goal: pausedGoal });
      goalPatch = { goal: pausedGoal };
    }
    this.queueHeldByThread.set(t.card.id, true);
    this.bumpQueueRevision(t);
    // Every run.finished stamps latestRunCompletedAt, as the host's card fold does (goat2-thread-store fold.rs).
    this.touch(t, { ...goalPatch, status: "idle", ...(run ? { latestRunCompletedAt: this.opts.now(), latestRunOutcome: pause || !persistenceEnabled(t.card.engine.modelSelection) ? "interrupted" : "stopped_by_person" } : {}) });
  }
  /** Ends one running native task of the scene, and the tasks it started, a moment after it was asked for. */
  private stopLiveWork(parentId: string, target: Extract<StopAgentTarget, { kind: "native" }>): StopAgentResult {
    const t = this.world.threads[parentId];
    const known = t?.liveWork?.items.find((work) => work.taskId === target.subagentId);
    if (!t || !known) return { target, status: "unsupported" };
    if (known.runId !== target.expectedRunId) return { target, status: "not_running" };
    setTimeout(() => {
      const items = (t.liveWork?.items ?? []).filter((work) => work.taskId !== known.taskId && work.parentTaskId !== known.taskId);
      t.liveWork = { revision: (t.liveWork?.revision ?? 0) + 1, items, total: items.length };
      for (const [subId, threadId] of this.threadSubs) if (threadId === t.card.id) this.emit({ type: "thread_live_work", subId, threadId, work: t.liveWork });
      // As an engine does: the end is reported first and the item is written later.
      setTimeout(() => {
        const at = this.opts.now();
        const title = known.title ?? null;
        this.append(t, { type: "item.completed", runId: target.expectedRunId, engineLocator: null, item: { ...item(t.card.id, target.expectedRunId, known.itemId ?? known.taskId, at, {
          type: "subagent", subagentId: known.taskId, origin: "provider_native", driver: "claudeAgent", providerInstanceId: "claudeAgent", childThreadId: null, prompt: "", result: null,
          ...(known.workflow ? { workflow: { ...known.workflow, status: "cancelled" } } : {}) }), status: "cancelled", title, startedAt: known.startedAt, completedAt: at } } as Ev);
      }, 1500);
    }, 900);
    return { target, status: "stopping", runId: target.expectedRunId };
  }
  /** One stop_agents target (ClientFrame StopAgents rules). A native target ends the scene's running work; a thread target stops
   * only the run the client saw, then holds that child's queue like stop_thread. The demo's runs end at once, so it never
   * answers stopping. */
  protected stopAgent(parentId: string, target: StopAgentTarget): StopAgentResult {
    if (target.kind === "native") return this.stopLiveWork(parentId, target);
    const child = this.world.threads[target.threadId];
    if (!child || child.card.parent?.threadId !== parentId) return { target, status: "failed" };
    if (this.activeRun(child) !== target.expectedRunId) return { target, status: "not_running" };
    this.stopRun(child);
    return { target, status: "stopped", runId: target.expectedRunId };
  }
  protected openRequestIds(t: FakeThread): Set<string> {
    const open = new Set<string>();
    for (const l of t.lines) {
      if (l.type === "request.opened") open.add(l.requestId);
      if (l.type === "request.resolved") open.delete(l.requestId);
      if (l.type === "checkpoint") for (const r of l.fold.openRequests) open.add(r.requestId);
    }
    return open;
  }
  protected queued(t: FakeThread): string[] {
    let q: string[] = [];
    for (const l of t.lines) {
      if (l.type === "checkpoint") q = l.fold.queuedInputs.map((x) => x.inputId);
      if (l.type === "input.accepted") q.push(l.inputId);
      if (l.type === "run.started") q = q.filter((id) => !l.inputIds.includes(id));
      if (l.type === "input.delivered" && l.outcome === "accepted") q = q.filter((id) => id !== l.inputId);
      if (l.type === "input.changed") {
        const i = q.indexOf(l.inputId);
        if (i < 0) continue;
        if (l.cancelled) { q.splice(i, 1); continue; }
        if (l.position !== undefined) { q.splice(i, 1); q.splice(Math.min(l.position, q.length), 0, l.inputId); }
      }
    }
    return q;
  }
  protected admitStart(t: FakeThread, inputId: string) {
    const delay = this.opts.startDelayMs ?? 0;
    if (delay <= 0) { this.startDemoRun(t, [inputId]); return; }
    const entry = { inputIds: [inputId], timer: setTimeout(() => {
      if (this.world.threads[t.card.id] !== t || this.starts.get(t.card.id) !== entry) return;
      this.starts.delete(t.card.id);
      // Only what is still waiting (another command may have started or cancelled it).
      const still = entry.inputIds.filter((id) => this.queued(t).includes(id));
      if (still.length && !this.activeRun(t)) this.startDemoRun(t, still);
    }, delay) };
    this.starts.set(t.card.id, entry);
    this.touch(t, { status: "queued" });
  }
  protected supportsPersistenceMode(selection: ThreadCard["engine"]["modelSelection"]) {
    const providers = this.fleetProviders?.local ?? this.world.providers?.entries;
    const entry = providers?.find((p) => p.enabled && p.instanceId === selection.instanceId);
    const model = entry?.probe.models.find((m) => m.slug === selection.model);
    return !!entry && isProviderReadyForSelection(entry) &&
      resolveCatalogFreshness(entry) === "live" && supportsPersistence(model?.capabilities?.optionDescriptors);
  }
  /** A demo run: honest about having no engine. */
  protected startDemoRun(t: FakeThread, inputIds: string[]) {
    // Any run start consumes a pending delayed start of this thread.
    const pending = this.starts.get(t.card.id);
    if (pending) { clearTimeout(pending.timer); this.starts.delete(t.card.id); }
    const runId = `run-${t.lines.length + 1}-${t.card.id}`;
    // Opted-in demo turns stay live until a control arrives, independent of browser speed.
    if (persistenceEnabled(t.card.engine.modelSelection) && this.supportsPersistenceMode(t.card.engine.modelSelection)) {
      const entry = (this.fleetProviders?.local ?? this.world.providers?.entries)?.find(
        (provider) => provider.instanceId === t.card.engine.providerInstanceId,
      );
      if (!entry) throw new Error("Missing demo provider for the active thread");
      const engineRef = t.card.engineRef ?? { driver: entry.driver as import("@goat2/contracts-rs").EngineDriver, id: `demo-${t.card.id}` };
      this.append(t, { type: "run.started", runId, inputIds, generation: 1, engineRef });
      this.append(t, { type: "run.accepted", runId, engineTurnRef: { driver: engineRef.driver, id: runId } });
      this.touch(t, { status: "running", activeRunId: runId, activeRunStartedAt: this.opts.now(), engineRef });
      return;
    }
    this.append(t, { type: "run.started", runId, inputIds, generation: 1, engineRef: null });
    this.touch(t, { status: "running" });
    setTimeout(() => {
      if (this.world.threads[t.card.id] !== t || this.activeRun(t) !== runId) return;
      const at = this.opts.now();
      this.append(t, { type: "item.completed", runId, item: item(t.card.id, runId, `it-${runId}`, at, { type: "assistant_message", messageId: `m-${runId}`, text: "Demo host: no engine is connected here, so nothing ran.", streaming: false }), engineLocator: null });
      this.append(t, { type: "run.finished", runId, outcome: "completed" });
      const oldest = this.queued(t)[0];
      this.touch(t, { status: "idle", latestAnswerExcerpt: "Demo host: no engine is connected here, so nothing ran.", latestRunCompletedAt: at, latestRunOutcome: "completed" });
      if (oldest !== undefined && !this.isQueueHeld(t.card.id)) this.startDemoRun(t, [oldest]);
    }, this.opts.runStepMs);
  }
  protected proactiveSettings(): ProactiveBotSettings {
    return this.settings.proactiveBot ?? DEFAULT_PROACTIVE_BOT_SETTINGS;
  }
  protected proactiveNowMs(): number {
    const parsed = Date.parse(this.opts.now());
    return Number.isFinite(parsed) ? parsed : Date.now();
  }
  protected proactiveMainBotId(): string {
    return this.world.bots.find((b) => b.role === "main")?.botId ?? this.world.bots[0]?.botId ?? "goat";
  }
  protected proactiveDemoThreadId(): string {
    return Object.values(this.world.threads).find((t) => t.card.kind === "user")?.card.id ?? "t-billing";
  }
  protected emitProactiveChanged(): void {
    const status = this.proactiveStore.statusSnapshot(this.proactiveSettings(), this.proactiveNowMs());
    for (const subId of this.cardSubs) {
      this.emit({ type: "proactive_changed", subId, status });
    }
  }
}

import {
  effectiveThreadCwd,
  isWorktreeCardNotReady,
  worktreeNotReadyReason,
} from "./threadCwd.ts";
// Fake host for verification and the public prototype only (?fake=<scene> or no host configured in the
// browser prototype, marked "Demo" in the UI). It speaks the same frames as goat2-host
// (crates/goat2-contracts subscribe.rs) and implements the commands per docs/structure/30_wire.md. It never
// pretends an engine ran: a demo run answers that no engine is connected.
import type { StorageCleanupReport, StorageCleanupRun } from "./wire.ts";
import { fakeWorktreeInventory, fakeRemoveWorktree } from "./fakeWorktreeInventory.ts";
import type { BotWorkRow, ProjectCloneSnapshot, WorktreeInventory, PullRequestSummary, CommandError, DirectoryBrowse } from "@goat2/contracts-rs";
import type { ConnectionState, Transport } from "./transport.ts";
import { ATTACHMENT_UPLOAD_URL_TTL_MS, ATTACHMENT_IMAGE_MAX_BYTES, ATTACHMENT_FILE_MAX_BYTES, REPLAY_MAX_BYTES, isKnownTurnItem, type InheritedHistory, type InheritedHistoryCursor, type InheritedHistorySegment } from "@goat2/contracts-rs";
import type { KeybindingEntry } from "@goat2/contracts-rs";
import type { AgentCursorSnapshot, AttachmentUploadRequest, ChatAttachment, ClientAppearanceSettings, ComputerUsePermissions, EnvironmentThemeRecord, FleetSnapshot, MachineNewThreadOptions, MachineIdentity, MachineRef, ManagedSecretEntry, PhoneInvite, PhoneRow, Project, SshHostEntry, TailnetPeerList, CodeJoinRequest, CodeJoinOutcome, ThreadWorkspace, WorkspaceStrategy } from "@goat2/contracts-rs";
import { installFakeUploadXhr } from "./fakeUploadXhr.ts";
import type { FakeProviders } from "./fakeProviders.ts";
import { FakeTerminals } from "./fakeTerminals.ts";
import { FakeMemory, type MemorySceneKind } from "./fakeMemory.ts";
import { FakeArtifacts } from "./fakeArtifacts.ts";
import { listFakeRefs, type FakeRepo } from "./fakeRefs.ts";
import { searchFakeThreads } from "./fakeSearch.ts";
import { createProject, deleteProject, openProjectFolder, updateProject, type ProjectOutcome } from "./fakeProjects.ts";
import { demoFolderExists, demoListing, demoSearchEntries } from "./fakeWorkspace.ts";
import { composerSkillToWire, DEFAULT_FAKE_COMPOSER_SKILLS, DEFAULT_FAKE_DESKTOP_APPS } from "./composerCatalogRpc.ts";
import { FakeFleetUpdateController, type FleetUpdateCheckResult } from "./fleetUpdateRpc.ts";
import type { ComposerSkillEntry } from "../composer/composerCatalogTypes.ts";
import type { ServerProviderEntry } from "../providers/wire.ts";
import type {
  BotProfile, CheckpointRevertResult, ClientFrame, CommandResult, CommandValue, DesktopAppsListing, DevImportReport, DevImportStatus, GlobalSkillEntry, HostFrame, HostSettings, LogLine, McpSecretSlot, McpServerConfig, ThreadCard, ThreadDeleteReceipt, TurnItem, UsageLedgerAggregate, UsageLedgerBucket, UsageLedgerSnapshot,
} from "./wire.ts";

type FakeCommandFrame = Extract<ClientFrame, { reqId: string; clientRequestId: string }>;
type ArtifactCommandFrame = Extract<FakeCommandFrame, { type: `artifact_${string}` }>;
function isArtifactFrame(frame: FakeCommandFrame): frame is ArtifactCommandFrame {
  return frame.type.startsWith("artifact_");
}
function isClientSettingsFrame(frame: FakeCommandFrame): frame is Extract<FakeCommandFrame, { type: "client_settings_get" | "client_settings_update" }> {
  const type = (frame as { type: string }).type;
  return type === "client_settings_get" || type === "client_settings_update";
}

type Ev = LogLine extends infer L ? (L extends LogLine ? Omit<L, "v" | "seq" | "at"> : never) : never;
type StopAgentTarget = Extract<ClientFrame, { type: "stop_agents" }>["targets"][number];
type StopAgentResult = NonNullable<CommandValue["stopAgents"]>[number];

export interface FakeThread {
  card: ThreadCard;
  lines: LogLine[];
  /** What the engine would read back for an item whose log line omits its output (get_turn_item, P3-R 2b). */
  details?: Record<string, TurnItem>;
  /** Reply-only native subagent activity steps returned by get_turn_item (G25 2C). */
  subagentActivities?: Record<string, import("@goat2/contracts-rs").SubagentActivity>;
  /** Running tool items sent after the replay, as goat2-host resends them (item_started), each with its live output so
   * far and a later chunk (text_append command_output, P3-R live output scene). */
  running?: { item: TurnItem; output: string; later?: string }[];
  /** Files the thread keeps for its frames (the host's asset service), served by create_asset_url as data: URLs. */
  assets?: Record<string, { mime: string; body: string }>;
}
/** Where the fake host says the keybindings file lives (goat2-host: <dataDir>/keybindings.json). */
export const FAKE_KEYBINDINGS_PATH = "~/.goat2/keybindings.json";

export interface FakeWorld {
  forgePullRequests?: {
    cwd?: string;
    host: string;
    repository: string;
    items: PullRequestSummary[];
    issues?: import("@goat2/contracts-rs").IssueDetail[];
    details?: Record<number, import("@goat2/contracts-rs").PullRequestDetail>;
    issueComments?: Record<number, import("@goat2/contracts-rs").IssueCommentPage>;
    baseBranches?: Record<number, string[]>;
    labels?: Record<number, ReadonlyArray<import("@goat2/contracts-rs").PullRequestLabelCandidate>>;
    assignees?: Record<number, import("@goat2/contracts-rs").PullRequestAssigneeCandidate[]>;
    milestones?: Record<number, import("../v1/seam/goat2/forge/forgePrActionsPort.ts").MilestoneCandidates>;
    timelines?: Record<number, import("@goat2/contracts-rs").PullRequestActivity>;
    viewedFiles?: Record<number, import("@goat2/contracts-rs").PullRequestViewedFiles>;
    diffs?: Record<number, import("@goat2/contracts-rs").PullRequestDiffResult>;
    authoredNumbers?: ReadonlyArray<number>;
    reviewingNumbers?: ReadonlyArray<number>;
    error?: CommandError;
  };
  epoch: string;
  workspaceRestoreScene?: boolean;
  cleanupPreview?: { requiresConfirmation: boolean };
  bots: BotProfile[];
  threads: Record<string, FakeThread>;
  /** Provider scenes (fakeProviders.ts); without it the host serves an empty provider list and refuses provider commands. */
  providers?: FakeProviders;
  /** subscribe_projects (P3-T project scripts, demoWorld.ts withProjectScripts): the projects served, deleted ones kept
   * with deletedAt as goat2-host keeps their rows (the feed lists the others); none when absent. The project commands
   * (C5-15, fakeProjects.ts) change it. */
  projects?: Project[];
  /** subscribe_projects and the project commands refused like goat2-host before lane P5-P's projects module
   * (ws/mod.rs and core/commands.rs not_available). */
  projectsRefused?: string;
  /** list_refs: repository folder (absolute) -> its refs. Any other folder answers isRepo: false, as the real host does
   * for a folder outside a repository. */
  refs?: Record<string, FakeRepo>;
  /** Remote list_refs by peer nodeId -> repository folder (absolute) -> its refs (lane N7). */
  remoteRefs?: Record<string, Record<string, FakeRepo>>;
  /** Remote get_machine_new_thread_options by peer nodeId (lane N7). */
  machineOptions?: Record<string, MachineNewThreadOptions>;
  /** Lane RP: browse_directory with `machine` (that machine's folders by partialPath). */
  machineBrowse?: Record<string, Record<string, DirectoryBrowse>>;
  /** W4-3 global skills directory shown by rescan_global_skills in demo/tests. */
  globalSkillsDir?: string;
  /** W4-3 initial global skills served by rescan_global_skills / remove_global_skill. */
  globalSkills?: GlobalSkillEntry[];
  /** Skills of threads on other machines by nodeId: host_status remoteSkills, and rescan_global_skills with
   * `machine` answers that machine's list (H4). */
  remoteSkills?: Record<string, GlobalSkillEntry[]>;
}
export interface FakeOptions {
  /** "never": the socket stays connecting (send-first scenes). */
  connect?: "open" | "never";
  /** Delay before frames are delivered, ms. */
  latency?: number;
  /** Delay between demo run steps, ms. */
  runStepMs?: number;
  /** Delay between an idle send's input.accepted (startsRun) and its run.started, ms: the engine start window the real
   * host has (permit + process start). 0 starts in the same tick. */
  startDelayMs?: number;
  now?: () => string;
  fleetUpdates?: FleetUpdateCheckResult;
  /** Opt into Plan interaction mode in focused tests. Off by default as on goat2-host (owner 2026-12-05): Plan is
   * refused, an explicit default is accepted, and a thread saved in plan mode loads as default. */
  planModeEnabled?: boolean;
}

let cardSeqCounter = 1000;
const encodedBytes = (value: unknown) => new TextEncoder().encode(JSON.stringify(value)).length;

/** The context the host repeats before a partial turn page; completed items never repeat. */
function inheritedContext(lines: readonly LogLine[], before: number, selected: readonly LogLine[]): LogLine[] | null {
  const runs = new Set<string>();
  const inputs = new Set<string>();
  for (const line of selected) {
    if (line.type === "run.started") { runs.add(line.runId); for (const id of line.inputIds) inputs.add(id); }
    else if (line.type === "run.accepted" || line.type === "run.finished" || line.type === "item.completed") runs.add(line.runId);
    else if (line.type === "input.accepted" || line.type === "input.changed") inputs.add(line.inputId);
    else if (line.type === "input.delivered") { runs.add(line.runId); inputs.add(line.inputId); }
  }
  const context: LogLine[] = [];
  let scanned = 0;
  for (const line of [...lines].reverse()) {
    if (line.seq >= before) continue;
    if (++scanned > 8192) return null;
    let needed = line.type === "checkpoint";
    if (line.type === "run.started" && runs.has(line.runId)) { for (const id of line.inputIds) inputs.add(id); needed = true; }
    else if (line.type === "input.delivered" && (runs.has(line.runId) || inputs.has(line.inputId))) { inputs.add(line.inputId); needed = true; }
    else if ((line.type === "input.accepted" || line.type === "input.changed") && inputs.has(line.inputId)) needed = true;
    if (needed) context.push(line);
    if (line.type === "checkpoint") break;
  }
  return context.reverse();
}

/** The fake has the whole log in memory; use the host's checkpoint and byte boundaries for fresh replay. */
function fakeFreshTail(lines: readonly LogLine[], maxTurns: number, maxBytes: number, compact: boolean): LogLine[] {
  const reversed: LogLine[] = [];
  const waiting = new Set<string>();
  let runs = 0;
  let bestLength: number | undefined;
  let bytes = 0;
  let stopped = false;
  for (const entry of [...lines].reverse()) {
    const size = encodedBytes(entry) + 1;
    if (compact) {
      if (reversed.length > 0 && bytes + size > maxBytes) { stopped = true; break; }
      bytes += size;
    } else if (bestLength !== undefined) {
      bytes += size;
      if (bytes > maxBytes) { stopped = true; break; }
    }
    if (entry.type === "run.started") { runs++; for (const id of entry.inputIds) waiting.add(id); }
    else if (entry.type === "input.accepted") waiting.delete(entry.inputId);
    reversed.push(entry);
    if (entry.type === "checkpoint" && runs > 0 && waiting.size === 0) {
      if (!compact && bestLength === undefined) bytes = 0;
      bestLength = reversed.length;
      if (runs >= maxTurns) { stopped = true; break; }
    }
  }
  if (stopped && bestLength !== undefined) reversed.length = bestLength;
  return reversed.reverse();
}
/** Ids of projects the demo host creates (C5-15). */
let projectCounter = 0;
/** goat2-host's refusal while the session's TUI is open (core/actor.rs check_tui_free). */
const TUI_HOLDS = "This session is open in the terminal. Close it or send from there.";
/** Where the demo machine's CLIs live: goat2-host lists a TUI terminal's program by the absolute path it resolved
 * (terminal/service.rs info: hc's [launcher, --terminal-tui, program] shown as program + display args). */
export const FAKE_TUI_PROGRAMS = { codex: "/opt/homebrew/bin/codex", claudeAgent: "/opt/homebrew/bin/claude" } as const;

type AuthResponse = Extract<ClientFrame, { type: "provider_auth_respond" }>["response"];
/** Credentials values and terminal data are secrets: keep the shape, never the values. */
export function redactAuthResponse(r: AuthResponse): AuthResponse {
  if (r.type === "credentials") return { type: "credentials", values: Object.fromEntries(Object.keys(r.values).map((k) => [k, "<redacted>"])) };
  if (r.type === "terminal") return { ...r, data: "<redacted>" };
  return r;
}

/** A client frame as the test log keeps it: secrets replaced, the shape kept. */
export function redactFrame(frame: ClientFrame): ClientFrame {
  if (frame.type === "terminal_input") return { ...frame, data: "<redacted>" };
  if (frame.type === "provider_auth_respond") return { ...frame, response: redactAuthResponse(frame.response) };
  // A secret answer keeps only its kind (save, save_login, save_card, decline, reference).
  if (frame.type === "answer_secret_request") return { ...frame, answer: { type: frame.answer.type } as typeof frame.answer };
  if (frame.type === "set_provider_instance") {
    // Environment values are secrets and config values can be home paths: names only.
    const out = { ...frame };
    if (frame.environment) out.environment = frame.environment.map((e) => ({ ...e, value: e.value === null ? null : "<redacted>" }));
    if (frame.config) out.config = Object.fromEntries(Object.entries(frame.config).map(([k, v]) => [k, v === null ? null : "<redacted>"]));
    return out;
  }
  if (frame.type === "upsert_mcp_server") {
    // MCP env/headers carry write-only secrets: keep keys and kinds only.
    const redactEntries = (entries: Record<string, unknown> | undefined) =>
      Object.fromEntries(Object.entries(entries ?? {}).map(([k]) => [k, { kind: "keep" as const }]));
    const server =
      frame.server.transport === "stdio"
        ? { ...frame.server, env: redactEntries(frame.server.env) }
        : { ...frame.server, headers: redactEntries(frame.server.headers) };
    return { ...frame, server };
  }
  if (frame.type === "create_secret" || frame.type === "rotate_secret") return { ...frame, value: "<redacted>" };
  return frame;
}

export function line(seq: number, at: string, ev: Ev): LogLine {
  return { v: 1, seq, at, ...ev } as LogLine;
}

export function item(threadId: string, runId: string, id: string, at: string, body: Record<string, unknown> & { type: TurnItem["type"] }): TurnItem {
  return {
    id, threadId, runId, providerThreadId: null, providerTurnId: null, nativeItemRef: null, parentItemId: null,
    ordinal: 0, status: "completed", title: null, startedAt: at, completedAt: at, updatedAt: at, ...body,
  } as TurnItem;
}

/**
 * A parent archive's cascade stamp: nanosecond precision, as goat2-host (`SecondsFormat::Nanos`). The clock's stamp is
 * first written with milliseconds, so a stamp without them still differs from a direct archive's.
 */
function cascadeStamp(at: string): string {
  return new Date(at).toISOString().replace(/\.(\d{3})Z$/, ".$1000000Z");
}

export function defaultFakeHostSettings(overrides?: Partial<HostSettings>): HostSettings {
  return {
    goatBotAlerts: "needs_you",
    newWorktreesStartFromOrigin: true,
    textGenerationModelSelection: { instanceId: "codex", model: "gpt-6-luna", options: [{ id: "reasoningEffort", value: "low" }] },
    sourceControlWritingStyle: "repo_conventions",
    githubAccountChoices: {},
    pullRequestWatchPolicySupported: true,
    pullRequestWatchPolicy: { checksFailed: "react", checksPassed: "react", humanRemarks: "react", botRemarks: "ignore", allowedBotLogins: [], conflicts: "react", conflictMaxIdleDays: 3 },
    sourceControlCustomInstructions: "",
    followChangeRequestTemplates: true,
    threadTitleInstructions: "",
    disabledGlobalSkills: [],
    agentToolListing: "core",
    enableAgentThemeWrites: false,
    mcpLazyStartServers: [],
    disabledBuiltInSkills: [],
    mcpServers: {},
    storageCleanup: { worktreeKeepWhen: "uncommitted-changes", worktreeAfterDays: 7, worktreeSettledAfterDays: null, worktreeOnMerge: true, worktreeOnDelete: true, worktreeUnchanged: false, worktreeOnArchive: true, worktreeSnapshotChanges: true, worktreeKeepRecent: 15, worktreeCleanupPreview: true, worktreeSnapshotDays: 30 },
    snoozePresets: [
      { kind: "after", minutes: 60 },
      { kind: "after", minutes: 180 },
      { kind: "at", day: "today", time: "18:00" },
      { kind: "at", day: "tomorrow", time: "09:00" },
      { kind: "at", day: "monday", time: "09:00" },
    ],
    snoozeLimitedThreads: false,
    autoResumeLimitedThreads: false,
    sidebarAutoSettleOnMerge: true,
    sidebarAutoSettleKeepPullRequests: false,
    keepAwakeWhileAgentsWork: true,
    computerUseEnabled: true,
    showAgentCursor: true,
    cursorNameLabel: "minimal",
    cursorWindowBorder: true,
    memoryEnabled: true,
    memorySyncEnabled: false,
    ...overrides,
  };
}

let nextFakeForgeScope = 0;

export class FakeHost implements Transport {
  private reviewedDeployments = new Set<number>();
  private demoIssueCreationTimes = new Map<number, string>();
  // Cursor tokens are opaque in the fake; a stable token is assigned to each complete lineage.
  private lineageTokens = new Map<string, string>();
  private deleteReceipts = new Map<string, { receipt: ThreadDeleteReceipt; snapshot: FakeThread }>();
  private deleteReceiptCounter = 0;
  private inheritedHistory(threadId: string, cursor?: InheritedHistoryCursor, limit = 500, budget = 256 * 1024): InheritedHistory | undefined {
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
  private readonly forgeScopes = new Map<string, string>();
  private restoredWorktrees = new Set<string>();
  private worktreeInventory: WorktreeInventory | null = null;
  private appearance: ClientAppearanceSettings = { themeMode: "system", customThemes: [] };
  private clientSettings: import("../onboarding/welcomeSettings.ts").WelcomeSettings = {};
  private appearanceSyncSupported = true;
  /** Settings > Shortcuts' custom rules as goat2-host keeps them in <dataDir>/keybindings.json (P6-K). */
  private keybindings: KeybindingEntry[] = [];
  /** Whether <dataDir>/keybindings.json exists (any save creates it, even of an empty list). */
  private keybindingsFileExists = false;
  private keybindingsServed = true;

  /** The custom keybindings the fake host holds (tests). */
  getKeybindings(): ReadonlyArray<KeybindingEntry> {
    return this.keybindings;
  }

  /** Tests: the host file as another window left it (`null`: no file yet). */
  setKeybindingsFile(rules: ReadonlyArray<KeybindingEntry> | null): void {
    this.keybindingsFileExists = rules !== null;
    this.keybindings = rules === null ? [] : rules.map((rule) => ({ ...rule }));
  }

  /** Whether host_status advertises keybindings and the frames are answered (an older host: false). */
  setKeybindingsServed(served: boolean): void {
    this.keybindingsServed = served;
    for (const subId of this.hostStatusSubs) this.emitHostStatus(subId);
  }

  /** Read or replace the fake host's persisted client appearance state (tests & demo sync). */
  getAppearance(): ClientAppearanceSettings {
    return this.appearance;
  }

  setAppearance(next: ClientAppearanceSettings): void {
    this.appearance = next;
  }

  /** Tests: an agent or another window changed appearance; the host stores it and pushes it to every window. */
  pushAppearance(next: ClientAppearanceSettings): void {
    this.appearance = next;
    this.emit({ type: "appearance_updated", appearance: next });
  }

  setAppearanceSyncSupported(supported: boolean): void {
    this.appearanceSyncSupported = supported;
    for (const subId of this.hostStatusSubs) this.emitHostStatus(subId);
  }
  private worktreeRemovalAvailable = true;
  enableWorktreeInventoryScene(removalAvailable = true) { this.worktreeInventory = fakeWorktreeInventory(); this.worktreeRemovalAvailable = removalAvailable; }
  /** The worktree-cleanup scenes serve C5-37 storage cleanup with a preview; every other scene refuses it (not_available). */
  private cleanupServed = false;
  private cleanupSubs = new Set<string>();
  /** Lane WC: host_status.storageCleanupBackground, background confirms and storage_cleanup_run frames. Off until
   * serveCleanupRuns(), as on an older host that answers a confirm after its run. */
  private cleanupRunsServed = false;
  private cleanupRunHeld = false;
  private cleanupRun: StorageCleanupRun | null = null;
  private cleanupRunSeq = 0;
  private cleanupReport: StorageCleanupReport | null = null;
  state: ConnectionState = "connecting";
  /** E2E-only injected directory replies; absent entries retain the demo's unavailable response. */
  browseDirectories: Record<string, import("@goat2/contracts-rs").DirectoryBrowse> = {};
  browseErrors: Record<string, NonNullable<CommandResult['error']>> = {};
  /** Tests only: when set, mark_read is refused with this error code. */
  refuseMarkRead: string | null = null;
  private frameCbs = new Set<(f: HostFrame) => void>();
  private stateCbs = new Set<(s: ConnectionState) => void>();
  private cardSubs = new Set<string>();
  private threadSubs = new Map<string, string>(); // subId -> threadId
  private browserOwners = new Map<string, Map<string, { generation: number; owner: string; sequence: number }>>();
  private browserOwnerSequence = 0;
  private browserOwnerEpoch = "fake-owner-epoch";
  private providerSubs = new Map<string, () => void>(); // subId -> stop
  private providerSubEmitters = new Map<string, (list: ServerProviderEntry[]) => void>();
  private lastProviders: ServerProviderEntry[] = [];
  private deletedProviders = new Set<string>();
  private settingsSubs = new Set<string>();
  private projectSubs = new Set<string>();
  private projectCloneSubs = new Set<string>();
  private projectClones: ProjectCloneSnapshot[] = [];
  projectCloneHandler: ((frame: Extract<ClientFrame, { type: "clone_project" }>) => Omit<CommandResult, "reqId">) | null = null;
  cancelProjectCloneHandler: ((frame: Extract<ClientFrame, { type: "cancel_project_clone" }>) => Omit<CommandResult, "reqId">) | null = null;
  setProjectClones(clones: ProjectCloneSnapshot[]) {
    this.projectClones = clones;
    for (const subId of this.projectCloneSubs) this.emit({ type: "project_clones", subId, clones });
  }
  private hostStatusSubs = new Set<string>();
  private fleetSubs = new Set<string>();
  private usageSubs = new Set<string>();
  private previewFrameSubs = new Map<string, { readonly threadId: string; readonly bundleId?: string; readonly target?: string }>();
  private usageLedgerOverride: UsageLedgerSnapshot | null = null;
  private usageRefused: { code: string; message: string } | null = null;
  private computerUseState: { emergencyStopped: boolean; reason: string | null; stoppedAt: number | null } = {
    emergencyStopped: false,
    reason: null,
    stoppedAt: null,
  };
  private settings: HostSettings = defaultFakeHostSettings();
  /** The settings as the host holds them now (tests read them). */
  settingsSnapshot(): HostSettings { return this.settings; }
  /** In-memory secret store for FakeHost external MCP servers (never emitted on settings frames). */
  private mcpSecrets = new Map<string, string>();
  private globalSkillsDir = "/demo/.goat/skills";
  private globalSkills: GlobalSkillEntry[] = [];
  readonly terminals = new FakeTerminals({
    schedule: (run) => this.schedule(run),
    deliver: (frame) => this.deliver(frame),
  });
  // rerun: a state-free command (handoff_take_over) reserves its key for conflict checks but is never replayed.
  private results = new Map<string, { args: string; result: Omit<CommandResult, "reqId">; rerun?: boolean }>();
  private checkpointUndo = new Map<string, { readonly turn: number }>();
  private linkedPullRequests = new Map<string, Array<import("@goat2/contracts-rs").PullRequestSummary>>();
  private terminalOpens = new Map<string, { args: string; result: Omit<CommandResult, "reqId"> }>();
  /** P3-T TUI hand-off: the TUI terminal holding each thread's session (released when it ends or is closed). */
  private tuiTerminals = new Map<string, string>();
  private readonly opts: Required<Omit<FakeOptions, "fleetUpdates">>;
  private readonly fleetUpdates: FakeFleetUpdateController;
  private closed = false;
  private uploadScene = false;
  uploadHttpBase: string | null = null;
  private restoreUploadXhr: (() => void) | null = null;
  private uploadSeq = 0;
  private uploads = new Map<string, { threadId: string | null; draft: boolean; attachment: AttachmentUploadRequest; attachmentId: string; expiresAt: number; bytes?: Uint8Array }>();
  readonly world: FakeWorld;
  /** Every client frame received (tests). */
  readonly received: ClientFrame[] = [];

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
    if (typeof window !== "undefined") (window as unknown as { __goat2FakeHost?: FakeHost }).__goat2FakeHost = this; // e2e reaches the demo host
  }

  /** Turn the fleet feed off as goat2-host does when this machine's device id becomes unusable (e2e/fleet.spec.ts). */
  refuseFleet(reason: string) {
    for (const subId of this.fleetSubs) this.emit({ type: "error", subId, code: "not_available", message: reason });
    this.fleetSubs.clear();
  }

  /** R-D identity alerts as goat2-host raises them (e2e/fleet.spec.ts): a second paired machine and two refused Pen
   * nodes, one claiming that machine's device id (holder) and one with no holder. The demo still answers trust_machine
   * and forget_machine not_available. */
  private fleetAlerts = false;
  /** e2e (G27): demo machines with given load per core and memory share instead of this device's sample. */
  private fleetRows: ReadonlyArray<{ name: string; loadPerCore: number; memoryShare: number }> | null = null;
  showFleetRows(rows: ReadonlyArray<{ name: string; loadPerCore: number; memoryShare: number }>) {
    this.fleetRows = rows;
    for (const subId of this.fleetSubs) this.emit({ type: "fleet", subId, snapshot: this.fleetSnapshot() });
  }
  /** Screen tests and e2e (composer machine picker): serve this exact fleet snapshot from now on. */
  private fleetOverride: FleetSnapshot | null = null;
  showFleetSnapshot(snapshot: FleetSnapshot) {
    this.fleetOverride = snapshot;
    for (const subId of this.fleetSubs) this.emit({ type: "fleet", subId, snapshot });
  }
  /** E2E (usage fleet): each machine's own provider list by node id, as goat2-host relays a remote machine's
   * subscribe_providers; `local` replaces this host's own list. Serves host_status.remoteSettings so the client opens
   * per-machine provider feeds. Off until serveFleetProviders(). */
  private fleetProviders: { readonly local: ServerProviderEntry[] | null; readonly byNode: Readonly<Record<string, ServerProviderEntry[]>> } | null = null;
  serveFleetProviders(byNode: Readonly<Record<string, ServerProviderEntry[]>>, local: ServerProviderEntry[] | null = null) {
    this.fleetProviders = { local, byNode: { ...byNode } };
    if (local !== null) {
      for (const [subId, emitList] of this.providerSubEmitters) {
        this.providerSubs.get(subId)?.();
        this.providerSubs.delete(subId);
        emitList(local);
      }
    }
    for (const subId of this.hostStatusSubs) this.emitHostStatus(subId);
  }

  /** R-D phones as goat2-host serves them (e2e/fleet.spec.ts): host_status.phones, the list, one live invite, waiting
   * pairings. Off until servePhones(), as on a host without Pen. */
  private phonesServed = false;
  /** Whether this machine has a relay a phone may dial (signed in). Without one a phone reaches it only over Pen's
   * direct listener, so with connections on this network off create_phone_invite is refused (phones.rs NoPath). */
  private phoneRelay = true;
  /** create_phone_invite calls the host took (tests read them). */
  phoneInviteCalls = 0;
  private phoneSubs = new Set<string>();
  private phoneList: PhoneRow[] = [];
  private phoneInvite: PhoneInvite | null = null;
  private phonePairings = new Map<string, { inviteId: string; name: string; platform: string; code: string; expiresAt: string }>();
  private phoneSeq = 0;
  private phoneId(prefix: string) { return (prefix + "a".repeat(26)).slice(0, 25) + "abcdefghijklmnopqrstuvwxyz234567"[++this.phoneSeq % 32]; }
  /** goat2_p7_host_events S5/S2 as goat2-host serves them with GOAT2_BOT_WATCHDOG: host_status.botWorkLedger and
   * botStallAlerts (unless advertise is false: rows from a host that does not say it keeps the ledger), then the bot's
   * rows on the cards subscription (bot_work_changed). */
  private botWatchdog = false;
  private botWorkRows = new Map<string, BotWorkRow[]>();
  /** work_stall_wait commands the host took (tests read them). */
  readonly stallWaits: Array<{ threadId: string; runId: string; lastActivityAt: string }> = [];
  /** work_stall_stop commands the host took (S2b), and whether host_status.botStallStop is advertised with the watchdog. */
  readonly stallStops: Array<{ threadId: string; runId: string; lastActivityAt: string }> = [];
  botStallStopServed = true;
  serveBotWork(botId: string, rows: ReadonlyArray<BotWorkRow>, advertise = true) {
    this.botWorkRows.set(botId, [...rows]);
    if (advertise && !this.botWatchdog) {
      this.botWatchdog = true;
      for (const subId of this.hostStatusSubs) this.emitHostStatus(subId);
    }
    for (const sub of this.cardSubs) this.emit({ type: "bot_work_changed", subId: sub, botId, rows: [...rows] });
  }
  /** S2: the watchdog's notice on the bot's own thread about a worker quiet since lastActivityAt (user.notified notice,
   * source watchdog, stall), as goat2-host writes it. */
  notifyStall(botId: string, workerThreadId: string, lastActivityAt: string): string {
    const bot = this.world.bots.find((b) => b.botId === botId);
    const t = bot ? this.world.threads[bot.sessionThreadId] : undefined;
    const w = this.world.threads[workerThreadId];
    if (!t || !w) throw new Error("no such bot or worker");
    if (!w.card.activeRunId) this.touch(w, { activeRunId: "r-stalled" });
    const runId = w.card.activeRunId ?? "r-stalled";
    this.append(t, { type: "user.notified", runId: null, kind: "notice", source: "watchdog",
      text: '"' + w.card.title + '" has made no progress for 20 minutes. It may be stuck: stop it, or keep waiting.',
      stall: { threadId: workerThreadId, runId, lastActivityAt } });
    this.touch(t, {});
    return runId;
  }
  /** A worker starts a new run (its stall notice is about the old one). */
  private runSeq = 0;
  startNewRun(workerThreadId: string): string {
    const w = this.world.threads[workerThreadId];
    if (!w) throw new Error("no such worker");
    const runId = "r-next-" + ++this.runSeq;
    this.touch(w, { status: "running", activeRunId: runId });
    return runId;
  }
  servePhones(opts: { readonly relay?: boolean } = {}) {
    this.phonesServed = true;
    this.phoneRelay = opts.relay !== false;
    for (const subId of this.hostStatusSubs) this.emitHostStatus(subId);
  }
  /** A phone scanned the live QR: it waits for the person with its code. */
  scanPhoneInvite(name: string, platform: string, code: string) {
    if (this.phoneInvite === null) throw new Error("no live invite");
    const pairingId = this.phoneId("pair");
    const pairing = { inviteId: this.phoneInvite.inviteId, name, platform, code, expiresAt: this.phoneInvite.expiresAt };
    this.phonePairings.set(pairingId, pairing);
    for (const subId of this.phoneSubs) this.emit({ type: "phone_pairing", subId, pairingId, ...pairing });
  }
  /** e2e: replace the served projects and push them to open subscribe_projects feeds, as goat2-host does on a change. */
  replaceProjects(projects: NonNullable<FakeWorld["projects"]>) {
    this.world.projects = projects;
    for (const subId of this.projectSubs) this.emit({ type: "projects", subId, projects: this.liveProjects() });
  }
  private emitPhones() { for (const subId of this.phoneSubs) this.emit({ type: "phones", subId, phones: [...this.phoneList].sort((a, b) => a.id.localeCompare(b.id)) }); }
  private endPairing(pairingId: string, outcome: "accepted" | "declined" | "expired") {
    this.phonePairings.delete(pairingId);
    for (const subId of this.phoneSubs) this.emit({ type: "phone_pairing_ended", subId, pairingId, outcome });
  }
  private diskUsageSceneLevel: "ok" | "elevated" | "critical" | null = null;
  private memory: FakeMemory | null = null;
  enableMemoryScene(kind: MemorySceneKind = "memory"): FakeMemory {
    this.memory = new FakeMemory(kind, { emit: (f) => this.emit(f), now: this.opts.now });
    const status = this.memory.getStatus();
    this.settings = {
      ...this.settings,
      memoryEnabled: status.enabled,
      memorySyncEnabled: status.syncEnabled,
    };
    return this.memory;
  }
  enableDiskUsageScene() { this.setDiskUsageSceneLevel("elevated"); }
  /** GOAT Artifacts P1-D (scene "artifacts"): host_status.artifacts and remoteArtifacts, the artifact frames and feed
   * answered from fakeArtifacts.ts. Off until enabled, as on a host without the store. */
  private artifacts: FakeArtifacts | null = null;
  /** E2E (ART-UX): the demo artifact store, to make a machine answer late or not at all. */
  get artifactsStore(): FakeArtifacts | null { return this.artifacts; }
  enableArtifacts(): FakeArtifacts {
    this.artifacts = new FakeArtifacts((frame) => this.emit(frame), () => Date.parse(this.opts.now()));
    for (const subId of this.hostStatusSubs) this.emitHostStatus(subId);
    return this.artifacts;
  }
  setDiskUsageSceneLevel(level: "ok" | "elevated" | "critical") {
    this.diskUsageSceneLevel = level;
    for (const subId of this.hostStatusSubs) this.emitHostStatus(subId);
  }
  private emitHostStatus(subId: string) {
    const since = this.opts.now();
    this.emit({ type: "host_status", subId,
      pressure: { level: "ok", since, reasons: [], loadPerCore: null, eventLoopDelayMs: null },
      disk: this.diskUsageSceneLevel !== null ? { level: this.diskUsageSceneLevel, since, availableBytes: 20_000_000_000, totalBytes: 100_000_000_000 } : { level: "ok", since, availableBytes: 0, totalBytes: 0 },
      admission: { running: 0, waiting: 0, waitingThreadIds: [], maxRuns: null },
      botChatTabs: true,
      ...(this.world.forgePullRequests
        ? {
            forge: true,
            ...(this.world.forgePullRequests.timelines || this.world.forgePullRequests.labels || this.world.forgePullRequests.assignees || this.world.forgePullRequests.viewedFiles || this.world.forgePullRequests.diffs || this.world.forgePullRequests.milestones || this.world.forgePullRequests.issues || this.world.forgePullRequests.issueComments
              ? {
                  pullRequestMethods: [
                    "pull_request_capabilities", "pull_request_workflow_runs", "pull_request_deployments", "pull_request_run_action",
                    ...(this.world.forgePullRequests.issues ? ["issue_get", "issue_write"] : []),
                    ...(this.world.forgePullRequests.timelines ? ["pull_request_timeline", "pull_request_update_comment"] : []),
                    ...(this.world.forgePullRequests.viewedFiles ? ["pull_request_viewed_files", "pull_request_set_file_viewed"] : []),
                    ...(this.world.forgePullRequests.viewedFiles || this.world.forgePullRequests.diffs ? ["pull_request_diff"] : []),
                    ...(this.world.forgePullRequests.viewedFiles ? ["pull_request_update", "pull_request_base_candidates"] : []),
                    ...(this.world.forgePullRequests.labels ? ["pull_request_label_candidates"] : []),
                    ...(this.world.forgePullRequests.assignees ? ["pull_request_assignee_candidates", "pull_request_set_assignees"] : []),
                    "pull_request_list_filters",
                    ...(this.world.forgePullRequests.issueComments ? ["issue_comments"] : []),
                    ...(this.world.forgePullRequests.issues ? ["issue_search"] : []),
                    ...(this.world.forgePullRequests.milestones ? ["pull_request_milestone_candidates", "pull_request_set_milestone"] : []),
                  ],
                }
              : {}),
          }
        : {}),
      ...(this.world.remoteSkills ? { remoteSkills: true } : {}),
      ...(this.cleanupRunsServed ? { storageCleanupBackground: true } : {}),
      ...(this.phonesServed ? { phones: { max: 8 } } : {}),
      ...(this.machineIdentity !== null ? { machineIdentity: true } : {}),
      ...(this.sshScene !== null ? { sshConnect: true } : {}),
      ...(this.tailnetPeers !== null ? { tailnetPeers: true } : {}),
      ...(this.codeJoinScene !== null ? { codeJoin: true } : {}),
      ...(this.codeJoinScene !== null && this.codeJoinScene.waiting.length > 0 ? { codeJoins: this.codeJoinScene.waiting.map((r) => ({ ...r })) } : {}),
      ...(this.botWatchdog ? { botWorkLedger: true, botStallAlerts: true, ...(this.botStallStopServed ? { botStallStop: true } : {}) } : {}),
      ...(this.keepAwakeSupported ? { keepAwakeWhileAgentsWork: true } : {}),
      ...(this.computerUsePermissionsFixture !== null ? { computerUsePermissions: true } : {}),
      ...(this.keybindingsServed ? { keybindings: true } : {}),
      ...(this.computerUseAppsByThread !== null ? { computerUseApps: true } : {}),
      ...(this.desktopAppsListing !== null ? { desktopApps: true } : {}),
      ...(this.appearanceSyncSupported ? { appearanceSync: true } : {}),
      ...(this.managedSecrets !== null ? { secrets: true } : {}),
      ...(this.devImportStatus !== null ? { devImport: this.devImportStatus } : {}),
      ...(this.lanScene !== null ? { lanConnections: this.lanStatus() } : {}),
      ...(this.fleetProviders !== null ? { remoteSettings: true } : {}),
      ...(this.artifacts !== null ? { artifacts: true, remoteArtifacts: true } : {}),
      remoteThreadContext: true } as HostFrame);
  }
  /** Connections on this network as goat2-host reports them (host_status.lanConnections, docs/design/pen-lan-off.md):
   * the person's setting from update_settings, Add a machine leases from lan_lease, Windows relay only, and the
   * relayless reason while the setting is on. Off until serveLanConnections(). */
  private lanScene: { readonly relayOnly: boolean; readonly relayless: boolean; readonly bindError: string | null; holdListener: boolean; readonly leases: Set<string> } | null = null;
  readonly lanLeaseCalls: Array<{ readonly leaseId: string; readonly release: boolean }> = [];
  /** bindError: Pen's listener fails to open (a taken port) whenever the switch wants it on. holdListener: Pen has not
   * applied the switch yet (direct stays "off") until openLanListener(). */
  serveLanConnections(opts: { readonly relayOnly?: boolean; readonly relayless?: boolean; readonly setting?: boolean; readonly bindError?: string; readonly holdListener?: boolean } = {}) {
    this.lanScene = { relayOnly: opts.relayOnly === true, relayless: opts.relayless === true, bindError: opts.bindError ?? null, holdListener: opts.holdListener === true, leases: new Set() };
    if (opts.setting !== undefined) this.settings = { ...this.settings, lanConnections: opts.setting };
    for (const subId of this.hostStatusSubs) this.emitHostStatus(subId);
  }
  /** Pen applies the switch (direct.set answered): its listener follows the setting and leases from now on. */
  openLanListener() {
    if (this.lanScene === null) return;
    this.lanScene.holdListener = false;
    for (const subId of this.hostStatusSubs) this.emitHostStatus(subId);
  }
  private lanStatus() {
    const scene = this.lanScene!;
    const setting = scene.relayOnly ? false : this.settings.lanConnections;
    const leased = !scene.relayOnly && scene.leases.size > 0;
    const wanted = !scene.relayOnly && (leased || setting !== false) && !scene.holdListener;
    return {
      enabled: !scene.relayOnly && (leased || (setting ?? true)),
      ...(setting !== undefined ? { setting } : {}),
      ...(leased ? { leased: true } : {}),
      ...(setting === true && scene.relayless ? { reason: "relayless" } : {}),
      ...(scene.relayOnly ? { relayOnly: true } : {}),
      direct: wanted ? (scene.bindError !== null ? "failed" : "192.0.2.10:47021") : "off",
      ...(wanted && scene.bindError !== null ? { directError: scene.bindError } : {}),
    };
  }
  private devImportStatus: DevImportStatus | null = null;
  private devImportReport: DevImportReport | null = null;
  enableDevImportScene(status: DevImportStatus, report?: DevImportReport) {
    this.devImportStatus = { ...status };
    this.devImportReport = report ? { ...report } : null;
    for (const subId of this.hostStatusSubs) this.emitHostStatus(subId);
  }
  private managedSecrets: ManagedSecretEntry[] | null = null;
  private managedSecretSeq = 0;
  enableSecretsScene(entries: readonly ManagedSecretEntry[] = []) {
    this.managedSecrets = entries.map((e) => ({ ...e }));
    for (const subId of this.hostStatusSubs) this.emitHostStatus(subId);
  }
  disableSecretsScene() {
    this.managedSecrets = null;
    for (const subId of this.hostStatusSubs) this.emitHostStatus(subId);
  }
  private keepAwakeSupported = false;
  setKeepAwakeSupported(supported: boolean) {
    this.keepAwakeSupported = supported;
    for (const subId of this.hostStatusSubs) this.emitHostStatus(subId);
  }
  private computerUsePermissionsFixture: ComputerUsePermissions | null = null;
  enableComputerUsePermissionsScene(permissions: ComputerUsePermissions) {
    this.computerUsePermissionsFixture = permissions;
    if (permissions.enabled !== undefined && this.settings.computerUseEnabled !== permissions.enabled) {
      this.settings = { ...this.settings, computerUseEnabled: permissions.enabled };
      for (const subId of this.settingsSubs) this.emit({ type: "settings", subId, settings: this.settings, externalMcpInjectionEnabled: false });
    }
    for (const subId of this.hostStatusSubs) this.emitHostStatus(subId);
  }
  /** Merges additive CUA helper fields (`helperSource`, `helperPath`, `showInFinderPath`, `needsRestart`, `diagnosticReason`, `enabled`) into the active fixture. */
  updateComputerUsePermissionsScene(patch: Partial<ComputerUsePermissions>) {
    const base: ComputerUsePermissions = this.computerUsePermissionsFixture ?? {
      platform: "macos",
      state: "ready",
      accessibility: "granted",
      screenRecording: "granted",
      nextStep: null,
      panes: {
        accessibility: {
          url: "x-apple.systempreferences:com.apple.preference.security?Privacy_Accessibility",
          name: "Accessibility",
        },
        screenRecording: {
          url: "x-apple.systempreferences:com.apple.preference.security?Privacy_ScreenCapture",
          name: "Screen Recording",
        },
      },
      checkedAt: Date.now(),
      enabled: this.settings.computerUseEnabled ?? true,
    };
    this.enableComputerUsePermissionsScene({ ...base, ...patch });
  }
  setComputerUseEnabled(enabled: boolean) {
    this.settings = { ...this.settings, computerUseEnabled: enabled };
    if (this.computerUsePermissionsFixture !== null) {
      this.computerUsePermissionsFixture = { ...this.computerUsePermissionsFixture, enabled };
    }
    for (const subId of this.settingsSubs) this.emit({ type: "settings", subId, settings: this.settings, externalMcpInjectionEnabled: false });
  }
  disableComputerUsePermissionsScene() {
    this.computerUsePermissionsFixture = null;
    for (const subId of this.hostStatusSubs) this.emitHostStatus(subId);
  }
  private computerUseAppsByThread: Map<string, string[]> | null = null;
  private desktopAppsListing: DesktopAppsListing | null = null;
  enableDesktopAppsScene(listing: DesktopAppsListing) {
    this.desktopAppsListing = listing;
    for (const subId of this.hostStatusSubs) this.emitHostStatus(subId);
  }
  disableDesktopAppsScene() {
    this.desktopAppsListing = null;
    for (const subId of this.hostStatusSubs) this.emitHostStatus(subId);
  }
  enableComputerUseAppsScene(byThread: Readonly<Record<string, readonly string[]>> = {}) {
    this.computerUseAppsByThread = new Map(
      Object.entries(byThread).map(([threadId, apps]) => [threadId, [...new Set(apps)].sort()]),
    );
    for (const subId of this.hostStatusSubs) this.emitHostStatus(subId);
  }
  disableComputerUseAppsScene() {
    this.computerUseAppsByThread = null;
    for (const subId of this.hostStatusSubs) this.emitHostStatus(subId);
  }
  /** G37 multi-root skills (workspace, user-global roots, built-ins) that `rescan_global_skills` lists next to
   * `<dataDir>/skills`; null serves a host before multi-root listing (goat skills only). */
  private composerSkillRoots: GlobalSkillEntry[] | null = null;
  setComposerSkills(skills: ReadonlyArray<ComposerSkillEntry> | null) {
    this.composerSkillRoots = skills === null ? null : skills.map(composerSkillToWire);
  }
  enableComposerCatalogScene(
    skills: ReadonlyArray<ComposerSkillEntry> = DEFAULT_FAKE_COMPOSER_SKILLS,
    listing: DesktopAppsListing = DEFAULT_FAKE_DESKTOP_APPS,
  ) {
    this.setComposerSkills(skills);
    this.enableDesktopAppsScene(listing);
  }
  raiseIdentityAlerts() {
    this.fleetAlerts = true;
    for (const subId of this.fleetSubs) this.emit({ type: "fleet", subId, snapshot: this.fleetSnapshot() });
  }

  /** Part 10 (PRD part10 index.md done conditions 2-3): this machine's names and Tailscale state as goat2-host answers
   * identity_read, advertised with host_status.machineIdentity. Off until serveMachineIdentity(), as on a host without
   * Pen. setTailscale() changes what the next identity_read says, as the host reads Tailscale again on every call. */
  private machineIdentity: MachineIdentity | null = null;
  serveMachineIdentity(identity: MachineIdentity) {
    this.machineIdentity = { ...identity };
    for (const subId of this.hostStatusSubs) this.emitHostStatus(subId);
  }
  setTailscale(tailscale: MachineIdentity["tailscale"]) {
    if (this.machineIdentity !== null) this.machineIdentity = { ...this.machineIdentity, tailscale };
  }

  /** This tailnet's machines not in this fleet yet, as goat2-host answers tailnet_peers_list (host_status.tailnetPeers).
   * Off until serveTailnetPeers(); the host reads Tailscale again on every call, so a later serveTailnetPeers() is
   * what the next list says. */
  private tailnetPeers: TailnetPeerList | null = null;
  serveTailnetPeers(list: TailnetPeerList) {
    const first = this.tailnetPeers === null;
    this.tailnetPeers = { tailscale: list.tailscale, peers: list.peers.map((peer) => ({ ...peer })) };
    if (first) for (const subId of this.hostStatusSubs) this.emitHostStatus(subId);
  }

  /** Joining with a six-digit code as goat2-host answers it (host_status.codeJoin, Pen v1.10): code_join_start answers
   * `code`, code_join_finish with confirm ends with `outcome` (joined makes machineIdentity.machines 2), without
   * confirm with cancelled; `waiting` is what host_status.codeJoins lists, and code_join_answer takes a request out.
   * Every code join command lands in codeJoinCalls. Off until serveCodeJoin(). */
  private codeJoinScene: { code: string; nodeId: string; outcome: CodeJoinOutcome; waiting: CodeJoinRequest[] } | null = null;
  readonly codeJoinCalls: Array<Record<string, unknown>> = [];
  serveCodeJoin(scene: { code: string; nodeId: string; outcome: CodeJoinOutcome; waiting?: CodeJoinRequest[] }) {
    this.codeJoinScene = { ...scene, waiting: (scene.waiting ?? []).map((r) => ({ ...r })) };
    for (const subId of this.hostStatusSubs) this.emitHostStatus(subId);
  }
  setCodeJoinWaiting(waiting: CodeJoinRequest[]) {
    if (this.codeJoinScene === null) return;
    this.codeJoinScene = { ...this.codeJoinScene, waiting: waiting.map((r) => ({ ...r })) };
    for (const subId of this.hostStatusSubs) this.emitHostStatus(subId);
  }

  /** Add a machine over SSH as goat2-host answers it (host_status.sshConnect): the hosts it lists, a host key to review
   * first, then the machine joins the fleet and the fleet feed shows it. Off until serveSshConnect(). */
  private sshScene: { hosts: SshHostEntry[]; joins: Record<string, MachineRef>; trusted: Set<string> } | null = null;
  private joinedMachines: MachineRef[] = [];
  serveSshConnect(hosts: ReadonlyArray<SshHostEntry>, joins: Readonly<Record<string, MachineRef>>) {
    this.sshScene = { hosts: [...hosts], joins: { ...joins }, trusted: new Set() };
    for (const subId of this.hostStatusSubs) this.emitHostStatus(subId);
  }
  private sshConnect(frame: Extract<ClientFrame, { type: "ssh_connect" }>): Omit<CommandResult, "reqId"> {
    const scene = this.sshScene;
    if (scene === null) return this.fail("not_available", "Add a machine over SSH needs a real host.");
    const machine = scene.joins[frame.target];
    const alias = `goat2-${frame.target}`;
    if (machine === undefined) {
      return this.ok({ sshConnect: { target: frame.target, alias, outcome: "failed", step: "reachability", failure: "unreachable", message: `GOAT could not reach ${frame.target}.` } });
    }
    const token = `trust-${frame.target}`.padEnd(32, "0");
    if (!scene.trusted.has(frame.target) && frame.trustToken !== token) {
      return this.ok({ sshConnect: { target: frame.target, alias, outcome: "needs_trust", step: "host_key", hostKey: { fingerprint: "SHA256:demoDemoDemoDemoDemoDemoDemoDemoDemoDemoDem", algorithm: "ssh-ed25519" }, trustToken: token } });
    }
    scene.trusted.add(frame.target);
    if (!this.joinedMachines.some((m) => m.nodeId === machine.nodeId)) {
      this.joinedMachines.push(machine);
      if (this.machineIdentity !== null) this.machineIdentity = { ...this.machineIdentity, machines: this.machineIdentity.machines + 1 };
      for (const subId of this.fleetSubs) this.emit({ type: "fleet", subId, snapshot: this.fleetSnapshot() });
    }
    return this.ok({ sshConnect: { target: frame.target, alias, outcome: "connected", step: "done", machine } });
  }
  private fleetSnapshot(): FleetSnapshot {
    if (this.fleetOverride !== null) return this.fleetOverride;
    // This device as goat2-host serves it (lane R-E): online, its version, one HostSample.
    const since = this.opts.now();
    const local = { status: { machine: { nodeId: "demo-local", name: "This device" }, state: "online" as const, version: "0.0.0+demo" },
      sample: { cpuPercent: 23, memoryUsedBytes: 9 * 2 ** 30, memoryTotalBytes: 16 * 2 ** 30, loadPerCore: 0.31,
        disk: { level: "ok" as const, since, availableBytes: 412 * 2 ** 30, totalBytes: 994 * 2 ** 30 }, maxThreads: null, heavySlots: 0,
        pressure: { level: "ok" as const, since, reasons: [], loadPerCore: 0.31, eventLoopDelayMs: null },
        admission: { running: 2, waiting: 0, waitingThreadIds: [], maxRuns: null } } };
    if (this.fleetRows !== null) {
      const total = 16 * 2 ** 30, disk = 1000 * 2 ** 30;
      return { machines: this.fleetRows.map((row, i) => ({
        status: { machine: { nodeId: i === 0 ? "demo-local" : `demo-row-${i}`, name: row.name }, state: "online" as const, version: "0.0.0+demo" },
        sample: { ...local.sample, loadPerCore: row.loadPerCore, memoryUsedBytes: Math.round(total * row.memoryShare), memoryTotalBytes: total,
          disk: { ...local.sample.disk, availableBytes: Math.round(disk * (1 - row.memoryShare)), totalBytes: disk },
          pressure: { ...local.sample.pressure, loadPerCore: row.loadPerCore } },
      })) };
    }
    if (!this.fleetAlerts) {
      const joined = this.joinedMachines.map((machine) => ({ status: { machine, state: "online" as const, path: "direct" as const, version: "0.0.0+demo" }, sample: local.sample }));
      return { machines: [local, ...joined] };
    }
    const mini = { nodeId: "5d1c2a64-3f0e-4c8e-9a52-1b2c3d4e5f60", name: "Mac mini" };
    const unknown = (penNodeId: string) => ({ nodeId: penNodeId, name: "Unknown machine" });
    return {
      machines: [local, { status: { machine: mini, state: "offline", version: "0.0.0+demo" } }],
      alerts: [
        { kind: "identity", tone: "destructive", machine: unknown("aaaaaaaaaaaaaaaaaaaaaaaaaa"), key: "aaaaaaaaaaaaaaaaaaaaaaaaaa:identity",
          label: "Unknown machine", detail: "Refused: this Pen node named a different device id before" },
        { kind: "identity", tone: "destructive", machine: unknown("bbbbbbbbbbbbbbbbbbbbbbbbbb"), key: "bbbbbbbbbbbbbbbbbbbbbbbbbb:identity",
          label: "Unknown machine", detail: "Refused: the device id it named is bound to another Pen node", holder: mini },
      ],
    };
  }

  // ------------------------------------------------------------ Transport
  onFrame(cb: (f: HostFrame) => void) { this.frameCbs.add(cb); return () => { this.frameCbs.delete(cb); }; }
  onState(cb: (s: ConnectionState) => void) { this.stateCbs.add(cb); return () => { this.stateCbs.delete(cb); }; }
  close() { this.closed = true; this.restoreUploadXhr?.(); this.restoreUploadXhr = null; this.drop(); }

  /** Install only for the composer-attachments scene. */
  enableComposerAttachments() {
    this.uploadScene = true;
    if (typeof window !== "undefined") this.uploadHttpBase = window.location.origin;
    if (typeof window !== "undefined" && !this.restoreUploadXhr) this.restoreUploadXhr = installFakeUploadXhr((token, bytes) => this.uploadBytes(token, bytes));
  }

  private uploadBytes(token: string, bytes: Uint8Array): { status: number; attachment?: ChatAttachment } {
    const upload = this.uploads.get(token);
    if (!upload || Date.parse(this.opts.now()) >= upload.expiresAt) return { status: 404 };
    const limit = upload.attachment.type === "image" ? ATTACHMENT_IMAGE_MAX_BYTES : ATTACHMENT_FILE_MAX_BYTES;
    if (bytes.length > limit) return { status: 413 };
    if (bytes.length !== upload.attachment.sizeBytes) return { status: 400 };
    if (upload.bytes && (upload.bytes.length !== bytes.length || upload.bytes.some((byte, i) => byte !== bytes[i]))) return { status: 409 };
    if (upload.threadId !== null && !this.world.threads[upload.threadId]) return { status: 404 };
    upload.bytes = bytes.slice();
    if (upload.threadId !== null) this.storeUploadAsset(upload.threadId, upload);
    return { status: 200, attachment: { ...upload.attachment, id: upload.attachmentId } };
  }
  private storeUploadAsset(threadId: string, upload: { attachment: AttachmentUploadRequest; attachmentId: string; bytes?: Uint8Array }) {
    const thread = this.world.threads[threadId];
    if (!thread || !upload.bytes) return;
    const chunks: string[] = [];
    for (let offset = 0; offset < upload.bytes.length; offset += 16384) chunks.push(String.fromCharCode(...upload.bytes.subarray(offset, offset + 16384)));
    (thread.assets ??= {})[upload.attachmentId] = { mime: upload.attachment.mimeType, body: "data:" + upload.attachment.mimeType + ";base64," + btoa(chunks.join("")) };
  }
  /** C5-36: every named attachment must be a finished upload of this thread or an unbound draft upload, which the
   * input binds to the thread as it is accepted; anything else refuses the whole input (and binds nothing). */
  private bindUploads(threadId: string, attachments: ReadonlyArray<{ id: string }> | undefined): Omit<CommandResult, "reqId"> | null {
    if (!this.uploadScene || !attachments?.length) return null;
    const uploads = attachments.map((attachment) => [...this.uploads.values()].find((upload) => upload.attachmentId === attachment.id));
    // As goat2-host (assets/uploads.rs resolve_for_send, core/commands.rs:611-619): another thread's own upload is not an
    // upload of this thread (attachment_not_uploaded); a draft another thread's input bound is refused (invalid_request).
    if (uploads.some((upload) => upload && !upload.draft && upload.threadId !== threadId)) return this.unavailable("attachment_not_uploaded", "not_found", "Attachment has not been uploaded.");
    if (uploads.some((upload) => upload && upload.draft && upload.threadId !== null && upload.threadId !== threadId)) return this.fail("invalid_request", "An attachment belongs to another thread.");
    if (uploads.some((upload) => !upload?.bytes)) return this.unavailable("attachment_not_uploaded", "not_found", "Attachment has not been uploaded.");
    for (const upload of uploads) {
      if (upload && upload.threadId === null) { upload.threadId = threadId; this.storeUploadAsset(threadId, upload); }
    }
    return null;
  }
  /** Tests/E2E: inject or update the CLI usage ledger snapshot pushed to subscribe_usage / query_usage. */
  setUsageLedger(snapshot: UsageLedgerSnapshot | null) {
    this.usageRefused = null;
    this.usageLedgerOverride = snapshot;
    if (snapshot !== null) {
      for (const subId of this.usageSubs) {
        this.emit({ type: "usage", subId, snapshot });
      }
    }
  }
  /** Tests: simulate an older host or disabled usage ledger returning an error. */
  refuseUsageLedger(code = "not_available", message = "Usage ledger is not available on this host.") {
    this.usageRefused = { code, message };
    for (const subId of this.usageSubs) {
      this.emit({ type: "error", subId, code, message });
    }
    this.usageSubs.clear();
  }
  private getUsageLedgerSnapshot(): UsageLedgerSnapshot {
    if (this.usageLedgerOverride !== null) return this.usageLedgerOverride;
    return this.buildDemoUsageLedgerSnapshot();
  }
  /**
   * The demo history's GOAT-run Codex session: the Usage page joins a CLI session to a GOAT thread only through the
   * thread's engineRef (goat2_ts_p6_usage_reconcile U2), so the linked demo thread names that session, as a real host
   * does once the engine starts one. Sets it once, without moving the thread in the list.
   */
  private demoLinkedEngineSession(): string {
    const t = this.world.threads["t-reviewer"] ?? Object.values(this.world.threads)[0];
    if (!t) return "cli-codex-demo-1";
    if (t.card.engineRef?.driver === "codex") return t.card.engineRef.id;
    const id = `019ae0d1-demo-codex-${t.card.id}`;
    t.card = { ...t.card, engineRef: { driver: "codex", id }, cardSeq: ++cardSeqCounter };
    for (const sub of this.cardSubs) this.emit({ type: "card_changed", subId: sub, card: t.card });
    return id;
  }
  private buildDemoUsageLedgerSnapshot(): UsageLedgerSnapshot {
    const nowIso = this.opts.now();
    const nowMs = Number.isFinite(Date.parse(nowIso)) ? Date.parse(nowIso) : Date.now();
    const dayStr = (offsetDays: number) => new Date(nowMs - offsetDays * 86_400_000).toISOString().slice(0, 10);
    const makeAgg = (
      eventCount: number,
      inputTokens: number,
      cacheReadTokens: number,
      cacheWriteTokens: number,
      outputTokens: number,
      reasoningTokens: number,
      estimatedCostUsd: number,
      reportedCostUsd?: number,
    ): UsageLedgerAggregate => {
      const totalTokens = inputTokens + cacheReadTokens + cacheWriteTokens + outputTokens + reasoningTokens;
      const denom = inputTokens + cacheReadTokens + cacheWriteTokens;
      const effectiveCostUsd = reportedCostUsd ?? estimatedCostUsd;
      return {
        eventCount,
        inputTokens,
        cacheReadTokens,
        cacheWriteTokens,
        outputTokens,
        reasoningTokens,
        totalTokens,
        cacheHitRate: denom > 0 ? cacheReadTokens / denom : 0,
        estimatedCostUsd,
        ...(reportedCostUsd !== undefined ? { reportedCostUsd } : {}),
        effectiveCostUsd,
        pricedEventCount: eventCount,
        unpricedEventCount: 0,
      };
    };
    const sumAgg = (items: ReadonlyArray<UsageLedgerAggregate>): UsageLedgerAggregate => {
      let eventCount = 0, inputTokens = 0, cacheReadTokens = 0, cacheWriteTokens = 0, outputTokens = 0, reasoningTokens = 0, estimatedCostUsd = 0, effectiveCostUsd = 0;
      let reportedSum = 0;
      let hasReported = false;
      for (const a of items) {
        eventCount += a.eventCount;
        inputTokens += a.inputTokens;
        cacheReadTokens += a.cacheReadTokens;
        cacheWriteTokens += a.cacheWriteTokens;
        outputTokens += a.outputTokens;
        reasoningTokens += a.reasoningTokens;
        estimatedCostUsd += a.estimatedCostUsd;
        effectiveCostUsd += a.effectiveCostUsd;
        if (a.reportedCostUsd !== undefined) { reportedSum += a.reportedCostUsd; hasReported = true; }
      }
      const totalTokens = inputTokens + cacheReadTokens + cacheWriteTokens + outputTokens + reasoningTokens;
      const denom = inputTokens + cacheReadTokens + cacheWriteTokens;
      return {
        eventCount,
        inputTokens,
        cacheReadTokens,
        cacheWriteTokens,
        outputTokens,
        reasoningTokens,
        totalTokens,
        cacheHitRate: denom > 0 ? cacheReadTokens / denom : 0,
        estimatedCostUsd,
        ...(hasReported ? { reportedCostUsd: reportedSum } : {}),
        effectiveCostUsd,
        pricedEventCount: eventCount,
        unpricedEventCount: 0,
      };
    };
    const linkedThreadId = this.demoLinkedEngineSession();

    const todayCodex = makeAgg(6, 95_000, 320_000, 0, 48_000, 12_000, 1.42);
    const todayClaude = makeAgg(4, 62_000, 180_000, 44_000, 36_000, 0, 1.85, 1.85);
    const today: UsageLedgerBucket = {
      window: "today",
      totals: sumAgg([todayCodex, todayClaude]),
      byProvider: [
        { provider: "codex", aggregate: todayCodex },
        { provider: "claude", aggregate: todayClaude },
      ],
      byModel: [
        { provider: "codex", model: "gpt-6.1-sol", aggregate: todayCodex },
        { provider: "claude", model: "claude-opus-4-6", aggregate: todayClaude },
      ],
      byDay: [
        { day: dayStr(0), provider: "codex", aggregate: todayCodex },
        { day: dayStr(0), provider: "claude", aggregate: todayClaude },
      ],
      bySession: [
        { provider: "codex", sessionId: linkedThreadId, models: ["gpt-6.1-sol"], firstSeen: nowIso, lastSeen: nowIso, aggregate: todayCodex },
        { provider: "claude", sessionId: "claude-cli-today-1", models: ["claude-opus-4-6"], firstSeen: nowIso, lastSeen: nowIso, aggregate: todayClaude },
      ],
    };

    const wCodex = makeAgg(24, 420_000, 1_480_000, 0, 210_000, 64_000, 6.18);
    const wClaude = makeAgg(16, 290_000, 860_000, 195_000, 165_000, 0, 8.45, 8.45);
    const week7d: UsageLedgerBucket = {
      window: "week7d",
      totals: sumAgg([wCodex, wClaude]),
      byProvider: [
        { provider: "codex", aggregate: wCodex },
        { provider: "claude", aggregate: wClaude },
      ],
      byModel: [
        { provider: "codex", model: "gpt-6.1-sol", aggregate: wCodex },
        { provider: "claude", model: "claude-opus-4-6", aggregate: wClaude },
      ],
      byDay: [
        { day: dayStr(5), provider: "codex", aggregate: makeAgg(5, 85_000, 310_000, 0, 42_000, 12_000, 1.24) },
        { day: dayStr(4), provider: "claude", aggregate: makeAgg(6, 110_000, 320_000, 75_000, 62_000, 0, 3.2, 3.2) },
        { day: dayStr(3), provider: "codex", aggregate: makeAgg(7, 130_000, 460_000, 0, 65_000, 20_000, 1.92) },
        { day: dayStr(2), provider: "claude", aggregate: makeAgg(6, 118_000, 360_000, 76_000, 67_000, 0, 3.4, 3.4) },
        { day: dayStr(1), provider: "codex", aggregate: makeAgg(6, 110_000, 390_000, 0, 55_000, 20_000, 1.6) },
        { day: dayStr(0), provider: "codex", aggregate: todayCodex },
        { day: dayStr(0), provider: "claude", aggregate: todayClaude },
      ],
      bySession: [
        { provider: "codex", sessionId: linkedThreadId, models: ["gpt-6.1-sol"], firstSeen: nowIso, lastSeen: nowIso, aggregate: wCodex },
        { provider: "claude", sessionId: "claude-cli-7d-session", models: ["claude-opus-4-6"], firstSeen: nowIso, lastSeen: nowIso, aggregate: wClaude },
      ],
    };

    const mCodex = makeAgg(78, 1_420_000, 5_100_000, 0, 710_000, 210_000, 21.4);
    const mClaude = makeAgg(52, 960_000, 2_900_000, 640_000, 540_000, 0, 28.9, 28.9);
    const month30d: UsageLedgerBucket = {
      window: "month30d",
      totals: sumAgg([mCodex, mClaude]),
      byProvider: [
        { provider: "codex", aggregate: mCodex },
        { provider: "claude", aggregate: mClaude },
      ],
      byModel: [
        { provider: "codex", model: "gpt-6.1-sol", aggregate: mCodex },
        { provider: "claude", model: "claude-opus-4-6", aggregate: mClaude },
      ],
      byDay: [
        { day: dayStr(18), provider: "codex", aggregate: makeAgg(18, 350_000, 1_200_000, 0, 175_000, 50_000, 5.2) },
        { day: dayStr(14), provider: "claude", aggregate: makeAgg(18, 330_000, 1_020_000, 220_000, 185_000, 0, 10.1, 10.1) },
        { day: dayStr(10), provider: "codex", aggregate: makeAgg(22, 410_000, 1_450_000, 0, 200_000, 62_000, 6.2) },
        ...week7d.byDay,
      ],
      bySession: [
        { provider: "codex", sessionId: linkedThreadId, models: ["gpt-6.1-sol"], firstSeen: nowIso, lastSeen: nowIso, aggregate: mCodex },
        { provider: "claude", sessionId: "claude-cli-30d-session", models: ["claude-opus-4-6"], firstSeen: nowIso, lastSeen: nowIso, aggregate: mClaude },
      ],
    };

    return {
      generatedAt: nowIso,
      today,
      week7d,
      month30d,
      quarter90d: { ...month30d, window: "quarter90d" },
      all: { ...month30d, window: "all" },
    };
  }

  /** Tests: drop the connection (frames in flight are lost). */
  drop() {
    this.cleanupSubs.clear(); this.cardSubs.clear(); this.threadSubs.clear(); this.projectSubs.clear(); this.projectCloneSubs.clear(); this.hostStatusSubs.clear(); this.fleetSubs.clear(); this.phoneSubs.clear(); this.usageSubs.clear(); this.previewFrameSubs.clear(); this.terminals.resetConnection();
    this.setState("closed");
  }
  reconnect() { this.setState("open"); }
  /** Tests: host_status frames wait (a reconnect before the host's first status) until releaseHostStatus(). */
  private hostStatusHeld = false;
  holdHostStatus() { this.hostStatusHeld = true; }
  releaseHostStatus() {
    this.hostStatusHeld = false;
    for (const subId of this.hostStatusSubs) this.emitHostStatus(subId);
  }
  /** Tests: the thread's native engine session (the real host sets it when the engine starts a session). */
  setEngineRef(threadId: string, engineRef: ThreadCard["engineRef"]) {
    const t = this.world.threads[threadId];
    if (!t) throw new Error(`No fake thread ${threadId}`);
    this.touch(t, { engineRef });
  }
  /** Tests/E2E: inject live ProviderUsage on a provider instance (e2e/usage.spec.ts). */
  setProviderUsage(instanceId: string, usage: ServerProviderEntry["usage"]) {
    this.world.providers?.setUsage(instanceId, usage);
  }
  /** Tests/E2E: inject live ThreadTokenUsageSnapshot onto a thread card (e2e/usage.spec.ts). */
  setCardContextUsage(
    threadId: string,
    contextUsage: ThreadCard["contextUsage"],
    engine?: ThreadCard["engine"],
  ) {
    const t = this.world.threads[threadId];
    if (!t) throw new Error(`No fake thread ${threadId}`);
    this.touch(t, {
      ...(contextUsage === undefined ? {} : { contextUsage }),
      ...(engine === undefined ? {} : { engine }),
    });
  }
  private setState(s: ConnectionState) {
    this.state = s;
    for (const cb of this.stateCbs) cb(s);
  }
  private emit(f: HostFrame) {
    if (this.closed || this.state !== "open") return;
    this.schedule(() => this.deliver(f));
  }
  private deliver(f: HostFrame) {
    if (!this.closed && this.state === "open") for (const cb of this.frameCbs) cb(f);
  }
  private emitCleanup(subId: string) {
    this.emit({ type: "storage_cleanup_report", subId, ...(this.cleanupReport ? { report: this.cleanupReport } : {}) });
    if (this.cleanupRunsServed && this.cleanupRun) this.emit({ type: "storage_cleanup_run", subId, run: this.cleanupRun });
  }
  /** Answer cleanup at once and send run progress, as goat2-host does since lane WC. With `hold` a confirmed run stays
   * running until finishCleanupRun(). */
  serveCleanupRuns(opts: { hold?: boolean } = {}) {
    this.cleanupRunsServed = true;
    this.cleanupRunHeld = opts.hold === true;
    for (const subId of this.hostStatusSubs) this.emitHostStatus(subId);
  }
  /** Ends the running cleanup run: the preview's worktrees are removed, then the report and the run's end go out. */
  finishCleanupRun() {
    const run = this.cleanupRun;
    if (!run || run.state !== "running") return;
    const removed = run.total;
    if (this.cleanupReport) {
      const { worktreePreview: _preview, ...report } = this.cleanupReport;
      const now = this.opts.now();
      this.cleanupReport = { ...report, trigger: "manual", startedAt: run.startedAt, finishedAt: now, counts: { removed, kept: 0, failed: 0 }, runId: run.runId };
    }
    this.cleanupRun = { ...run, state: "finished", finishedAt: this.opts.now(), checked: run.total, counts: { removed, kept: 0, failed: 0 } };
    for (const subId of this.cleanupSubs) this.emitCleanup(subId);
  }
  /** Tests: the running cleanup run ends without its end reaching any subscriber (a host that no longer keeps it), and
   * the next run starts and is sent. */
  endCleanupRunUnseen() {
    const run = this.cleanupRun;
    if (!run || run.state !== "running") return;
    this.cleanupRun = { ...run, runId: `run-demo-${++this.cleanupRunSeq}`, number: this.cleanupRunSeq, startedAt: this.opts.now(), checked: 0 };
    for (const subId of this.cleanupSubs) this.emitCleanup(subId);
  }
  /** Tests: the host refuses the storage cleanup feed from now on, as one without it does. */
  refuseCleanupFeed() {
    this.cleanupServed = false;
  }
  private clearCleanupPreview() {
    if (!this.cleanupReport?.worktreePreview) return;
    const { worktreePreview: _preview, ...report } = this.cleanupReport;
    this.cleanupReport = report;
    for (const subId of this.cleanupSubs) this.emitCleanup(subId);
  }
  private schedule(run: () => void) {
    if (this.opts.latency > 0) setTimeout(run, this.opts.latency); else queueMicrotask(run);
  }

  /** Tests/E2E: inspect the fake host's current computer-use emergency stop state. */
  /** Tests/E2E: push a live preview_frame event to active subscribe_preview_frames watchers for a thread. */
  emitPreviewFrame(threadId: string, event: import("@goat2/contracts-rs").PreviewFrameEvent) {
    for (const [subId, sub] of this.previewFrameSubs) {
      if (sub.threadId === threadId) {
        this.emit({ type: "preview_frame", subId, threadId, event });
      }
    }
  }
  getPreviewFrameSubscriptions() {
    return [...this.previewFrameSubs.entries()].map(([subId, sub]) => ({ subId, ...sub }));
  }
  getComputerUseState(): { readonly emergencyStopped: boolean; readonly reason: string | null; readonly stoppedAt: number | null } {
    return this.computerUseState;
  }
  /** Tests/E2E: push a computer_use_state frame to subscribers. */
  emitComputerUseState(state: { readonly emergencyStopped: boolean; readonly reason?: string | null; readonly stoppedAt?: number | null }) {
    const reason = typeof state.reason === "string" && state.reason.trim().length > 0 ? state.reason : null;
    const stoppedAt = typeof state.stoppedAt === "number" && Number.isFinite(state.stoppedAt) ? state.stoppedAt : null;
    this.computerUseState = {
      emergencyStopped: state.emergencyStopped,
      reason,
      stoppedAt,
    };
    this.emit({
      type: "computer_use_state",
      emergencyStopped: state.emergencyStopped,
      ...(reason !== null ? { reason } : {}),
      ...(stoppedAt !== null ? { stoppedAt } : {}),
    });
  }
  /** Tests/E2E: push an agent_cursor frame to active subscribers of a thread. */
  emitAgentCursor(threadId: string, snapshot: AgentCursorSnapshot) {
    for (const [subId, watchedThreadId] of this.threadSubs) {
      if (watchedThreadId === threadId) {
        this.emit({ type: "agent_cursor", subId, threadId, snapshot });
      }
    }
  }

  /** Tests/E2E: change a tab's host-owned state and deliver it to every thread subscriber. */
  emitBrowserTabOwner(threadId: string, tabId: string, owner: string, options: { generation?: number; closed?: boolean } = {}) {
    const generation = options.generation ?? 1;
    const sequence = ++this.browserOwnerSequence;
    const owners = this.browserOwners.get(threadId) ?? new Map();
    if (options.closed) owners.delete(tabId); else owners.set(tabId, { generation, owner, sequence });
    this.browserOwners.set(threadId, owners);
    for (const [subId, watched] of this.threadSubs) if (watched === threadId) this.emit({ type: "browser_tab_owner", subId, threadId, tabId, generation, owner, sequence, ...(options.closed ? { closed: true } : {}) });
  }

  /** Ends whatever stream a subId names (unsubscribe, or a subscribe that reuses the subId). */
  private dropSubscription(subId: string) {
    this.artifacts?.unsubscribe(subId);
    this.cleanupSubs.delete(subId);
    this.cardSubs.delete(subId);
    this.threadSubs.delete(subId);
    this.terminals.unsubscribe(subId);
    this.providerSubs.get(subId)?.();
    this.providerSubs.delete(subId);
    this.providerSubEmitters.delete(subId);
    this.settingsSubs.delete(subId);
    this.projectSubs.delete(subId);
    this.projectCloneSubs.delete(subId);
    this.hostStatusSubs.delete(subId);
    this.fleetSubs.delete(subId);
    this.phoneSubs.delete(subId);
    this.usageSubs.delete(subId);
    this.previewFrameSubs.delete(subId);
    this.memory?.unsubscribe(subId);
  }

  send(frame: ClientFrame) {
    if (this.state !== "open") return;
    // The test log never keeps secrets: auth responses and environment values are recorded redacted.
    this.received.push(redactFrame(frame));
    if (frame.type === "subscribe_preview_frames") {
      this.previewFrameSubs.set(frame.subId, {
        threadId: frame.threadId,
        ...(frame.bundleId !== undefined ? { bundleId: frame.bundleId } : {}),
        ...(frame.target !== undefined ? { target: frame.target } : {}),
      });
      return;
    }
    if (frame.type === "subscribe_usage") {
      if (this.usageRefused) {
        this.emit({ type: "error", subId: frame.subId, code: this.usageRefused.code, message: this.usageRefused.message });
      } else {
        this.usageSubs.add(frame.subId);
        this.emit({ type: "usage", subId: frame.subId, snapshot: this.getUsageLedgerSnapshot() });
      }
      return;
    }
    if (frame.type === "query_usage") {
      if (this.usageRefused) {
        this.emit({
          type: "command_result",
          reqId: frame.reqId,
          ok: false,
          error: { code: "unavailable", reason: this.usageRefused.code, message: this.usageRefused.message, retryable: false },
        });
      } else {
        const snapshot = this.getUsageLedgerSnapshot();
        this.emit({
          type: "command_result",
          reqId: frame.reqId,
          ok: true,
          value: { usageLedger: snapshot },
        });
        if (frame.refresh === true) {
          for (const subId of this.usageSubs) {
            this.emit({ type: "usage", subId, snapshot });
          }
        }
      }
      return;
    }
    switch (frame.type) {
      case "subscribe_cards": {
        this.cardSubs.add(frame.subId);
        // As the real host (subscribe.rs): no cursor means every current card from the start, without cards_reset; a
        // cursor from another epoch gets cards_reset first.
        if (frame.after && frame.after.epoch !== this.world.epoch) this.emit({ type: "cards_reset", subId: frame.subId, reason: "epoch_changed", epoch: this.world.epoch });
        for (const b of this.world.bots) this.emit({ type: "bot_changed", subId: frame.subId, bot: b });
        let max = 0;
        for (const t of Object.values(this.world.threads)) { max = Math.max(max, t.card.cardSeq); this.emit({ type: "card_changed", subId: frame.subId, card: t.card }); }
        this.emit({ type: "cards_caught_up", subId: frame.subId, cursor: { epoch: this.world.epoch, cardSeq: max } });
        return;
      }
      case "subscribe_thread": {
        const t = this.world.threads[frame.threadId];
        if (!t) { this.emit({ type: "thread_reset", subId: frame.subId, threadId: frame.threadId, reason: "thread_missing", epoch: this.world.epoch }); return; }
        // A thread on another machine (ART-UX): the connected host relays its frames naming that machine (store.ts keys them).
        const relayed = frame.machine ? { machine: frame.machine } : {};
        this.threadSubs.set(frame.subId, frame.threadId);
        const last = t.lines.at(-1)?.seq ?? 0;
        const resetReason = frame.after && frame.after.epoch !== t.card.epoch ? "epoch_changed" as const : frame.after && frame.after.seq > last ? "invalid_cursor" as const : undefined;
        if (resetReason) this.emit({ type: "thread_reset", subId: frame.subId, threadId: frame.threadId, reason: resetReason, epoch: t.card.epoch });
        const fresh = frame.after == null || resetReason !== undefined;
        const after = fresh ? 0 : frame.after?.seq ?? 0;
        const compact = frame.compactWindow === true;
        const replay = fresh ? fakeFreshTail(t.lines, Math.max(1, frame.maxTurns ?? (compact ? 3 : 10)), Math.min(REPLAY_MAX_BYTES, Math.max(4096, frame.maxBytes ?? (compact ? 128 * 1024 : REPLAY_MAX_BYTES))), compact) : t.lines.filter((line) => line.seq > after);
        for (const l of replay) this.emit({ type: "thread_event", subId: frame.subId, threadId: frame.threadId, line: l, ...relayed } as HostFrame);
        const inherited = frame.includeInherited && fresh
          ? replay[0]?.seq === 1 ? this.inheritedHistory(frame.threadId) : t.card.forkedFrom ? { status: "pending" as const, segments: [] } : undefined
          : undefined;
        this.emit({ type: "thread_caught_up", subId: frame.subId, threadId: frame.threadId, cursor: { epoch: t.card.epoch, seq: last }, ...(inherited ? { inheritedHistory: inherited } : {}), ...relayed } as HostFrame);
        for (const [tabId, owner] of this.browserOwners.get(frame.threadId) ?? []) this.emit({ type: "browser_tab_owner", subId: frame.subId, threadId: frame.threadId, tabId, ...owner });
        this.emit({ type: "browser_tab_owners_caught_up", subId: frame.subId, threadId: frame.threadId, ownerEpoch: this.browserOwnerEpoch });
        for (const r of t.running ?? []) {
          const subId = frame.subId;
          this.emit({ type: "item_started", subId, threadId: frame.threadId, item: r.item });
          if (r.output) this.emit({ type: "text_append", subId, threadId: frame.threadId, itemId: r.item.id, offset: 0, text: r.output, streamKind: "command_output" });
          const later = r.later;
          if (later) setTimeout(() => this.emit({ type: "text_append", subId, threadId: frame.threadId, itemId: r.item.id, offset: r.output.length, text: later, streamKind: "command_output" }), 1500);
        }
        return;
      }
      case "unsubscribe":
        this.dropSubscription(frame.subId);
        return;
      // The demo host has no inbox items or bot attention events; settings are served from memory.
      case "subscribe_inbox":
        this.emit({ type: "inbox", subId: frame.subId, items: [] });
        return;
      case "subscribe_attention":
        this.emit({ type: "attention", subId: frame.subId, events: [] });
        return;
      case "subscribe_settings":
        this.settingsSubs.add(frame.subId);
        this.emit({ type: "settings", subId: frame.subId, settings: this.settings, externalMcpInjectionEnabled: false });
        return;
      case "subscribe_host_status": {
        this.hostStatusSubs.add(frame.subId);
        if (!this.hostStatusHeld) this.emitHostStatus(frame.subId);
        return;
      }
      case "subscribe_fleet": {
        this.fleetSubs.add(frame.subId);
        this.emit({ type: "fleet", subId: frame.subId, snapshot: this.fleetSnapshot() });
        return;
      }
      case "subscribe_project_clones":
        this.projectCloneSubs.add(frame.subId);
        this.emit({ type: "project_clones", subId: frame.subId, clones: this.projectClones });
        return;
      case "subscribe_projects":
        if (this.world.projectsRefused !== undefined) {
          this.emit({ type: "error", subId: frame.subId, code: "not_available", message: this.world.projectsRefused });
          return;
        }
        this.projectSubs.add(frame.subId);
        this.emit({ type: "projects", subId: frame.subId, projects: this.liveProjects() });
        return;
      case "read_page": {
        const t = this.world.threads[frame.threadId];
        if (!t) { this.emit({ type: "error", reqId: frame.reqId, code: "store_error", message: "thread not found" }); return; }
        if (frame.limit < 1 || frame.limit > 500 || (frame.inheritedCursor && !frame.includeInherited)) {
          this.emit({ type: "error", reqId: frame.reqId, code: "bad_frame", message: "Invalid history page request." });
          return;
        }
        const older = frame.inheritedCursor ? [] : t.lines.filter((l) => l.seq < frame.before);
        const page: LogLine[] = [];
        let pageBytes = 0;
        for (const entry of [...older].reverse()) {
          const size = encodedBytes(entry) + 1;
          if (page.length >= frame.limit || (page.length > 0 && pageBytes + size > REPLAY_MAX_BYTES)) break;
          page.unshift(entry);
          pageBytes += size;
        }
        const hasMore = older.length > page.length;
        try {
          const inherited = frame.includeInherited
            ? hasMore ? t.card.forkedFrom ? { status: "pending" as const, segments: [] } : undefined
              : this.inheritedHistory(frame.threadId, frame.inheritedCursor, frame.limit, Math.max(0, REPLAY_MAX_BYTES - encodedBytes(page) - 2048))
            : undefined;
          this.emit({ type: "page", reqId: frame.reqId, threadId: frame.threadId, lines: page, hasMore, ...(inherited ? { inheritedHistory: inherited } : {}) });
        } catch {
          this.emit({ type: "error", reqId: frame.reqId, code: "store_error", message: "invalid inherited cursor" });
        }
        return;
      }
      // The demo host has no git folders: the Changes tab shows its "not a git repository" state.
      case "vcs_diff":
        this.emit({ type: "vcs_diff", reqId: frame.reqId, threadId: frame.threadId, diff: {
          scope: frame.scope, state: "not_repository", files: [], totals: { count: 0, additions: 0, deletions: 0 }, turns: [],
          message: "The demo host has no git folders." } });
        return;
      case "vcs_patch":
      case "vcs_diff_file_contents":
        this.emit({ type: "error", reqId: frame.reqId, code: "not_repository", message: "The demo host has no git folders." });
        return;
      case "subscribe_providers": {
        // Provider scenes serve fakeProviders.ts; a world without one has no provider instances (empty state).
        const subId = frame.subId;
        if (frame.machine !== undefined && frame.machine !== null && this.fleetProviders !== null) {
          this.emit({ type: "providers", subId, providers: this.fleetProviders.byNode[frame.machine.nodeId] ?? [] });
          return;
        }
        const emitList = (providers: ServerProviderEntry[]) => {
          this.lastProviders = providers;
          this.emit({ type: "providers", subId, providers: providers.filter((e) => !this.deletedProviders.has(e.instanceId)) });
        };
        this.providerSubEmitters.set(subId, emitList);
        if (this.fleetProviders?.local) emitList(this.fleetProviders.local);
        else if (this.world.providers) this.providerSubs.set(subId, this.world.providers.onList(emitList));
        else emitList([]);
        return;
      }
      case "subscribe_terminal":
        this.terminals.subscribe(frame);
        return;
      case "subscribe_workspace": {
        // The demo tree never changes, so a watch only confirms which folders exist.
        const directories = frame.directories.filter(demoFolderExists);
        const failed = frame.directories.filter((d) => !demoFolderExists(d));
        this.emit({ type: "workspace_watching", subId: frame.subId, directories, ...(failed.length > 0 ? { failed } : {}) });
        return;
      }
      case "terminal_resize":
      case "terminal_input":
        this.terminals.input(frame);
        return;
      case "subscribe_storage_cleanup":
        if (this.cleanupServed) {
          this.cleanupSubs.add(frame.subId);
          this.emitCleanup(frame.subId);
          return;
        }
        this.emit({ type: "error", subId: frame.subId, code: "not_available", message: "storage cleanup is not available on this host yet" });
        return;
      case "subscribe_phones":
        if (!this.phonesServed) {
          // the real host answers the same until it serves phones (R-D; host_status.phones says when it does)
          this.emit({ type: "error", subId: frame.subId, code: "not_available", message: "Phones are not available in this demo." });
          return;
        }
        // R-D: the whole list, then every pairing still waiting.
        this.phoneSubs.add(frame.subId);
        this.emit({ type: "phones", subId: frame.subId, phones: [...this.phoneList] });
        for (const [pairingId, pairing] of this.phonePairings) this.emit({ type: "phone_pairing", subId: frame.subId, pairingId, ...pairing });
        return;
      case "subscribe_pull_request":
      case "subscribe_pull_request_refreshes":
        // As the host: a refused subscription still ends the stream its reused subId named.
        this.dropSubscription(frame.subId);
        this.emit({ type: "error", subId: frame.subId, code: "not_available", message: "Pull request subscriptions are not available in this demo." });
        return;
      case "resync_item":
      case "pong":
        return;
      // The desktop tab relay (P3-S) is Electron main's connection, never the renderer's.
      case "desktop_screen_attach":
      case "screen_tab_reply":
      case "permission_guide_reply":
      case "screen_tab_event":
        return;
      case "subscribe_artifacts":
        if (this.artifacts) this.artifacts.subscribe(frame.subId, frame.machine ?? null);
        else this.emit({ type: "error", subId: frame.subId, code: "not_available", message: "Artifacts are not turned on on this machine" });
        return;
      case "subscribe_memory":
        if (this.memory) this.memory.subscribe(frame.subId);
        else this.emit({ type: "error", subId: frame.subId, code: "not_available", message: "memory is not available on this host" });
        return;
      case "live_view_input":
        this.emit({ ...this.fail("not_available", "Live view control is not available in this demo."), reqId: frame.reqId });
        return;
      default:
        if ("reqId" in frame && "clientRequestId" in frame) this.command(frame);
    }
  }

  // ------------------------------------------------------------ commands
  private command(frame: FakeCommandFrame) {
    // GOAT Artifacts P1-D: answered before the dedupe cache like the host (reads are never cached; writes replay from
    // the store's own request ledger).
    if (isArtifactFrame(frame)) {
      const raw = frame as unknown as { readonly type: string; readonly clientRequestId?: string; readonly machine?: MachineRef; readonly shell?: { readonly origin?: string } } & Record<string, unknown>;
      const answered = this.artifacts?.command(raw, raw.shell?.origin ?? "") ?? null;
      const reply = (answer: Awaited<NonNullable<typeof answered>> | null) => {
        if (answer === null) {
          this.emit({ ...this.unavailable("not_available", "unavailable", "Artifacts are not available in the demo host."), reqId: frame.reqId });
        } else if (answer.ok) {
          this.emit({ ...this.ok(answer.value as CommandValue), reqId: frame.reqId } as CommandResult);
        } else {
          this.emit({ type: "command_result", reqId: frame.reqId, ok: false, error: { code: answer.code as CommandError["code"], reason: answer.reason, message: answer.message, retryable: false } } as CommandResult);
        }
      };
      if (answered instanceof Promise) void answered.then(reply);
      else reply(answered);
      return;
    }
    if (frame.type === "terminal_open") {
      this.openTerminal(frame);
      return;
    }
    if (frame.type === "measure_storage") {
      this.emit({ ...this.fail("not_available", "Storage measurement is not available in the demo host."), reqId: frame.reqId });
      return;
    }
    // list_refs is a read like the real host's: answered afresh, never kept in the dedupe cache.
    if (frame.type === "terminal_list" || frame.type === "terminal_close" || frame.type === "terminal_clear"
      || frame.type === "list_refs") {
      this.emit({ ...this.run(frame), reqId: frame.reqId });
      return;
    }
    if (frame.type === "workspace_list_entries") {
      const listing = demoListing(frame.directoryPath);
      this.emit({
        ...(listing ? this.ok({ workspaceListing: listing }) : this.unavailable("directory_list_failed", "not_found", "No such folder in the demo workspace.")),
        reqId: frame.reqId,
      } as CommandResult);
      return;
    }
    // File reads and saves (P3-F slice 3): the demo host has no file contents yet; refused before
    // the dedupe cache so it never keeps a path or a file's contents.
    if (frame.type === "workspace_read_file" || frame.type === "workspace_write_file" || frame.type === "workspace_asset_url") {
      this.emit({ ...this.fail("not_available", "Files cannot be opened in the demo host yet."), reqId: frame.reqId });
      return;
    }
    // The tree's git colours (P3-F): the demo workspace is not a git work tree, so nothing changed. A read,
    // answered before the dedupe cache as the host does.
    if (frame.type === "workspace_git_status") {
      this.emit({ ...this.ok({ workspaceGitStatus: { entries: [], truncated: false } }), reqId: frame.reqId } as CommandResult);
      return;
    }
    const rawFrame = frame as unknown as Record<string, unknown>;
    if (isClientSettingsFrame(frame)) {
      if (rawFrame["type"] === "client_settings_update") {
        const patch = rawFrame["patch"] as Record<string, unknown>;
        if (typeof patch["onboardingStartedAt"] === "string") this.clientSettings.onboardingStartedAt = patch["onboardingStartedAt"];
        if (typeof patch["onboardingCompletedAt"] === "string") this.clientSettings.onboardingCompletedAt = patch["onboardingCompletedAt"];
        if (patch["defaultModelSelection"] === null) delete this.clientSettings.defaultModelSelection;
        else if (patch["defaultModelSelection"] !== undefined) this.clientSettings.defaultModelSelection = patch["defaultModelSelection"] as import("../providers/defaultSelection.ts").Selection;
      }
      this.emit({ type: "command_result", reqId: rawFrame["reqId"] as string, ok: true, value: { ...this.clientSettings } as unknown as CommandValue });
      return;
    }
    if (frame.type === "read_appearance") {
      this.emit({
        type: "command_result",
        reqId: frame.reqId,
        ok: true,
        value: { appearance: this.appearance } as unknown as CommandValue,
      });
      return;
    }
    if (frame.type === "update_appearance") {
      const next: ClientAppearanceSettings = { ...this.appearance };
      if (typeof frame.themeMode === "string") {
        next.themeMode = frame.themeMode;
      }
      if ("themeId" in frame) {
        if (typeof frame.themeId === "string" && frame.themeId.trim().length > 0) {
          next.themeId = frame.themeId.trim();
        } else {
          delete next.themeId;
        }
      }
      if (Array.isArray(frame.customThemes)) {
        next.customThemes = frame.customThemes as EnvironmentThemeRecord[];
      }
      this.appearance = next;
      this.emit({
        type: "command_result",
        reqId: frame.reqId,
        ok: true,
        value: { appearance: this.appearance } as unknown as CommandValue,
      });
      // Like the real host: every window, the sender included, gets the stored value.
      this.emit({ type: "appearance_updated", appearance: next });
      return;
    }
    if (rawFrame["type"] === "fleet_update_check" && typeof rawFrame["reqId"] === "string") {
      const value = this.fleetUpdates.check(rawFrame, this.opts.now());
      this.emit({
        type: "command_result",
        reqId: rawFrame["reqId"],
        ok: true,
        value: value as unknown as CommandValue,
      });
      return;
    }
    if (rawFrame["type"] === "fleet_update_apply" && typeof rawFrame["reqId"] === "string") {
      const value = this.fleetUpdates.apply(rawFrame);
      this.emit({
        type: "command_result",
        reqId: rawFrame["reqId"],
        ok: true,
        value: value as unknown as CommandValue,
      });
      return;
    }
    if (rawFrame["type"] === "opencodex_sync" && typeof rawFrame["reqId"] === "string") {
      const value = this.fleetUpdates.syncOpenCodex(rawFrame);
      this.emit({
        type: "command_result",
        reqId: rawFrame["reqId"],
        ok: true,
        value: value as unknown as CommandValue,
      });
      return;
    }
    if (rawFrame["type"] === "ssh_host_prepare" && typeof rawFrame["reqId"] === "string") {
      const value = this.fleetUpdates.prepareSshHost(rawFrame);
      this.emit({
        type: "command_result",
        reqId: rawFrame["reqId"],
        ok: true,
        value: value as unknown as CommandValue,
      });
      return;
    }
    // Commands that carry secrets or paths are refused before the dedupe cache, so the cache never
    // keeps their arguments (and a reused request id gets the refusal, not a conflict). A set_provider_instance
    // without config or environment carries only id, driver, name and agent: the provider scenes serve it.
    const carriesValues = frame.type === "set_provider_instance"
      && (Object.keys(frame.config ?? {}).length > 0 || (frame.environment ?? []).length > 0);
    if (frame.type === "provider_auth_respond" || frame.type === "answer_secret_request" || carriesValues) {
      this.emit({ ...this.unavailable("not_available", "unavailable", `${frame.type} is not available in the demo host.`), reqId: frame.reqId } as CommandResult);
      return;
    }
    const { reqId, clientRequestId, ...args } = frame;
    const key = JSON.stringify(args);
    const seen = this.results.get(clientRequestId);
    if (seen && (seen.args !== key || !seen.rerun)) {
      if (seen.args !== key) {
        this.emit({ type: "command_result", reqId, ok: false, error: { code: "conflict", reason: "idempotency_conflict", message: "This request id was already used for a different command.", retryable: false } });
      } else {
        this.emit({ ...seen.result, reqId, ...(seen.result.value ? { value: { ...seen.result.value, deduped: true } } : {}) } as CommandResult);
      }
      return;
    }
    // A take over is state-free and repeatable, like the real host: its key is reserved with its
    // arguments (another command reusing it conflicts) but every call is answered afresh. stop_agents
    // likewise (ClientFrame StopAgents): a retry runs again and reports the current state.
    // get_thread_workspace_status is a read reserved the same way (C5-37 review P1), and search_threads (P5-S),
    // locate_thread and workspace search (P3-F).
    if (frame.type === "handoff_take_over" || frame.type === "stop_agents" || frame.type === "get_thread_workspace_status" || frame.type === "computer_use_permissions" || frame.type === "list_computer_use_apps" || frame.type === "list_desktop_apps" || frame.type === "native_app_icon_url" || frame.type === "list_worktrees" || frame.type === "search_threads"
      || frame.type === "locate_thread" || frame.type === "workspace_search_entries" || frame.type === "workspace_search_contents") {
      const result = this.run(frame);
      if (!seen) this.results.set(clientRequestId, { args: key, result, rerun: true });
      this.emit({ ...result, reqId } as CommandResult);
      return;
    }
    const result = this.run(frame);
    // Like goat2-host (core/commands.rs dedupe, e2a1add82a9): a refusal for a passing condition that applied
    // nothing (the session's terminal UI holding the thread) keeps the request id reserved for these arguments
    // but reruns on a retry with the same id, so Resend works once the terminal UI closes.
    const passing = !result.ok && (result.error?.message === TUI_HOLDS || (result.error?.reason === "not_available" && (frame.type === "run_storage_cleanup" || frame.type === "respond_worktree_cleanup_preview" || frame.type === "restore_thread_workspace" || frame.type === "remove_worktree")));
    this.results.set(clientRequestId, { args: key, result, ...(passing ? { rerun: true } : {}) });
    this.emit({ ...result, reqId } as CommandResult);
  }

  private openTerminal(frame: Extract<ClientFrame, { type: "terminal_open" }>) {
    const { reqId, clientRequestId, threadId, cols, rows, shell } = frame;
    const thread = this.world.threads[threadId];
    if (!clientRequestId || !cols || !rows) {
      const message = clientRequestId ? "cols and rows must be at least 1" : "clientRequestId is empty";
      this.emit({ ...this.fail("invalid_request", message), reqId });
      return;
    }
    if (!thread) {
      this.emit({ ...this.fail("thread_not_found", "No such thread."), reqId });
      return;
    }
    const resolvedCwd = effectiveThreadCwd(thread.card);
    if (!resolvedCwd) {
      const reason = worktreeNotReadyReason(thread.card);
      this.emit({
        ...this.fail(
          isWorktreeCardNotReady(thread.card) ? "not_available" : "invalid_request",
          reason ?? "Thread has no working directory.",
        ),
        reqId,
      });
      return;
    }
    const cwd = frame.cwd ?? resolvedCwd;
    const args = JSON.stringify([threadId, cwd, shell ?? [], cols, rows]);
    const seen = this.terminalOpens.get(clientRequestId);
    if (seen) {
      if (seen.args === args) this.emit({ ...this.ok({ ...seen.result.value, deduped: true }), reqId });
      else this.emit({ type: "command_result", reqId, ok: false, error: {
        code: "conflict", reason: "idempotency_conflict",
        message: "This request id was already used for a different terminal open.", retryable: false,
      } });
      return;
    }
    if (this.terminalOpens.size >= 256) this.terminalOpens.delete(this.terminalOpens.keys().next().value!);
    const result = this.ok({ threadId, terminal: this.terminals.open(frame, cwd) });
    this.terminalOpens.set(clientRequestId, { args, result });
    this.emit({ ...result, reqId });
  }

  private ok(value: CommandValue = {}): Omit<CommandResult, "reqId"> { return { type: "command_result", ok: true, value }; }

  /** Lane RP: what the real host answers before it relays Add project to another machine of the fleet. */
  private remoteAddProjectRefusal(nodeId: string, name: string): Omit<CommandResult, "reqId"> | null {
    const options = this.world.machineOptions?.[nodeId];
    const label = name.trim() || nodeId;
    if (!options) return { type: "command_result", ok: false, error: { code: "unavailable", reason: "remote_unreachable", message: label + " is offline or unreachable", retryable: true } };
    if (!options.addProject) return { type: "command_result", ok: false, error: { code: "failed_precondition", reason: "remote_outdated", message: label + " runs an older GOAT 2 that cannot add projects from another machine; update it from Fleet", retryable: false } };
    return null;
  }

  /** Lane RP: open_project_folder / create_project on another machine: the project joins that machine's options. */
  private remoteProjectCommand(frame: Extract<ClientFrame, { type: "create_project" | "open_project_folder" }>, machine: MachineRef, now: string): Omit<CommandResult, "reqId"> {
    const refused = this.remoteAddProjectRefusal(machine.nodeId, machine.name);
    const machineOptions = this.world.machineOptions;
    const options = machineOptions?.[machine.nodeId];
    if (refused || !machineOptions || !options) return refused ?? this.fail("not_available", "This machine is not in the demo.");
    const projects = [...options.projects];
    const home = this.world.machineBrowse?.[machine.nodeId]?.["~/"]?.parentPath;
    const expand = (root: string) => (root.startsWith("~/") && home ? home + "/" + root.slice(2) : root);
    const newId = () => { let id: string; do id = "prj-" + machine.nodeId + "-" + ++projectCounter; while (projects.some((p) => p.id === id)); return id; };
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

  /** delete_thread's removal: pending starts and timers of the thread go with it, card subscribers get card_removed. */
  private removeThread(threadId: string) {
    const pending = this.starts.get(threadId);
    if (pending) { clearTimeout(pending.timer); this.starts.delete(threadId); }
    delete this.world.threads[threadId];
    const cardSeq = ++cardSeqCounter;
    for (const subId of this.cardSubs) this.emit({ type: "card_removed", subId, threadId, cardSeq });
  }

  private liveProjects(): Project[] { return (this.world.projects ?? []).filter((p) => p.deletedAt === null); }

  /** C5-15 project commands; a change sends the projects feed again, as goat2-host's projects module does. */
  private projectCommand(frame: Extract<ClientFrame, { type: "create_project" | "update_project" | "delete_project" | "open_project_folder" }>, now: string): Omit<CommandResult, "reqId"> {
    if ((frame.type === "create_project" || frame.type === "open_project_folder") && frame.machine) return this.remoteProjectCommand(frame, frame.machine, now);
    if (this.world.projectsRefused !== undefined) return this.fail("not_available", "Projects are not available yet.");
    const projects = (this.world.projects ??= []);
    const newId = () => { let id: string; do id = `prj-demo-${++projectCounter}`; while (projects.some((p) => p.id === id)); return id; };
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
  private tuiHolds(threadId: string): boolean {
    const terminalId = this.tuiTerminals.get(threadId);
    if (terminalId === undefined) return false;
    if (this.terminals.live(terminalId)) return true;
    this.tuiTerminals.delete(threadId);
    return false;
  }

  /** terminal_open_tui with goat2-host's refusals in its order and words (commands.rs grid check, actor.rs open_tui). */
  private openTui(frame: Extract<ClientFrame, { type: "terminal_open_tui" }>): Omit<CommandResult, "reqId"> {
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
  private fail(reason: "thread_not_found" | "request_not_found" | "not_queued" | "invalid_request" | "not_allowed" | "stale_run" | "not_available", message: string): Omit<CommandResult, "reqId"> {
    const code = reason === "not_available" ? "unavailable" as const : reason === "stale_run" ? "conflict" as const : reason === "not_queued" ? "failed_precondition" as const : reason === "invalid_request" ? "invalid_request" as const : reason === "not_allowed" ? "permission_denied" as const : "not_found" as const;
    return { type: "command_result", ok: false, error: { code, reason, message, retryable: false } };
  }

  private run(frame: Exclude<FakeCommandFrame, { type: "terminal_open" | "measure_storage" | "workspace_list_entries" | "workspace_read_file" | "workspace_write_file" | "workspace_asset_url" | "workspace_git_status" | "client_settings_get" | "client_settings_update" | "read_appearance" | "update_appearance" } | ArtifactCommandFrame>): Omit<CommandResult, "reqId"> {
    const now = this.opts.now();
    const demo = this.world.forgePullRequests;
    const raw = frame as unknown as { type: string; pullRequest?: { number: number }; input?: { query?: string; assignees?: string[]; assigned?: boolean; milestone?: number | null } };
    if (demo?.assignees || demo?.milestones) {
      if (raw.type === "forge_providers") return this.ok({ forgeProviders: [{ kind: "github", label: "GitHub", status: "available", version: null, installHint: "", detail: null, auth: { status: "authenticated", host: demo.host, account: "jun", detail: null } }] });
      const milestones = demo.milestones?.[raw.pullRequest?.number ?? -1];
      if (raw.type === "pull_request_milestone_candidates" && milestones) {
        const query = raw.input?.query?.toLowerCase() ?? "";
        return this.ok({ pullRequestMilestoneCandidates: { ...milestones, candidates: milestones.candidates.filter((item) => `${item.title} ${item.description ?? ""}`.toLowerCase().includes(query)) } } as unknown as CommandValue);
      }
      if (raw.type === "pull_request_set_milestone" && milestones && raw.input?.milestone !== undefined) {
        const selected = milestones.candidates.find((item) => item.number === raw.input?.milestone) ?? null;
        for (const item of milestones.candidates) item.isCurrent = item.number === selected?.number;
        const detail = demo.details?.[raw.pullRequest?.number ?? -1];
        if (detail) Object.assign(detail, { milestone: { current: selected ? { number: selected.number, title: selected.title, description: selected.description, dueOn: selected.dueOn } : null } });
        return this.ok();
      }
      const candidates = demo.assignees?.[raw.pullRequest?.number ?? -1];
      if (raw.type === "pull_request_assignee_candidates" && candidates) {
        const query = raw.input?.query?.toLowerCase() ?? "";
        return this.ok({ pullRequestAssigneeCandidates: { candidates: candidates.filter((person) => `${person.login} ${person.name ?? ""}`.toLowerCase().includes(query)), truncated: false } } as unknown as CommandValue);
      }
      if (raw.type === "pull_request_set_assignees" && candidates && raw.input?.assignees && typeof raw.input.assigned === "boolean") {
        for (const person of candidates) if (raw.input.assignees.includes(person.login) && raw.input.assigned !== undefined) person.isAssigned = raw.input.assigned;
        return this.ok();
      }
    }
    if ((frame.type === "start_thread" || frame.type === "change_thread") && frame.interactionMode === "plan" && !this.opts.planModeEnabled) {
      return this.fail("not_allowed", "Plan mode is not enabled");
    }
    if (frame.type === "start_thread" && frame.machine && frame.interactionMode !== undefined) {
      return this.fail("not_allowed", "interaction mode is unavailable for remote starts");
    }
    switch (frame.type) {
      case "clone_project":
        return this.projectCloneHandler?.(frame) ?? this.fail("not_available", "Project cloning is not available yet.");
      case "cancel_project_clone":
        return this.cancelProjectCloneHandler?.(frame) ?? this.fail("not_available", "Project cloning is not available yet.");
      case "keybindings_get":
        if (!this.keybindingsServed) return this.fail("not_available", "keyboard shortcuts are not kept by this host");
        return this.ok({ keybindings: [...this.keybindings], keybindingsConfigPath: FAKE_KEYBINDINGS_PATH });
      case "keybindings_save": {
        if (!this.keybindingsServed) return this.fail("not_available", "keyboard shortcuts are not kept by this host");
        // goat2-host keybindings_bounds_error: at most 256 rules, non-blank key/command up to 64, when up to 256.
        const bad = frame.rules.length > 256 || frame.rules.some((rule) =>
          rule.key.trim() === "" || rule.key.length > 64 || rule.command.trim() === "" || rule.command.length > 64 ||
          (rule.when !== undefined && (rule.when.trim() === "" || rule.when.length > 256)));
        if (bad) return { type: "command_result", ok: false, error: { code: "invalid_request", reason: "invalid_params", message: "keybinding outside the bounds", retryable: false } };
        if (frame.ifAbsent === true && this.keybindingsFileExists) {
          return this.ok({ keybindings: [...this.keybindings], keybindingsConfigPath: FAKE_KEYBINDINGS_PATH });
        }
        this.keybindingsFileExists = true;
        this.keybindings = frame.rules.map((rule) => ({ ...rule }));
        const rules = [...this.keybindings];
        // goat2-host pushes keybindings_updated to every local window after the write, after the answer.
        queueMicrotask(() => this.emit({ type: "keybindings_updated", rules }));
        return this.ok({ keybindings: rules, keybindingsConfigPath: FAKE_KEYBINDINGS_PATH });
      }
      // Answered before dispatch (fleet updater / SSH prepare RPCs); unreachable here.
      case "fleet_update_check":
      case "fleet_update_apply":
      case "opencodex_sync":
      case "ssh_host_prepare":
        return this.fail("not_available", "Handled before command dispatch.");
      // Add a machine over SSH needs a real host (~/.ssh, ssh, Pen); only the serveSshConnect() scene answers it.
      case "ssh_hosts_list":
        if (this.sshScene !== null) return this.ok({ sshHosts: { hosts: [...this.sshScene.hosts] } });
        return this.fail("not_available", "Add a machine over SSH needs a real host.");
      case "ssh_connect":
        return this.sshConnect(frame);
      case "ssh_forget":
        return this.fail("not_available", "Add a machine over SSH needs a real host.");
      // The fake host does not advertise botProposals; proposals require a real host.
      case "list_bot_proposals":
      case "resolve_bot_proposal":
        return this.fail("not_available", "Bot proposals need a real host.");
      // A code join needs a real Pen node; only the serveCodeJoin() scene answers.
      case "code_join_start":
        this.codeJoinCalls.push({ ...frame });
        if (this.codeJoinScene === null) return this.fail("not_available", "Joining with a code needs a real host.");
        return this.ok({ codeJoinStarted: { joinId: "JJJJJJJJJJJJJJJJ", code: this.codeJoinScene.code, nodeId: this.codeJoinScene.nodeId } });
      case "code_join_finish": {
        this.codeJoinCalls.push({ ...frame });
        if (this.codeJoinScene === null) return this.fail("not_available", "Joining with a code needs a real host.");
        if (!frame.confirm) return this.ok({ codeJoinResult: { outcome: "cancelled" } });
        const outcome = this.codeJoinScene.outcome;
        if (outcome === "joined" && this.machineIdentity !== null) this.machineIdentity = { ...this.machineIdentity, machines: 2 };
        return this.ok({ codeJoinResult: outcome === "joined" ? { outcome, machines: 2 } : outcome === "failed" ? { outcome, message: "the other machine closed the session" } : { outcome } });
      }
      case "code_join_answer": {
        this.codeJoinCalls.push({ ...frame });
        if (this.codeJoinScene === null) return this.fail("not_available", "Joining with a code needs a real host.");
        const listed = this.codeJoinScene.waiting.some((r) => r.id === frame.id);
        this.codeJoinScene = { ...this.codeJoinScene, waiting: this.codeJoinScene.waiting.filter((r) => r.id !== frame.id) };
        queueMicrotask(() => { for (const subId of this.hostStatusSubs) this.emitHostStatus(subId); });
        return this.ok({ codeJoinAnswer: { id: frame.id, state: listed ? (frame.accept ? "accepted" : "declined") : "absent" } });
      }
      case "lan_lease": {
        this.lanLeaseCalls.push({ leaseId: frame.leaseId, release: frame.release });
        if (this.lanScene === null || this.lanScene.relayOnly) {
          return this.fail("not_available", "This machine does not open connections on this network (relay only).");
        }
        if (frame.release) this.lanScene.leases.delete(frame.leaseId);
        else this.lanScene.leases.add(frame.leaseId);
        queueMicrotask(() => { for (const subId of this.hostStatusSubs) this.emitHostStatus(subId); });
        return this.ok({ lanConnections: this.lanStatus() });
      }
      // Tailscale's peer list and the GOAT probes need a real host; only the serveTailnetPeers() scene answers.
      case "tailnet_peers_list":
        if (this.tailnetPeers !== null) {
          return this.ok({ tailnetPeers: { tailscale: this.tailnetPeers.tailscale, peers: this.tailnetPeers.peers.map((peer) => ({ ...peer })) } });
        }
        return this.fail("not_available", "Tailnet machines need a real host.");
      // The owner and machine name live in a real Pen node; only the serveMachineIdentity() scene answers them.
      case "identity_read":
        if (this.machineIdentity !== null) return this.ok({ identity: { ...this.machineIdentity } });
        return this.fail("not_available", "Owner and machine names need a real host.");
      case "identity_set":
        if (this.machineIdentity !== null) {
          this.machineIdentity = {
            ...this.machineIdentity,
            ...(frame.ownerName !== undefined ? { ownerName: frame.ownerName } : {}),
            ...(frame.machineName !== undefined ? { machineName: frame.machineName } : {}),
            needsConfirmation: false,
          };
          return this.ok({ identity: { ...this.machineIdentity } });
        }
        return this.fail("not_available", "Owner and machine names need a real host.");
      case "fork_thread": {
        const source = this.world.threads[frame.threadId];
        if (!source) return this.fail("thread_not_found", "No such thread.");
        if (source.card.sideChatOf) return this.fail("not_allowed", "A side chat cannot be forked.");
        let sliceLines: LogLine[];
        let sourceSeq: number;
        if (frame.runId !== undefined) {
          const endIdx = source.lines.findIndex((l) => l.type === "run.finished" && l.runId === frame.runId);
          if (endIdx < 0) {
            const started = source.lines.some((l) => l.type === "run.started" && l.runId === frame.runId);
            if (started) return this.fail("not_allowed", "Cannot fork from an in-progress run.");
            return this.fail("invalid_request", `No completed run ${frame.runId} found in thread.`);
          }
          const prefix = source.lines.slice(0, endIdx + 1);
          const deliveredInputIds = new Set<string>();
          for (const l of prefix) {
            if (l.type === "run.started") for (const id of l.inputIds) deliveredInputIds.add(id);
            else if (l.type === "input.delivered" && l.outcome === "accepted") deliveredInputIds.add(l.inputId);
          }
          sliceLines = prefix.filter((l) => l.type !== "input.accepted" || deliveredInputIds.has(l.inputId));
          sourceSeq = source.lines[endIdx]!.seq;
        } else {
          sliceLines = [...source.lines];
          sourceSeq = source.lines.at(-1)?.seq ?? 0;
        }
        const forkId = `fork-${++cardSeqCounter}`;
        const title = frame.title?.trim() || source.card.title;
        const baseRoot = source.card.workspace?.root ?? source.card.engine.cwd;
        const workspace = frame.worktree
          ? demoWorkspace(baseRoot, { type: "worktree", baseRef: source.card.workspace?.branch ?? "main" }, forkId)
          : source.card.workspace ?? null;
        const cwd = workspace?.worktreePath ?? effectiveThreadCwd(source.card);
        const lastAssistant = [...sliceLines]
          .reverse()
          .find((l) => l.type === "item.completed" && isKnownTurnItem(l.item) && l.item.type === "assistant_message");
        const latestAnswerExcerpt =
          lastAssistant && lastAssistant.type === "item.completed" && isKnownTurnItem(lastAssistant.item) && lastAssistant.item.type === "assistant_message"
            ? lastAssistant.item.text.slice(0, 140)
            : source.card.latestAnswerExcerpt;
        const forkedFrom = { threadId: source.card.id, epoch: this.world.epoch, seq: sourceSeq, runId: frame.runId ?? null };
        const { effectiveCwd: _effectiveCwd, ...sourceCard } = source.card;
        const forkedCard: ThreadCard = {
          ...sourceCard,
          id: forkId,
          title,
          parent: frame.parent ? { threadId: frame.parent, byItemId: "fork" } : null,
          engine: { ...source.card.engine },
          ...(cwd === null ? {} : { effectiveCwd: cwd }),
          engineRef: null,
          status: "idle",
          needsYou: null,
          latestAnswerExcerpt,
          archivedAt: null,
          workspace,
          forkedFrom,
          createdAt: now,
          updatedAt: now,
          epoch: this.world.epoch,
          appliedSeq: 1,
          cardSeq: ++cardSeqCounter,
        };
        delete forkedCard.activeRunId;
        delete forkedCard.activeRunStartedAt;
        delete forkedCard.pinnedAt;
        delete forkedCard.pinOrderKey;
        const created = line(1, now, { type: "thread.created", kind: forkedCard.kind, title, projectId: forkedCard.projectId, botId: forkedCard.botId, parent: forkedCard.parent, forkedFrom, engine: forkedCard.engine, followUpMode: forkedCard.followUpMode, ...(workspace ? { workspace } : {}) });
        this.world.threads[forkId] = { card: forkedCard, lines: [created] };
        for (const subId of this.cardSubs) this.emit({ type: "card_changed", subId, card: forkedCard });
        return this.ok({ threadId: forkId });
      }
      case "revert_checkpoint": {
        const t = this.world.threads[frame.threadId];
        if (!t) return this.fail("thread_not_found", "No such thread.");
        if (this.activeRun(t)) return this.fail("not_allowed", "Stop the current turn before rolling back.");
        if (frame.undo === true) {
          if (frame.turn !== undefined) return this.fail("invalid_request", "Cannot specify turn when undo is true.");
          const saved = this.checkpointUndo.get(frame.threadId);
          if (!saved) return this.fail("invalid_request", "No rollback snapshot available to undo.");
          this.checkpointUndo.delete(frame.threadId);
          const checkpointRevert: CheckpointRevertResult = {
            threadId: frame.threadId,
            restoredFiles: frame.restoreFiles,
            ...(frame.restoreFiles ? { restoredCommit: `undo-from-turn-${saved.turn}` } : {}),
            undoAvailable: false,
          };
          return this.ok({ checkpointRevert });
        }
        if (typeof frame.turn !== "number" || !Number.isInteger(frame.turn) || frame.turn < 0) {
          return this.fail("invalid_request", "turn must be a non-negative integer.");
        }
        if (frame.restoreFiles) this.checkpointUndo.set(frame.threadId, { turn: frame.turn });
        const checkpointRevert: CheckpointRevertResult = {
          threadId: frame.threadId,
          revertedToTurn: frame.turn,
          restoredFiles: frame.restoreFiles,
          ...(frame.restoreFiles ? { restoredCommit: `ckpt-turn-${frame.turn}` } : {}),
          undoAvailable: frame.restoreFiles,
        };
        return this.ok({ checkpointRevert });
      }
      case "merge_back":
        return this.fail("not_available", "Merge back is not available in this demo.");
      case "forget_machine":
      case "trust_machine":
        return this.fail("not_available", "Remote machines are not available in this demo.");
      case "link_thread_pull_request": {
        const t = this.world.threads[frame.threadId];
        if (!t) return this.fail("thread_not_found", "No such thread.");
        const existing = this.linkedPullRequests.get(frame.threadId) ?? [];
        const matches = (entry: import("@goat2/contracts-rs").PullRequestSummary) =>
          entry.host.toLowerCase() === frame.pullRequest.host.toLowerCase() &&
          entry.repository.toLowerCase() === frame.pullRequest.repository.toLowerCase() &&
          entry.number === frame.pullRequest.number;
        const already = existing.find(matches);
        const summary: import("@goat2/contracts-rs").PullRequestSummary = already ?? {
          host: frame.pullRequest.host,
          repository: frame.pullRequest.repository,
          number: frame.pullRequest.number,
          url:
            frame.url ??
            `https://${frame.pullRequest.host}/${frame.pullRequest.repository}/pull/${frame.pullRequest.number}`,
          state: "open",
          title: `PR #${frame.pullRequest.number}`,
          headBranch: t.card.workspace?.branch ?? "main",
          baseBranch: "main",
          isDraft: false,
          updatedAt: now,
          syncedAt: now,
        };
        const next = already ? existing : [...existing, summary];
        this.linkedPullRequests.set(frame.threadId, next);
        return this.ok({
          threadPullRequest: {
            pullRequest: next[0] ?? null,
            pullRequests: next,
          },
        });
      }
      case "unlink_thread_pull_request": {
        const t = this.world.threads[frame.threadId];
        if (!t) return this.fail("thread_not_found", "No such thread.");
        const existing = this.linkedPullRequests.get(frame.threadId) ?? [];
        const next = existing.filter(
          (entry) =>
            !(
              entry.host.toLowerCase() === frame.pullRequest.host.toLowerCase() &&
              entry.repository.toLowerCase() === frame.pullRequest.repository.toLowerCase() &&
              entry.number === frame.pullRequest.number
            ),
        );
        this.linkedPullRequests.set(frame.threadId, next);
        return this.ok({
          threadPullRequest: {
            pullRequest: next[0] ?? null,
            ...(next.length > 0 ? { pullRequests: next } : {}),
          },
        });
      }
      case "watch_thread_pull_request":
        return this.fail("not_available", "Pull request watch toggle is not enabled yet.");
      case "thread_pull_request": {
        if (this.linkedPullRequests.has(frame.threadId)) {
          const list = this.linkedPullRequests.get(frame.threadId) ?? [];
          return this.ok({
            threadPullRequest: {
              pullRequest: list[0] ?? null,
              ...(list.length > 0 ? { pullRequests: list } : {}),
            },
          });
        }
        return this.fail("not_available", "Forge and Git actions are not available in this demo.");
      }
      case "git_status":
      case "vcs_refresh_upstream":
      case "git_run_action":
      case "git_pull":
      case "git_create_branch":
      case "git_checkout_branch":
      case "git_prepare_pull_request_thread":
      case "git_init":
      case "publish_repository":
      case "git_delete_branch":
        return this.fail("not_available", "Forge and Git actions are not available in this demo.");
      case "pull_request_list": {
        const scene = this.world.forgePullRequests;
        if (!scene) return this.fail("not_available", "Forge and Git actions are not available in this demo.");
        if (scene.error) return { type: "command_result", ok: false, error: scene.error };
        if (scene.cwd && frame.cwd !== scene.cwd) {
          return {
            type: "command_result",
            ok: false,
            error: {
              code: "failed_precondition",
              reason: "no_repository",
              message: "No git forge remote configured for this workspace.",
              retryable: false,
            },
          };
        }
        if (frame.cursor) return this.fail("not_available", "This list filter is not available in this demo.");
        if (frame.involvement !== "all" && !scene.authoredNumbers && !scene.reviewingNumbers) {
          return this.fail("not_available", "This list filter is not available in this demo.");
        }
        const key = `${scene.host.toLowerCase()}/${scene.repository.toLowerCase()}`;
        let scopeId = this.forgeScopes.get(key);
        if (!scopeId) { scopeId = `fake:${(++nextFakeForgeScope).toString(16).padStart(8, "0")}`; this.forgeScopes.set(key, scopeId); }
        const query = frame.query?.trim().toLowerCase() ?? "";
        const scopedItems =
          frame.involvement === "authored"
            ? scene.items.filter((item) => scene.authoredNumbers?.includes(item.number) ?? false)
            : frame.involvement === "reviewing"
              ? scene.items.filter((item) => scene.reviewingNumbers?.includes(item.number) ?? false)
              : scene.items;
        const matches = scopedItems.filter((item) => (!query || item.title.toLowerCase().includes(query) || String(item.number).includes(query)) && (frame.state === "all" || item.state === frame.state) && (frame.author === undefined || item.author?.login.toLowerCase() === frame.author.toLowerCase()) && (frame.draft === undefined || item.isDraft === frame.draft));
        return this.ok({ pullRequestList: { scopeId, host: scene.host, repository: scene.repository, items: matches.slice(0, frame.limit), truncated: matches.length > frame.limit, continues: false } });
      }
      case "pull_request_search": {
        const scene = this.world.forgePullRequests;
        if (!scene) return this.fail("not_available", "Forge and Git actions are not available in this demo.");
        if (scene.error) return { type: "command_result", ok: false, error: scene.error };
        if (frame.cursor) return this.fail("not_available", "This search page is not available in this demo.");
        const text = frame.query?.trim().toLowerCase() ?? "";
        const relationNumbers = frame.relation === "authored" ? scene.authoredNumbers : frame.relation === "review-requested" ? scene.reviewingNumbers : undefined;
        const matches = scene.items.filter((item) => (!relationNumbers || relationNumbers.includes(item.number)) &&
          (!text || item.title.toLowerCase().includes(text)) && (frame.state === "all" || item.state === frame.state));
        const query = ["is:pr", frame.state === "all" ? "" : `is:${frame.state}`, frame.relation === "all" ? "" : `${frame.relation}:demo`, text ? JSON.stringify(text) : ""].filter(Boolean).join(" ");
        return this.ok({ pullRequestSearch: { scopeId: "fake:search", host: scene.host, query, items: matches.slice(0, frame.limit), truncated: matches.length > frame.limit } });
      }
      case "pull_request_get": {
        const scene = this.world.forgePullRequests;
        if (!scene) return this.fail("not_available", "Forge and Git actions are not available in this demo.");
        if (scene.error) return { type: "command_result", ok: false, error: scene.error };
        const item = scene.items.find((pr) => pr.host === frame.pullRequest.host && pr.repository === frame.pullRequest.repository && pr.number === frame.pullRequest.number);
        if (!item) return { type: "command_result", ok: false, error: { code: "not_found", reason: "not_found", message: "Pull request not found.", retryable: false } };
        const detail = frame.includeDetail ? scene.details?.[item.number] : undefined;
        return this.ok({ pullRequest: item, ...(detail ? { pullRequestDetail: detail } : {}) });
      }
      case "pull_request_label_candidates": {
        const scene = this.world.forgePullRequests;
        const candidates = scene?.labels?.[frame.pullRequest.number];
        if (!candidates) return this.fail("not_available", "Forge and Git actions are not available in this demo.");
        return this.ok({ pullRequestLabelCandidates: { candidates: [...candidates], truncated: false } });
      }
      case "pull_request_timeline": {
        const scene = this.world.forgePullRequests;
        const timeline = scene?.timelines?.[frame.pullRequest.number];
        if (!timeline) return this.fail("not_available", "Forge and Git actions are not available in this demo.");
        return this.ok({ pullRequestTimeline: timeline });
      }
      case "forge_providers":
        if (this.world.forgePullRequests) return this.ok({ forgeProviders: [] });
        return this.fail("not_available", "Forge and Git actions are not available in this demo.");
      case "pull_request_capabilities": {
        const scene = this.world.forgePullRequests;
        if (!scene) return this.fail("not_available", "Capabilities are unavailable in this demo.");
        const editable = scene.baseBranches?.[frame.pullRequest.number] !== undefined;
        const timeline = !!scene.timelines?.[frame.pullRequest.number];
        const viewed = !!scene.viewedFiles?.[frame.pullRequest.number];
        const queueActions: ("enqueue-merge-queue" | "dequeue-merge-queue")[] = scene.details?.[frame.pullRequest.number]?.mergeQueue ? ["enqueue-merge-queue", "dequeue-merge-queue"] : [];
        const assignees = !!scene.assignees;
        const milestone = !!scene.milestones;
        return this.ok({ pullRequestCapabilities: { capabilities: { diff: !!scene.diffs?.[frame.pullRequest.number] || viewed, comment: timeline, ...(timeline ? { deleteComment: true } : {}), actions: ["cancel-workflow-run", "approve-deployment", "reject-deployment", ...(timeline ? ["dismiss-review" as const] : []), "rerun-failed-checks", "rerun-all-checks", "dispatch-workflow", ...queueActions, ...(editable ? ["approve-workflows" as const] : [])], edit: { changeRequest: editable, comment: false, maintainerEdits: editable }, mergeMethods: [], search: false, ...(viewed ? { viewedFiles: "host" as const } : {}), workflowRuns: true, ...(assignees ? { labels: false, assignees: true } : {}), ...(milestone ? { milestone: true } : {}), review: { inlineComment: false, reply: false, resolve: false, verdicts: [] }, reviewers: { request: false, listCandidates: false } }, viewerPermissions: { actions: ["cancel-workflow-run", "approve-deployment", "reject-deployment", ...(timeline ? ["dismiss-review" as const] : []), "rerun-failed-checks", "rerun-all-checks", "dispatch-workflow", ...queueActions, ...(editable ? ["approve-workflows" as const] : [])], editChangeRequest: editable, maintainerEdits: editable, comment: timeline, resolve: false, verdicts: [], requestReviewers: false, ...(assignees ? { assignees: true } : {}), ...(milestone ? { milestone: true } : {}) } } } as unknown as CommandValue);
      }
      case "pull_request_update_comment": {
        const timelines = this.world.forgePullRequests?.timelines;
        const timeline = timelines?.[frame.pullRequest.number];
        const { commentId, kind } = frame.input;
        if (!timelines || !timeline || (kind !== "delete-issue-comment" && kind !== "delete-review-comment")) return this.fail("not_available", "This operation is not available in this demo.");
        const comment = timeline.comments.find((item) => item.id === commentId && item.canEdit === true && item.kind === (kind === "delete-issue-comment" ? "issue-comment" : "review-comment")) ?? (kind === "delete-review-comment" ? timeline.reviewThreads.flatMap((thread) => thread.comments).find((item) => item.id === commentId && item.canEdit === true) : undefined);
        if (!comment) return this.fail("not_available", "Comment is not available in this demo.");
        const reviewThreads = timeline.reviewThreads.map((thread) => ({ ...thread, comments: thread.comments.filter((item) => item.id !== commentId) })).filter((thread) => thread.comments.length > 0);
        timelines[frame.pullRequest.number] = { ...timeline, reviewThreads, comments: timeline.comments.filter((item) => item.id !== commentId), commentCount: Math.max(0, timeline.commentCount - 1) };
        return this.ok({});
      }
      case "pull_request_check_log": {
        if (this.world.forgePullRequests && frame.pullRequest.number === 7704 && frame.checkUrl === "https://github.com/goat-si/goat/actions/runs/91021/job/42") {
          return this.ok({ pullRequestCheckLog: { log: "GitHub returned no log for this job; it concluded failure.\nTest failed\nA snapshot needs updating.\nsrc/PullsScreen.test.tsx:42 failure: Snapshot does not match", detail: null } });
        }
        return this.fail("not_available", "Forge and Git actions are not available in this demo.");
      }
      case "issue_get": {
        const issue = this.world.forgePullRequests?.issues?.find((item) => item.host.toLowerCase() === frame.issue.host.toLowerCase() && item.repository.toLowerCase() === frame.issue.repository.toLowerCase() && item.number === frame.issue.number);
        return issue ? this.ok({ issue }) : this.fail("not_available", "Forge and Git actions are not available in this demo.");
      }
      case "issue_comments": {
        const scene = this.world.forgePullRequests;
        const issue = scene?.issues?.find((item) => item.number === frame.issue.number && item.host.toLowerCase() === frame.issue.host.toLowerCase() && item.repository.toLowerCase() === frame.issue.repository.toLowerCase());
        const comments = scene?.issueComments?.[frame.issue.number];
        if (!issue || !comments || (frame.page !== 0 && frame.page !== 1)) return this.fail("not_available", "Issue comments are not available in this demo.");
        return this.ok({ issueComments: comments });
      }
      case "issue_search": {
        const scene = this.world.forgePullRequests;
        if (!scene?.issues || (scene.cwd && scene.cwd !== frame.cwd)) return this.fail("not_available", "Issue search is not available in this demo.");
        const input = frame.input;
        if (input.createdSince && (input.expectedAccountId !== "demo-viewer" || input.expectedHost?.toLowerCase() !== scene.host.toLowerCase() || input.expectedRepository?.toLowerCase() !== scene.repository.toLowerCase())) return this.fail("not_allowed", "The signed-in account or repository changed.");
        const items = scene.issues.filter((issue) => input.createdSince ? Date.parse(this.demoIssueCreationTimes.get(issue.number) ?? "") >= Date.parse(input.createdSince) : issue.state === input.state && (!input.query || `${issue.title} ${issue.body}`.toLowerCase().includes(input.query.toLowerCase())) && input.labels.every((label) => issue.labels.some((item) => item.name.toLowerCase() === label.toLowerCase())) && (!input.assignedToMe || issue.assignees.some((item) => item.login === "jun")));
        if (input.createdSince) items.sort((a, b) => Date.parse(this.demoIssueCreationTimes.get(b.number) ?? "") - Date.parse(this.demoIssueCreationTimes.get(a.number) ?? ""));
        const start = (input.page - 1) * 30 + (input.offset ?? 0);
        const rows = items.slice(start, input.page * 30).map(({ body: _body, bodyTruncated: _truncated, ...item }) => ({ ...item, updatedAt: this.opts.now() }));
        const hasMore = items.length > input.page * 30;
        return this.ok({ issueSearch: { items: rows, hasMore, incomplete: !!input.createdSince && rows.length === 0, ...(hasMore ? { nextPage: input.page + 1 } : {}) } });
      }
      case "issue_write": {
        const scene = this.world.forgePullRequests;
        if (!scene?.issues || frame.issue.host.toLowerCase() !== scene.host.toLowerCase() || frame.issue.repository.toLowerCase() !== scene.repository.toLowerCase()) return this.fail("not_available", "This repository is unavailable in the demo.");
        const input = frame.input;
        if (input.kind === "capabilities") return this.ok({ issueWrite: { kind: "capabilities", accountId: "demo-viewer", create: true, comment: true, update: true, close: true, reopen: true, metadata: true } });
        if (frame.expectedAccountId !== "demo-viewer") return this.fail("not_allowed", "The signed-in account changed.");
        if (input.kind === "candidates") return this.ok({ issueWrite: { kind: "candidates", labels: ["bug", "providers"].filter((name) => !input.query || name.includes(input.query.toLowerCase())), assignees: ["jun"].filter((name) => !input.query || name.includes(input.query.toLowerCase())), truncated: false } });
        if (input.kind === "create") {
          const number = Math.max(0, ...scene.issues.map((issue) => issue.number)) + 1;
          const url = `https://${scene.host}/${scene.repository}/issues/${number}`;
          scene.issues.push({ host: scene.host, repository: scene.repository, number, url, title: input.title, body: input.body, state: "open", stateReason: null, commentCount: 0, author: null, labels: (input.labels ?? []).map((name) => ({ name, color: "6688aa" })), assignees: (input.assignees ?? []).map((login) => ({ login, name: null, avatarUrl: null })) });
          // Reconciliation compares with the real UI attempt clock, even in a frozen demo scene.
          this.demoIssueCreationTimes.set(number, new Date().toISOString());
          if (scene.issueComments) scene.issueComments[number] = { items: [], hasOlder: false, page: 1 };
          return this.ok({ issueWrite: { kind: "created", number, url } });
        }
        const index = scene.issues.findIndex((issue) => issue.number === frame.issue.number);
        const issue = scene.issues[index];
        if (!issue) return this.fail("not_available", "This issue is unavailable in the demo.");
        if (input.kind === "comment") {
          scene.issues[index] = { ...issue, commentCount: issue.commentCount + 1 };
          const current = scene.issueComments?.[issue.number];
          if (current && scene.issueComments) {
            const id = Math.max(0, ...current.items.map((item) => item.id)) + 1;
            const items = [...current.items, { id, url: `${issue.url}#issuecomment-${id}`, body: input.body, createdAt: this.opts.now(), author: { login: "jun", name: null, avatarUrl: null } }];
            scene.issueComments[issue.number] = { ...current, items: items.slice(-20), hasOlder: current.hasOlder || items.length > 20 };
          }
        }
        if (input.kind === "state") scene.issues[index] = { ...issue, state: input.state, stateReason: input.stateReason ?? null };
        if (input.kind === "update") scene.issues[index] = { ...issue, ...(input.title === undefined ? {} : { title: input.title }), ...(input.body === undefined ? {} : { body: input.body }), ...(input.labels === undefined ? {} : { labels: input.labels.map((name) => ({ name, color: "6688aa" })) }), ...(input.assignees === undefined ? {} : { assignees: input.assignees.map((login) => ({ login, name: null, avatarUrl: null })) }) };
        return this.ok({ issueWrite: { kind: "applied" } });
      }
      case "pull_request_workflow_runs": {
        if (!this.world.forgePullRequests) return this.fail("not_available", "Forge is not available in this demo.");
        if (frame.includeWorkflows) return this.ok({ pullRequestWorkflowRuns: { runs: [], jobs: [], truncated: false, workflows: [{ id: 11, name: "Deploy", inputs: [{ name: "target", description: "Target", type: "choice", required: true, options: ["staging", "production"] }, { name: "dry_run", description: "Dry run", type: "boolean", required: false, defaultValue: "false" }] }] } });
        return this.ok({ pullRequestWorkflowRuns: frame.runId === undefined ? { runs: [{ id: 1, name: "CI", runNumber: 42, attempt: 1, status: "in_progress", conclusion: null, event: "pull_request", startedAt: "2026-12-07T10:00:00Z", updatedAt: "2026-12-07T10:03:00Z", url: `https://${frame.pullRequest.host}/${frame.pullRequest.repository}/actions/runs/1` }], jobs: [], truncated: false } : { runs: [], truncated: false, jobs: [{ id: 2, name: "Build and test", status: "in_progress", conclusion: null, startedAt: "2026-12-07T10:00:00Z", completedAt: null }] } });
      }
      case "pull_request_deployments": {
        const headSha = this.world.forgePullRequests?.details?.[frame.pullRequest.number]?.headSha;
        if (!headSha) return this.fail("not_available", "Forge is not available in this demo.");
        return this.ok({ pullRequestDeployments: { headSha, deployments: [{ id: 101, environment: "preview", state: "success", environmentUrl: "https://example.com/preview" }], pendingReviews: this.reviewedDeployments.has(frame.pullRequest.number) ? [] : [{ runId: 1, environments: [{ id: 42, name: "production" }], canApprove: true }], truncated: false } });
      }
      case "pull_request_run_action": {
        if (this.world.forgePullRequests && frame.input.action === "dispatch-workflow" && frame.input.workflowId === 11 && frame.input.headSha === this.world.forgePullRequests.details?.[frame.pullRequest.number]?.headSha) return this.ok({});
        if ((frame.input.action === "approve-deployment" || frame.input.action === "reject-deployment") && frame.input.headSha && this.world.forgePullRequests?.details?.[frame.pullRequest.number]?.headSha === frame.input.headSha && frame.input.runId === 1 && frame.input.environmentIds?.length === 1 && frame.input.environmentIds[0] === 42) { this.reviewedDeployments.add(frame.pullRequest.number); return this.ok({}); }
        if (this.world.forgePullRequests && frame.input.action === "cancel-workflow-run" && frame.input.runId === 1) return this.ok({});
        if (frame.input.action === "dismiss-review") {
          const timelines = this.world.forgePullRequests?.timelines;
          const timeline = timelines?.[frame.pullRequest.number];
          if (!timelines || !timeline || !frame.input.reviewId || !frame.input.message?.trim() || frame.input.message.length > 1024) return this.fail("not_available", "This operation is not available in this demo.");
          const review = timeline.comments.find((item) => item.id === frame.input.reviewId && item.kind === "review" && (item.reviewState === "APPROVED" || item.reviewState === "CHANGES_REQUESTED"));
          if (!review) return this.fail("not_available", "Review is not available in this demo.");
          timelines[frame.pullRequest.number] = { ...timeline, comments: timeline.comments.map((item) => item.id === review.id ? { ...item, reviewState: "DISMISSED" } : item) };
          return this.ok({});
        }
        if ((frame.input.action === "rerun-all-checks" || frame.input.action === "rerun-failed-checks") && frame.input.headSha && this.world.forgePullRequests?.details?.[frame.pullRequest.number]?.headSha === frame.input.headSha) return this.ok({});
        if ((frame.input.action === "enqueue-merge-queue" || frame.input.action === "dequeue-merge-queue") && frame.input.headSha) {
          const details = this.world.forgePullRequests?.details;
          const detail = details?.[frame.pullRequest.number];
          if (details && detail?.mergeQueue?.enabled && detail.headSha === frame.input.headSha) {
            const queue = detail.mergeQueue;
            const enqueue = frame.input.action === "enqueue-merge-queue";
            if ((enqueue && !queue.autoMergeAllowed && queue.entryState === null) || (!enqueue && queue.entryState !== null)) {
              details[frame.pullRequest.number] = { ...detail, mergeQueue: { ...queue, entryState: enqueue ? "QUEUED" : null } };
              return this.ok({});
            }
          }
        }

        return this.fail("not_available", "Forge and Git actions are not available in this demo.");
      }
      case "pull_request_viewed_files": {
        const viewed = this.world.forgePullRequests?.viewedFiles?.[frame.pullRequest.number];
        if (!viewed) return this.fail("not_available", "Viewed files are unavailable in this demo.");
        return this.ok({ pullRequestViewedFiles: viewed });
      }
      case "pull_request_set_file_viewed": {
        const views = this.world.forgePullRequests?.viewedFiles;
        const viewed = views?.[frame.pullRequest.number];
        if (!views || !viewed || !viewed.files.some((file) => file.path === frame.input.path)) return this.fail("not_available", "File is unavailable in this demo.");
        views[frame.pullRequest.number] = { ...viewed, files: viewed.files.map((file) => file.path === frame.input.path ? { ...file, state: frame.input.viewed ? "viewed" : "unviewed" } : file) };
        return this.ok({});
      }
      case "pull_request_diff": {
        const diff = this.world.forgePullRequests?.diffs?.[frame.pullRequest.number];
        if (!diff) return this.fail("not_available", "Diff is unavailable in this demo.");
        return this.ok({ pullRequestDiff: diff });
      }
      case "pull_request_base_candidates": {
        const candidates = this.world.forgePullRequests?.baseBranches?.[frame.pullRequest.number];
        if (!candidates) return this.fail("not_available", "Base branches are unavailable in this demo.");
        return this.ok({ pullRequestBaseCandidates: candidates });
      }
      case "pull_request_update": {
        const scene = this.world.forgePullRequests;
        const details = scene?.details;
        const detail = details?.[frame.pullRequest.number];
        const index = scene?.items.findIndex((item) => item.host === frame.pullRequest.host && item.repository === frame.pullRequest.repository && item.number === frame.pullRequest.number) ?? -1;
        if (!scene || !details || !detail || index < 0 || !scene.baseBranches?.[frame.pullRequest.number]) return this.fail("not_available", "Pull request editing is unavailable in this demo.");
        if (frame.input.baseRefName !== undefined) {
          if (!scene.baseBranches[frame.pullRequest.number]?.includes(frame.input.baseRefName)) return this.fail("invalid_request", "Unknown base branch.");
          const summary = { ...detail.summary, baseBranch: frame.input.baseRefName };
          scene.items[index] = summary;
          details[frame.pullRequest.number] = { ...detail, summary };
        } else if (frame.input.maintainerCanModify !== undefined && detail.canEditMaintainerEdits) {
          details[frame.pullRequest.number] = { ...detail, maintainerCanModify: frame.input.maintainerCanModify };
        } else return this.fail("not_available", "This edit is unavailable in the demo.");
        return this.ok({});
      }
      case "forge_github_app":
        return this.ok({
          forgeGithubApp: {
            configured: false,
            unavailableReason: "GitHub App sign-in is not available in this demo.",
            hosts: [],
          },
        });
      case "thread_pull_request":
      case "pull_request_comment":
      case "pull_request_submit_review":
      case "pull_request_reply_thread":
      case "pull_request_set_thread_resolution":
      case "pull_request_set_reaction":
      case "pull_request_request_reviewers":
      case "pull_request_set_labels":
      case "pull_request_set_assignees":
      case "pull_request_assignee_candidates":
      case "pull_request_milestone_candidates":
      case "pull_request_set_milestone":
      case "pull_request_reviewer_candidates":
      case "pull_request_diff_file_contents":
      case "pull_request_linked_threads":
        return this.fail("not_available", "Forge and Git actions are not available in this demo.");
      case "respond_worktree_cleanup_preview": {
        if (!this.cleanupServed) return this.fail("not_available", "storage cleanup is not available on this host yet");
        // v1 respondWorktreeCleanupPreview: seen starts the one-day wait (none when confirmation is required), confirm runs it.
        const report = this.cleanupReport;
        const preview = report?.worktreePreview;
        if (!report || !preview || preview.id !== frame.previewId) return { type: "command_result", ok: false, error: { code: "conflict", reason: "preview_changed", message: "The cleanup preview changed.", retryable: false } };
        if (frame.response === "seen") {
          const seenAt = preview.seenAt ?? this.opts.now();
          this.cleanupReport = { ...report, worktreePreview: { ...preview, seenAt, activatesAt: preview.requiresConfirmation ? null : new Date(Date.parse(seenAt) + 86_400_000).toISOString() } };
          for (const subId of this.cleanupSubs) this.emitCleanup(subId);
        } else if (this.cleanupRunsServed && frame.background) {
          // One run at a time: a confirm during a run joins it.
          if (this.cleanupRun?.state !== "running") {
            const number = ++this.cleanupRunSeq;
            this.cleanupRun = { runId: `run-demo-${number}`, number, state: "running", trigger: "manual", startedAt: this.opts.now(), checked: 0, total: preview.plannedCount, counts: { removed: 0, kept: 0, failed: 0 } };
            for (const subId of this.cleanupSubs) this.emitCleanup(subId);
            if (!this.cleanupRunHeld) this.schedule(() => this.finishCleanupRun());
          }
          return this.ok({ storageCleanupReport: report, ...(this.cleanupRun ? { storageCleanupRun: this.cleanupRun } : {}) });
        } else {
          this.clearCleanupPreview();
        }
        return this.ok({});
      }
      // Workspace search (P3-F): names from the demo tree; the demo files have no contents, so no lines match.
      case "workspace_search_entries":
        return this.ok({ workspaceSearchEntries: demoSearchEntries(frame.input.query, Number(frame.input.limit), frame.input.kind) });
      case "workspace_search_contents":
        return this.ok({ workspaceSearchContents: { matches: [], truncated: false } });
      case "list_worktrees": {
        const inventory = this.worktreeInventory;
        if (!inventory) return this.fail("not_available", "Worktree inventory is not available on this host yet.");
        if (frame.repo !== undefined && frame.repo !== "/demo/project") return this.fail("invalid_request", "Unknown repository.");
        const worktrees = inventory.worktrees.filter(row => frame.repo === undefined || row.repository === frame.repo);
        const paths = new Set(worktrees.map(row => row.path));
        return this.ok({ worktreeInventory: { ...inventory, worktrees, snapshots: inventory.snapshots.filter(snapshot => frame.repo === undefined || paths.has(snapshot.worktreePath)) } });
      }
      case "remove_worktree": {
        if (!this.worktreeInventory || !this.worktreeRemovalAvailable) return this.fail("not_available", "Worktree removal is not available on this host yet.");
        const result = fakeRemoveWorktree(this.worktreeInventory, frame);
        return "error" in result ? { type: "command_result", ok: false, error: result.error } : this.ok({ worktreeRemoval: result.value });
      }
      case "get_thread_workspace_status": {
        const card = this.world.threads[frame.threadId]?.card;
        const path = card?.workspace?.worktreePath;
        if (!this.world.workspaceRestoreScene || !path) return this.fail("not_available", "Worktree restore is not available.");
        const branch = card.workspace?.branch ?? "topic";
        const snapshot = { threadId: frame.threadId, worktreePath: path, branch, baseRef: "main", headSha: "abc", snapshotRef: "refs/goat/snapshots/demo", snapshotSha: "def", createdAt: now, reason: "cleanup" };
        return this.ok({ threadWorkspaceStatus: { threadId: frame.threadId, state: this.restoredWorktrees.has(frame.threadId) ? "present" : "cleaned", worktreePath: path, branch, snapshot } });
      }
      case "restore_thread_workspace": {
        const inventoryRow = this.worktreeInventory?.worktrees.find(row => row.missing && row.threads.some(thread => thread.threadId === frame.threadId));
        if (inventoryRow && inventoryRow.branch !== null) {
          inventoryRow.missing = false;
          const snapshot = this.worktreeInventory?.snapshots.find(item => item.threadId === frame.threadId);
          if (snapshot) snapshot.restoredAt = now;
          return this.ok({ threadWorkspaceRestore: { threadId: frame.threadId, worktreePath: inventoryRow.path, branch: inventoryRow.branch, headSha: "abc123", restoredFrom: snapshot ? "snapshot" : "branch", setupScript: "none" } });
        }
        const card = this.world.threads[frame.threadId]?.card;
        const path = card?.workspace?.worktreePath;
        if (!this.world.workspaceRestoreScene || !path) return this.fail("not_available", "Worktree restore is not available.");
        if (frame.threadId === "t-copy") return { type: "command_result", ok: false, error: { code: "conflict", reason: "snapshot_conflict", message: "Snapshot conflicts with the current worktree.", retryable: false } };
        this.restoredWorktrees.add(frame.threadId);
        return this.ok({ threadWorkspaceRestore: { threadId: frame.threadId, worktreePath: path, branch: card.workspace?.branch ?? "topic", headSha: "abc", restoredFrom: "snapshot", setupScript: "none" } });
      }
      case "run_storage_cleanup":
        return this.fail("not_available", "storage cleanup is not available on this host yet");
      case "create_phone_invite":
        if (!this.phonesServed) return this.fail("not_available", "Phones are not available in this demo.");
        this.phoneInviteCalls += 1;
        if (!this.phoneRelay && (this.lanScene === null || !/:\d+$/.test(this.lanStatus().direct))) {
          return this.fail("not_available", "this machine has no relay a phone may dial and no private or Tailscale address");
        }
        this.phoneInvite = { inviteId: `demo-invite-${String(++this.phoneSeq).padStart(4, "0")}`, qr: "goat-pair-demo", expiresAt: new Date(Date.now() + 600_000).toISOString() };
        return this.ok({ phoneInvite: this.phoneInvite });
      case "answer_phone_pairing":
        if (!this.phonesServed) return this.fail("not_available", "Phones are not available in this demo.");
        {
          const pairing = this.phonePairings.get(frame.pairingId);
          if (!pairing) return this.unavailable("pairing_not_found", "not_found", "No such pairing waits.");
          if (frame.accept) this.phoneList.push({ id: this.phoneId("phone"), name: pairing.name, platform: pairing.platform, pairedAt: this.opts.now(), connected: true });
          this.endPairing(frame.pairingId, frame.accept ? "accepted" : "declined");
          if (frame.accept) this.emitPhones();
          return this.ok();
        }
      case "create_attachment_upload_url":
        if (this.uploadScene) {
          if (frame.threadId !== undefined && !this.world.threads[frame.threadId]) return this.fail("thread_not_found", "No such thread.");
          const token = `demo-${++this.uploadSeq}`;
          const attachmentId = `upload-${this.uploadSeq}`;
          const expiresAt = Date.parse(this.opts.now()) + ATTACHMENT_UPLOAD_URL_TTL_MS;
          this.uploads.set(token, { threadId: frame.threadId ?? null, draft: frame.threadId === undefined, attachment: frame.attachment, attachmentId, expiresAt });
          return this.ok({ attachmentUpload: { attachmentId, relativeUrl: `/api/attachments/upload/${token}`, expiresAt } });
        }
        return this.fail("not_available", "Attachment uploads are not available in this demo.");
      case "list_computer_use_apps": {
        if (this.computerUseAppsByThread === null) {
          return this.fail("not_available", "Computer use apps are not available in this demo.");
        }
        if (!this.world.threads[frame.threadId]) {
          return this.unavailable("thread_not_found", "not_found", "No such thread.");
        }
        const apps = [...(this.computerUseAppsByThread.get(frame.threadId) ?? [])].sort().map((app) => ({ app }));
        return this.ok({ computerUseApps: { threadId: frame.threadId, apps } });
      }
      case "list_desktop_apps": {
        if (this.desktopAppsListing === null) {
          return this.fail("not_available", "Desktop apps listing is not available in this demo.");
        }
        const allowed = frame.threadId ? new Set((this.computerUseAppsByThread?.get(frame.threadId) ?? []).map((a) => a.toLowerCase())) : new Set<string>();
        const apps = this.desktopAppsListing.apps.map((app) => ({
          ...app,
          alwaysAllowed: app.alwaysAllowed || allowed.has(app.id.toLowerCase()) || allowed.has(app.name.toLowerCase()),
        }));
        return this.ok({
          desktopApps: {
            ...this.desktopAppsListing,
            ...(frame.threadId !== undefined ? { threadId: frame.threadId } : {}),
            apps,
          },
        });
      }
      case "revoke_computer_use_app": {
        if (this.computerUseAppsByThread === null) {
          return this.fail("not_available", "Computer use apps are not available in this demo.");
        }
        if (!this.world.threads[frame.threadId]) {
          return this.unavailable("thread_not_found", "not_found", "No such thread.");
        }
        const remaining = (this.computerUseAppsByThread.get(frame.threadId) ?? []).filter((app) => app !== frame.app).sort();
        this.computerUseAppsByThread.set(frame.threadId, remaining);
        return this.ok({ computerUseApps: { threadId: frame.threadId, apps: remaining.map((app) => ({ app })) } });
      }
      case "device_settings":
        // Settings > Devices on another machine: the demo has none.
        return this.fail("not_available", "device settings are not available in the demo");
      case "list_bots":
        // Settings > Bots & Channels on another machine: the demo has none.
        return this.fail("not_available", "another machine's bots are not available in the demo");
      case "fleet_routing":
        // Fleet > Routing's Remote MCP Connect on another machine: the demo has none.
        return this.fail("not_available", "another machine's Remote MCP Connect is not available in the demo");
      case "computer_use_permissions":
        if (this.computerUsePermissionsFixture !== null) {
          return this.ok({ computerUsePermissions: this.computerUsePermissionsFixture });
        }
        return this.fail("not_available", "Computer use permissions are not available in this demo.");
      case "live_view_take_control":
      case "live_view_release_control":
        return this.fail("not_available", "Live view control is not available in this demo.");
      case "cancel_phone_invite":
        if (!this.phonesServed) return this.fail("not_available", "Phones are not available in this demo.");
        if (this.phoneInvite?.inviteId === frame.inviteId) {
          this.phoneInvite = null;
          for (const [pairingId, pairing] of this.phonePairings) if (pairing.inviteId === frame.inviteId) this.endPairing(pairingId, "expired");
        }
        return this.ok();
      case "remove_phones":
        if (!this.phonesServed) return this.fail("not_available", "Phones are not available in this demo.");
        this.phoneList = this.phoneList.filter((p) => !frame.phoneIds.includes(p.id));
        this.emitPhones();
        return this.ok();
      case "browse_directory": {
        if (frame.machine) {
          const refused = this.remoteAddProjectRefusal(frame.machine.nodeId, frame.machine.name);
          if (refused) return refused;
          const listing = this.world.machineBrowse?.[frame.machine.nodeId]?.[frame.partialPath];
          if (listing) return this.ok({ directoryBrowse: listing });
          return { type: "command_result", ok: false, error: { code: "not_found", reason: "path_missing", message: "The folder does not exist.", retryable: false } };
        }
        const error = this.browseErrors[frame.partialPath];
        if (error) return { type: "command_result", ok: false, error };
        const directoryBrowse = this.browseDirectories[frame.partialPath];
        if (directoryBrowse) return this.ok({ directoryBrowse });
        return this.fail("not_available", "Browsing the host's folders is not available in this demo.");
      }
      case "open_machine":
      case "set_machine_interest":
        return frame.machine.nodeId === "demo-local"
          ? this.ok()
          : this.fail("not_available", "This machine is not available in the demo.");
      case "set_machine_enabled":
      case "retry_machine": {
        const snapshot = this.fleetOverride;
        const index = snapshot?.machines.findIndex((m) => m.status.machine.nodeId === frame.machine.nodeId) ?? -1;
        const machine = index > 0 ? snapshot?.machines[index] : undefined;
        const status = machine?.status;
        const blocked = snapshot?.alerts?.some((a) => a.kind === "identity" && a.machine.nodeId === frame.machine.nodeId);
        if (!snapshot || !machine || !status || blocked || (frame.type === "set_machine_enabled" ? status.enabled === undefined : status.link === undefined || status.enabled === false)) {
          return this.fail("not_available", "This machine setting is not available in the demo.");
        }
        const link = status.link === undefined ? undefined : { phase: frame.type === "set_machine_enabled" && !frame.enabled ? "idle" : "reconnecting" };
        const nextStatus = { ...status, ...(frame.type === "set_machine_enabled" ? { enabled: frame.enabled } : {}), ...(link === undefined ? {} : { link }) };
        this.showFleetSnapshot({ ...snapshot, machines: snapshot.machines.map((m, i) => i === index ? { ...m, status: nextStatus } : m) });
        return this.ok();
      }
      case "terminal_open_tui":
        return this.openTui(frame);
      case "terminal_list":
        return this.ok({ threadId: frame.threadId, terminals: this.terminals.list(frame.threadId) });
      case "terminal_close":
        return this.terminals.close(frame.terminalId) ? this.ok({ accepted: true })
          : this.unavailable("terminal_not_found", "not_found", "No such terminal.");
      case "terminal_clear":
        // goat2-host clear: accepted for a terminal it owns, live or ended; one it removed (closed or restarted) or never
        // had is herdr-core's not_found, answered invalid_request.
        return this.terminals.clear(frame.terminalId) ? this.ok({ accepted: true })
          : this.fail("invalid_request", `no terminal ${frame.terminalId}`);
      case "terminal_restart": {
        if (!frame.cols || !frame.rows) return this.fail("invalid_request", "cols and rows must be at least 1");
        if ([...this.tuiTerminals.values()].includes(frame.terminalId)) {
          return this.fail("not_allowed", `terminal ${frame.terminalId} is a session's terminal hand-off; close it and open the session again`);
        }
        const terminal = this.terminals.restart(frame.terminalId, frame.cols, frame.rows);
        return terminal ? this.ok({ threadId: terminal.threadId, terminal })
          : this.fail("invalid_request", `no terminal ${frame.terminalId}`);
      }
      case "list_refs": {
        const { reqId: _reqId, clientRequestId: _clientRequestId, type: _type, machine, ...input } = frame;
        if (!frame.cwd.startsWith("/")) return this.fail("invalid_request", "cwd must be an absolute path");
        const repo = machine ? this.world.remoteRefs?.[machine.nodeId]?.[frame.cwd] : this.world.refs?.[frame.cwd];
        return this.ok({ listRefs: listFakeRefs(repo, input) });
      }
      case "search_threads": {
        // As goat2-host (search/ws.rs): v1's query bounds (2..=200 once trimmed) and limit 1..=50.
        const chars = [...frame.query.trim()].length;
        if (chars < 2 || chars > 200) return this.fail("invalid_request", "query must be 2 to 200 characters");
        if (frame.limit !== undefined && (frame.limit < 1 || frame.limit > 50)) return this.fail("invalid_request", "limit must be 1 to 50");
        return this.ok({ searchThreads: searchFakeThreads(Object.values(this.world.threads), frame) });
      }
      case "locate_thread":
        // The demo is one machine: a thread is here or nowhere (goat2-host ws/locate_thread.rs asks linked machines).
        return this.ok({ threadLocation: { threadId: frame.threadId, outcome: this.world.threads[frame.threadId] ? "local" : "not_found" } });
      case "send_input": {
        const t = this.world.threads[frame.threadId];
        if (!t) return this.fail("thread_not_found", "No such thread.");
        const unbound = this.bindUploads(frame.threadId, frame.attachments);
        if (unbound) return unbound;
        if (this.tuiHolds(t.card.id)) return this.fail("not_allowed", TUI_HOLDS);
        if (frame.workspaceStrategy !== undefined) {
          // As P5-W's host (goat2 ef82434, core/commands.rs): only a thread's first message chooses its workspace.
          if (t.card.workspace || t.lines.some((l) => l.type === "input.accepted")) return this.fail("not_allowed", "The workspace is chosen with a thread's first message; this thread already has one.");
          t.card.workspace = demoWorkspace(t.card.engine.cwd, frame.workspaceStrategy, t.card.id);
          const resolved = effectiveThreadCwd({ ...t.card, effectiveCwd: undefined });
          if (resolved) t.card.effectiveCwd = resolved;
          else delete t.card.effectiveCwd;
        }
        const inputId = `in-${frame.clientRequestId}`;
        // As the host: with no active run and nothing older waiting the input is admitted to start the next run
        // (startsRun); a person's input runs alone, so behind a run or a start in flight it waits in the queue.
        const startsRun = !this.activeRun(t) && !this.starts.has(t.card.id) && this.queued(t).length === 0;
        this.append(t, { type: "input.accepted", inputId, from: { kind: "user" }, mode: frame.mode, text: frame.text, clientRequestId: frame.clientRequestId, ...(frame.attachments ? { attachments: frame.attachments.map(({ blob, ...attachment }) => ({ ...attachment, ...(blob == null ? {} : { blob }) })) } : {}), ...(frame.contextRecords?.length ? { contextRecords: frame.contextRecords } : {}), ...(startsRun ? { startsRun: true as const } : {}) });
        if (startsRun) this.admitStart(t, inputId);
        // A send releases a held queue (host: Stop hold): the oldest waiting input runs first.
        else if (!this.activeRun(t) && !this.starts.has(t.card.id)) this.startDemoRun(t, [this.queued(t)[0]!]);
        else this.touch(t, {});
        return this.ok({ threadId: t.card.id, inputId });
      }
      case "resolve_request": {
        const t = this.world.threads[frame.threadId];
        if (!t) return this.fail("thread_not_found", "No such thread.");
        const open = this.openRequestIds(t);
        if (!open.has(frame.requestId)) return this.fail("request_not_found", "That request is no longer open.");
        // Check the answer against the waiting item's choices, as the engine would.
        const waiting = t.lines.flatMap((l) => (l.type === "item.completed" && isKnownTurnItem(l.item) && (l.item.type === "approval_request" || l.item.type === "user_input_request") && l.item.requestId === frame.requestId ? [l.item] : []))[0];
        if (waiting?.type === "approval_request") {
          const offered = waiting.options?.map((o) => o.decision) ?? ["accept", "decline"];
          if (!offered.includes(frame.outcome as never)) return this.fail("invalid_request", "That choice was not offered.");
        }
        if (waiting?.type === "user_input_request") {
          const missing = waiting.questions.filter((q) => q.required !== false && frame.answers?.[q.id] === undefined);
          // Like the host (actor.rs answer check): a question takes answered, or cancel / decline without answers.
          if (frame.outcome !== "cancel" && frame.outcome !== "decline" && (frame.outcome !== "answered" || missing.length)) return this.fail("invalid_request", "Answer the required questions.");
        }
        this.append(t, { type: "request.resolved", requestId: frame.requestId, outcome: frame.outcome, ...(frame.optionId ? { optionId: frame.optionId } : {}), ...(frame.text ? { text: frame.text } : {}), ...(frame.answers ? { answers: frame.answers } : {}) });
        if (frame.answers && typeof window !== "undefined") (window as unknown as { __goat2FakeAnswers?: unknown }).__goat2FakeAnswers = frame.answers; // tests read it
        const stillOpen = this.openRequestIds(t).size > 0;
        this.touch(t, { status: stillOpen ? "needs_you" : this.activeRun(t) ? "running" : "idle", needsYou: stillOpen ? t.card.needsYou : null });
        return this.ok({ threadId: t.card.id, requestId: frame.requestId });
      }
      case "work_stall_stop": {
        if (!this.botStallStopServed) return this.unavailable("not_available", "unavailable", "This host cannot stop stalled work.");
        for (const [botId, rows] of this.botWorkRows) {
          const i = rows.findIndex((r) => r.threadId === frame.threadId && r.state === "no_progress" && Date.parse(r.since) === Date.parse(frame.lastActivityAt));
          const w = this.world.threads[frame.threadId];
          if (i < 0 || !w) continue;
          // S2b: only that exact run, still the active one; a stale request stops nothing.
          if (w.card.activeRunId !== frame.runId) return this.unavailable("stall_not_found", "not_found", "This work is not stalled any more.");
          this.stopRun(w);
          const next = rows.map((r, j) => (j === i ? { ...r, state: "done", since: this.opts.now() } : r));
          this.botWorkRows.set(botId, next);
          this.stallStops.push({ threadId: frame.threadId, runId: frame.runId, lastActivityAt: frame.lastActivityAt });
          for (const sub of this.cardSubs) this.emit({ type: "bot_work_changed", subId: sub, botId, rows: next });
          return this.ok({});
        }
        return this.unavailable("stall_not_found", "not_found", "This work is not stalled any more.");
      }
      case "work_stall_wait": {
        for (const [botId, rows] of this.botWorkRows) {
          const i = rows.findIndex((r) => r.threadId === frame.threadId && r.state === "no_progress" && Date.parse(r.since) === Date.parse(frame.lastActivityAt));
          if (i < 0) continue;
          const next = rows.map((r, j) => (j === i ? { ...r, state: "working", since: this.opts.now() } : r));
          this.botWorkRows.set(botId, next);
          this.stallWaits.push({ threadId: frame.threadId, runId: frame.runId, lastActivityAt: frame.lastActivityAt });
          for (const sub of this.cardSubs) this.emit({ type: "bot_work_changed", subId: sub, botId, rows: next });
          return this.ok({});
        }
        return this.unavailable("stall_not_found", "not_found", "This work is not stalled any more.");
      }
      case "stop_thread": {
        const t = this.world.threads[frame.threadId];
        if (!t) return this.fail("thread_not_found", "No such thread.");
        this.stopRun(t);
        return this.ok({ threadId: t.card.id });
      }
      case "stop_held_turn": {
        const t = this.world.threads[frame.threadId];
        if (!t) return this.fail("thread_not_found", "No such thread.");
        if (
          t.card.startHold?.reason === "unowned_turn" &&
          t.card.startHold.nativeTurnId === frame.nativeTurnId
        ) {
          const { startHold: _sh, ...rest } = t.card;
          t.card = rest;
          this.touch(t, {});
          return this.ok({ threadId: t.card.id, stopHeldTurnOutcome: "stopping" });
        }
        return this.ok({ threadId: t.card.id, stopHeldTurnOutcome: "none" });
      }
      case "goal_control": {
        const t = this.world.threads[frame.threadId];
        if (!t) return this.fail("thread_not_found", "No such thread.");
        const current = t.card.goal ?? null;
        if (frame.action === "clear") {
          const hadGoal = current !== null;
          const { goal: _g, ...rest } = t.card;
          t.card = rest;
          this.append(t, { type: "goal.updated", goal: null });
          this.touch(t, {});
          return this.ok({ threadId: t.card.id, goalControl: { cleared: hadGoal } });
        }
        if (!current) {
          return this.fail("not_available", "No goal is set.");
        }
        const nextGoal = {
          ...current,
          status: frame.action === "pause" ? ("paused" as const) : ("active" as const),
        };
        t.card = { ...t.card, goal: nextGoal };
        this.append(t, { type: "goal.updated", goal: nextGoal });
        this.touch(t, {});
        return this.ok({ threadId: t.card.id, goalControl: { goal: nextGoal, cleared: false } });
      }
      case "stop_agents": {
        // Like the contract's decoder: each agent once (a child by threadId, a native subagent by driver + subagentId).
        const keys = frame.targets.map((t) => (t.kind === "thread" ? `t:${t.threadId}` : `n:${t.driver}:${t.subagentId}`));
        if (new Set(keys).size !== keys.length) return this.fail("invalid_request", "invalid client frame");
        if (!this.world.threads[frame.threadId]) return this.fail("thread_not_found", "No such thread.");
        return this.ok({ stopAgents: frame.targets.map((target) => this.stopAgent(frame.threadId, target)) });
      }
      case "resume_queue": {
        const t = this.world.threads[frame.threadId];
        if (!t) return this.fail("thread_not_found", "No such thread.");
        // goat2-host keeps the queue held while the session's TUI runs (core/actor.rs ResumeQueue: check_tui_free).
        if (this.tuiHolds(t.card.id)) return this.fail("not_allowed", TUI_HOLDS);
        const q = this.queued(t);
        if (!this.activeRun(t) && q.length) this.startDemoRun(t, [q[0]!]);
        return this.ok({ threadId: t.card.id });
      }
      case "edit_queued":
      case "cancel_queued":
      case "promote_to_steer": {
        const t = this.world.threads[frame.threadId];
        if (!t) return this.fail("thread_not_found", "No such thread.");
        if (!this.queued(t).includes(frame.inputId)) return this.fail("not_queued", "That message already left the queue.");
        if (frame.type === "edit_queued") this.append(t, { type: "input.changed", inputId: frame.inputId, text: frame.text });
        if (frame.type === "cancel_queued") this.append(t, { type: "input.changed", inputId: frame.inputId, cancelled: true });
        if (frame.type === "promote_to_steer") {
          this.append(t, { type: "input.changed", inputId: frame.inputId, mode: "steer" });
          const run = this.activeRun(t);
          if (run) this.append(t, { type: "input.delivered", inputId: frame.inputId, runId: run, as: "steer", outcome: "accepted" });
        }
        this.touch(t, {});
        return this.ok({ threadId: t.card.id, inputId: frame.inputId });
      }
      case "reorder_queued": {
        const t = this.world.threads[frame.threadId];
        if (!t) return this.fail("thread_not_found", "No such thread.");
        const q = this.queued(t);
        // As the host (actor.rs Reorder): screens list only waiting inputs, so an input starting the next run that the
        // reorder does not name keeps its place at the front.
        const starting = (this.starts.get(t.card.id)?.inputIds ?? []).filter((id) => q.includes(id) && !frame.inputIds.includes(id));
        const order = [...starting, ...frame.inputIds];
        if (order.length !== q.length || order.some((id) => !q.includes(id))) return this.fail("not_queued", "The queue changed; reload it.");
        order.forEach((id, position) => { if (q[position] !== id) this.append(t, { type: "input.changed", inputId: id, position }); });
        this.touch(t, {});
        return this.ok({ threadId: t.card.id });
      }
      case "change_thread": {
        const t = this.world.threads[frame.threadId];
        if (!t) return this.fail("thread_not_found", "No such thread.");
        if (frame.interactionMode === "plan" || (frame.modelSelection && frame.interactionMode !== "default" && t.card.interactionMode === "plan")) {
          let providers = this.lastProviders;
          if (providers.length === 0 && this.world.providers) this.world.providers.onList((list) => { providers = list; })();
          const support = providers.find((p) => p.instanceId === (frame.modelSelection?.instanceId ?? t.card.engine.providerInstanceId))?.planMode;
          if (!support?.supported) return this.fail("not_allowed", support?.reason ?? "the selected provider does not support Plan mode");
        }
        this.append(t, { type: "thread.changed", ...(frame.modelSelection ? { modelSelection: frame.modelSelection } : {}), ...(frame.runtimeMode ? { runtimeMode: frame.runtimeMode } : {}), ...(frame.interactionMode ? { interactionMode: frame.interactionMode } : {}), ...(frame.followUpMode ? { followUpMode: frame.followUpMode } : {}) });
        this.touch(t, { engine: { ...t.card.engine, ...(frame.modelSelection ? { modelSelection: frame.modelSelection } : {}), ...(frame.runtimeMode ? { runtimeMode: frame.runtimeMode } : {}), ...(frame.interactionMode ? { interactionMode: frame.interactionMode } : {}) }, ...(frame.interactionMode ? { interactionMode: frame.interactionMode } : {}), ...(frame.followUpMode ? { followUpMode: frame.followUpMode } : {}) });
        if (frame.runtimeMode) {
          const i = this.world.bots.findIndex((bot) => bot.sessionThreadId === frame.threadId);
          const previousBot = this.world.bots[i];
          if (previousBot) {
            const bot = { ...previousBot, runtimeMode: frame.runtimeMode };
            this.world.bots[i] = bot;
            for (const sub of this.cardSubs) this.emit({ type: "bot_changed", subId: sub, bot });
          }
        }
        return this.ok({ threadId: t.card.id });
      }
      case "delete_thread": {
        const t = this.world.threads[frame.threadId];
        if (!t) return this.fail("thread_not_found", "No such thread.");
        const deletedMs = Date.parse(now);
        const expiresAt = new Date((Number.isFinite(deletedMs) ? deletedMs : Date.now()) + 7 * 24 * 60 * 60 * 1000).toISOString();
        const receiptId = `del-fake-${++this.deleteReceiptCounter}`;
        const receipt: ThreadDeleteReceipt = {
          receiptId,
          threadId: t.card.id,
          ...(t.card.title ? { title: t.card.title } : {}),
          ...(t.card.projectId ? { projectId: t.card.projectId } : {}),
          ...(t.card.workspace?.branch ? { branch: t.card.workspace.branch } : {}),
          deletedAt: now,
          expiresAt,
        };
        this.deleteReceipts.set(receiptId, {
          receipt,
          snapshot: { card: { ...t.card }, lines: [...t.lines], ...(t.assets ? { assets: { ...t.assets } } : {}) },
        });
        this.removeThread(frame.threadId);
        return this.ok({ threadId: frame.threadId, deleteReceipt: receipt });
      }
      case "list_delete_receipts": {
        const nowMs = Date.parse(now);
        const active: ThreadDeleteReceipt[] = [];
        for (const [id, entry] of this.deleteReceipts) {
          const expMs = Date.parse(entry.receipt.expiresAt);
          if (Number.isFinite(nowMs) && Number.isFinite(expMs) && nowMs > expMs) {
            this.deleteReceipts.delete(id);
            continue;
          }
          if (!entry.receipt.restoredAt) active.push(entry.receipt);
        }
        active.sort((a, b) => b.deletedAt.localeCompare(a.deletedAt) || b.receiptId.localeCompare(a.receiptId));
        return this.ok({ deleteReceipts: active });
      }
      case "restore_deleted_thread": {
        const entry = this.deleteReceipts.get(frame.receiptId);
        if (!entry) return this.fail("invalid_request", `Delete receipt "${frame.receiptId}" was not found.`);
        if (entry.receipt.restoredAt) return this.fail("not_allowed", `Delete receipt "${frame.receiptId}" has already been restored.`);
        const nowMs = Date.parse(now);
        const expMs = Date.parse(entry.receipt.expiresAt);
        if (Number.isFinite(nowMs) && Number.isFinite(expMs) && nowMs > expMs) {
          this.deleteReceipts.delete(frame.receiptId);
          return this.fail("not_allowed", `Delete receipt "${frame.receiptId}" has expired and can no longer be restored.`);
        }
        if (this.world.threads[entry.receipt.threadId]) {
          return this.fail("not_allowed", `Thread ${entry.receipt.threadId} already exists and cannot be overwritten by restore.`);
        }
        const restoredCard: ThreadCard = { ...entry.snapshot.card, cardSeq: ++cardSeqCounter };
        this.world.threads[restoredCard.id] = { card: restoredCard, lines: [...entry.snapshot.lines], ...(entry.snapshot.assets ? { assets: { ...entry.snapshot.assets } } : {}) };
        entry.receipt = { ...entry.receipt, restoredAt: now };
        for (const subId of this.cardSubs) this.emit({ type: "card_changed", subId, card: restoredCard });
        return this.ok({ threadId: restoredCard.id });
      }
      case "purge_delete_receipt": {
        const entry = this.deleteReceipts.get(frame.receiptId);
        if (!entry) return this.fail("invalid_request", `Delete receipt "${frame.receiptId}" was not found.`);
        if (entry.receipt.restoredAt) return this.fail("not_allowed", `Delete receipt "${frame.receiptId}" has already been restored.`);
        this.deleteReceipts.delete(frame.receiptId);
        return this.ok({ purgedDeleteReceiptId: frame.receiptId });
      }
      case "create_project":
      case "update_project":
      case "delete_project":
      case "open_project_folder":
        return this.projectCommand(frame, now);
      case "regenerate_thread_title": {
        const t = this.world.threads[frame.threadId];
        if (!t) return this.fail("thread_not_found", "No such thread.");
        if (t.card.titleRegeneration) {
          const previous = { requestId: t.card.titleRegeneration.requestId, outcome: "failed" as const, message: "Title generation failed.", completedAt: now };
          this.append(t, { type: "thread.changed", lastTitleRegeneration: previous });
          delete t.card.titleRegeneration;
          this.touch(t, { lastTitleRegeneration: previous });
        }
        const pending = { requestId: frame.clientRequestId, startedAt: now };
        this.append(t, { type: "thread.changed", titleRegeneration: pending });
        this.touch(t, { titleRegeneration: pending });
        setTimeout(() => {
          if (this.world.threads[t.card.id] !== t || t.card.titleRegeneration?.requestId !== pending.requestId) return;
          const title = "New conversation";
          const result = { requestId: pending.requestId, outcome: "renamed" as const, completedAt: this.opts.now() };
          this.append(t, { type: "thread.changed", title, titleSource: "auto", lastTitleRegeneration: result });
          delete t.card.titleRegeneration;
          this.touch(t, { title, titleSource: "auto", lastTitleRegeneration: result });
        }, 10);
        return this.ok({ threadId: t.card.id });
      }
      case "rename_thread":
      case "archive_thread": {
        const t = this.world.threads[frame.threadId];
        if (!t) return this.fail("thread_not_found", "No such thread.");
        if (frame.type === "rename_thread") { this.append(t, { type: "thread.changed", title: frame.title }); this.touch(t, { title: frame.title }); }
        else {
          // As the host (commands.rs archive_thread): a side chat archives alone; a main thread's archive takes its live
          // side chats with the same stamp, and unarchiving releases only those.
          // Like the host, a cascade stamps nanoseconds and a direct archive milliseconds, so a side chat archived on
          // its own in the same millisecond as its main thread is never taken for part of the cascade.
          const setArchived = (x: FakeThread, archivedAt: string | null) => { this.append(x, { type: "thread.changed", archivedAt }); this.touch(x, { archivedAt }); };
          if (t.card.sideChatOf) setArchived(t, frame.archived ? now : null);
          else if ((t.card.archivedAt !== null) !== frame.archived) {
            const sides = Object.values(this.world.threads).filter((x) => x.card.sideChatOf === t.card.id);
            const was = t.card.archivedAt;
            const cascade = cascadeStamp(now);
            // Side chats first, in the host's order (where a failure part way leaves the main thread open for a retry;
            // the demo host never fails part way).
            for (const side of sides) {
              if (frame.archived && side.card.archivedAt === null) setArchived(side, cascade);
              if (!frame.archived && was !== null && side.card.archivedAt === was) setArchived(side, null);
            }
            setArchived(t, frame.archived ? cascade : null);
          }
        }
        return this.ok({ threadId: t.card.id });
      }
      case "settle_thread":
      case "unsettle_thread":
      case "snooze_thread":
      case "unsnooze_thread":
      case "set_auto_settle": {
        const t = this.world.threads[frame.threadId];
        if (!t) return this.fail("thread_not_found", "No such thread.");
        if (frame.type === "settle_thread" && frame.expectedLatestRunId) {
          const last = [...t.lines].reverse().find((line) => line.type === "run.started");
          if (!last || last.runId !== frame.expectedLatestRunId) return this.fail("stale_run", "The thread received another run before settlement.");
        }
        // As the host (thread_actions/mod.rs settle / Unsettle): settle marks settledOverride "settled" with its time,
        // unsettle marks it "active" and records when.
        const patch = frame.type === "settle_thread" ? { settledOverride: "settled" as const, settledAt: now, unsettledAt: null }
          : frame.type === "unsettle_thread" ? { settledOverride: "active" as const, settledAt: null, unsettledAt: now }
          : frame.type === "snooze_thread" ? { snoozedUntil: frame.snoozedUntil }
          : frame.type === "unsnooze_thread" ? { snoozedUntil: null, ...(t.card.snoozedUntil ? { lastSnoozeWakeAt: now } : {}) }
          : { autoSettleDisabledAt: frame.enabled ? null : now };
        this.append(t, { type: "thread.changed", ...patch });
        const next = { ...t.card };
        if ("settledOverride" in patch) next.settledOverride = patch.settledOverride;
        if ("unsettledAt" in patch) { if (patch.unsettledAt) next.unsettledAt = patch.unsettledAt; else delete next.unsettledAt; }
        if ("settledAt" in patch) { if (patch.settledAt) next.settledAt = patch.settledAt; else delete next.settledAt; }
        if ("snoozedUntil" in patch) { if (patch.snoozedUntil) next.snoozedUntil = patch.snoozedUntil; else delete next.snoozedUntil; }
        if ("autoSettleDisabledAt" in patch) { if (patch.autoSettleDisabledAt) next.autoSettleDisabledAt = patch.autoSettleDisabledAt; else delete next.autoSettleDisabledAt; }
        if ("lastSnoozeWakeAt" in patch && patch.lastSnoozeWakeAt) next.lastSnoozeWakeAt = patch.lastSnoozeWakeAt;
        t.card = next;
        this.touch(t, {});
        return this.ok({ threadId: t.card.id });
      }
      case "pin_thread":
      case "unpin_thread":
      case "reorder_pinned_thread": {
        // v1 Orchestrator.ts:3126-3157: pin keeps an existing pin, unpin clears time and key,
        // reorder sets the key.
        const t = this.world.threads[frame.threadId];
        if (!t) return this.fail("thread_not_found", "No such thread.");
        const card = t.card;
        let patch: { pinnedAt?: string | null; pinOrderKey?: string | null; snoozedUntil?: string | null; lastSnoozeWakeAt?: string } | null = null;
        if (frame.type === "pin_thread") {
          if (!card.pinnedAt) patch = frame.orderKey ? { pinnedAt: now, pinOrderKey: frame.orderKey } : { pinnedAt: now };
          if (card.snoozedUntil) patch = { ...patch, snoozedUntil: null, lastSnoozeWakeAt: now };
        } else if (frame.type === "unpin_thread") {
          if (card.pinnedAt || card.pinOrderKey) patch = { pinnedAt: null, pinOrderKey: null };
        } else {
          patch = { pinOrderKey: frame.orderKey };
        }
        if (patch) {
          this.append(t, { type: "thread.changed", ...patch });
          // Cleared fields are omitted from the card (they are optional), never set to undefined.
          const next: ThreadCard = { ...card };
          if ("pinnedAt" in patch) { if (patch.pinnedAt) next.pinnedAt = patch.pinnedAt; else delete next.pinnedAt; }
          if ("pinOrderKey" in patch) { if (patch.pinOrderKey) next.pinOrderKey = patch.pinOrderKey; else delete next.pinOrderKey; }
          if ("snoozedUntil" in patch) { if (patch.snoozedUntil) next.snoozedUntil = patch.snoozedUntil; else delete next.snoozedUntil; }
          if (patch.lastSnoozeWakeAt) next.lastSnoozeWakeAt = patch.lastSnoozeWakeAt;
          t.card = next;
          this.touch(t, {});
        }
        return this.ok({ threadId: t.card.id });
      }
      case "start_thread": {
        if (frame.attachments?.length && !this.uploadScene) return this.fail("not_available", "Attachments on a new thread are not available in this demo.");
        if (frame.machine && frame.machine.nodeId !== "demo-local") return this.fail("not_available", "This machine is not available in the demo.");
        const id = `t-${frame.clientRequestId}`;
        const main = frame.sideChatOf ? this.world.threads[frame.sideChatOf]?.card : undefined;
        if (frame.sideChatOf && !main) return this.fail("thread_not_found", "No such main thread.");
        if (main && (main.sideChatOf || frame.kind !== "user" || frame.parent || frame.botId)) return this.fail("not_allowed", "A side chat must be an independent user thread beside a main thread.");
        if (main?.archivedAt) return this.fail("not_allowed", "Unarchive the main thread before opening a new side chat.");
        const modelSelection = frame.modelSelection ?? main?.engine.modelSelection;
        if (!modelSelection) return this.fail("invalid_request", "modelSelection is required");
        // C5-22 / P5-W (goat2 0f9c7ad): the project the thread belongs to; its folder unless a cwd is given.
        const project = frame.projectId === undefined ? undefined : this.liveProjects().find((p) => p.id === frame.projectId);
        if (frame.projectId !== undefined && project === undefined) return { type: "command_result", ok: false, error: { code: "not_found", reason: "project_not_found", message: "No such project.", retryable: false } };
        if (project?.archivedAt) return { type: "command_result", ok: false, error: { code: "failed_precondition", reason: "project_archived", message: "This project is archived.", retryable: false } };
        const card = blankCard(id, frame.kind, frame.title ?? (main ? `Side chat: ${main.title}` : "New thread"), now, { botId: frame.botId ?? null, parent: frame.parent ? { threadId: frame.parent, byItemId: "user" } : null, model: modelSelection.model, cwd: frame.cwd ?? project?.workspaceRoot ?? main?.engine.cwd ?? "~" });
        if (project) card.projectId = project.id;
        if (main) card.sideChatOf = main.id;
        const parentMode = this.opts.planModeEnabled && frame.kind === "worker" && frame.parent ? this.world.threads[frame.parent]?.card.interactionMode : undefined;
        if (parentMode === "plan" && frame.interactionMode === "default") return this.fail("not_allowed", "a Plan parent cannot start a Default child");
        const mode = frame.interactionMode ?? (parentMode === "plan" ? "plan" : "default");
        if (mode === "plan") {
          let providers = this.lastProviders;
          if (providers.length === 0 && this.world.providers) this.world.providers.onList((list) => { providers = list; })();
          const support = providers.find((p) => p.instanceId === modelSelection.instanceId)?.planMode;
          if (!support?.supported) return this.fail("not_allowed", support?.reason ?? "the selected provider does not support Plan mode");
        }
        card.engine = { ...card.engine, providerInstanceId: modelSelection.instanceId, modelSelection, runtimeMode: frame.runtimeMode ?? main?.engine.runtimeMode ?? card.engine.runtimeMode, interactionMode: mode };
        card.interactionMode = mode;
        if (frame.workspaceStrategy !== undefined) {
          // Without a cwd the host prepares in the main thread's folder (side chat) or its default folder (commands.rs).
          card.workspace = demoWorkspace(card.engine.cwd, frame.workspaceStrategy, id);
          const resolved = effectiveThreadCwd({ ...card, effectiveCwd: undefined });
          if (resolved) card.effectiveCwd = resolved;
          else delete card.effectiveCwd;
        }
        const t: FakeThread = { card, lines: [] };
        this.world.threads[id] = t;
        this.append(t, { type: "thread.created", kind: frame.kind, title: card.title, projectId: project?.id ?? null, botId: card.botId, parent: card.parent, ...(main ? { sideChatOf: main.id } : {}), engine: card.engine, followUpMode: card.followUpMode });
        const unbound = this.bindUploads(id, frame.attachments);
        if (unbound) { delete this.world.threads[id]; return unbound; }
        if (frame.text || frame.attachments?.length) {
          const inputId = `in-${frame.clientRequestId}`;
          this.append(t, { type: "input.accepted", inputId, from: { kind: "user" }, mode: "followup", text: frame.text ?? "", clientRequestId: frame.clientRequestId, ...(frame.attachments?.length ? { attachments: frame.attachments.map(({ blob, ...attachment }) => ({ ...attachment, ...(blob == null ? {} : { blob }) })) } : {}), ...(frame.contextRecords?.length ? { contextRecords: frame.contextRecords } : {}) });
          this.startDemoRun(t, [inputId]);
        } else this.touch(t, {});
        return this.ok({ threadId: id });
      }
      case "create_bot": {
        const botId = `bot-${frame.clientRequestId}`;
        const threadId = `t-${botId}`;
        const card = blankCard(threadId, "bot", frame.name, now, { botId, parent: null, model: frame.modelSelection.model, cwd: "~" });
        const t: FakeThread = { card, lines: [] };
        this.world.threads[threadId] = t;
        const bot: BotProfile = { botId, name: frame.name, purpose: frame.purpose, face: frame.face, role: "member", sessionThreadId: threadId, defaultModelSelection: frame.modelSelection };
        this.world.bots.push(bot);
        this.append(t, { type: "thread.created", kind: "bot", title: frame.name, projectId: null, botId, parent: null, engine: card.engine, followUpMode: "followup" });
        this.touch(t, {});
        for (const sub of this.cardSubs) this.emit({ type: "bot_changed", subId: sub, bot });
        return this.ok({ botId, threadId });
      }
      case "update_bot": {
        const i = this.world.bots.findIndex((b) => b.botId === frame.botId);
        if (i < 0) return this.unavailable("bot_not_found", "not_found", "No such bot.");
        const prev = this.world.bots[i]!;
        const bot: BotProfile = {
          ...prev,
          ...(frame.name !== undefined ? { name: frame.name } : {}),
          ...(frame.purpose !== undefined ? { purpose: frame.purpose } : {}),
          ...(frame.face !== undefined ? { face: frame.face } : {}),
          ...(frame.defaultModelSelection !== undefined ? { defaultModelSelection: frame.defaultModelSelection } : {}),
          ...(frame.runtimeMode !== undefined ? { runtimeMode: frame.runtimeMode } : {}),
          ...(frame.instructions !== undefined ? { instructions: frame.instructions } : {}),
        };
        this.world.bots[i] = bot;
        if (frame.runtimeMode !== undefined) {
          const t = this.world.threads[bot.sessionThreadId];
          if (t) {
            this.append(t, { type: "thread.changed", runtimeMode: frame.runtimeMode });
            this.touch(t, { engine: { ...t.card.engine, runtimeMode: frame.runtimeMode } });
          }
        }
        if (frame.defaultModelSelection !== undefined) {
          const t = this.world.threads[bot.sessionThreadId];
          if (t) {
            const providerChanged = t.card.engine.providerInstanceId !== frame.defaultModelSelection.instanceId;
            this.append(t, { type: "thread.changed", modelSelection: frame.defaultModelSelection });
            this.touch(t, {
              engine: {
                ...t.card.engine,
                providerInstanceId: frame.defaultModelSelection.instanceId,
                modelSelection: frame.defaultModelSelection,
              },
              ...(providerChanged ? { engineRef: null } : {}),
            });
          }
        }
        for (const sub of this.cardSubs) this.emit({ type: "bot_changed", subId: sub, bot });
        return this.ok({ botId: bot.botId, bot });
      }
      case "archive_bot": {
        const i = this.world.bots.findIndex((b) => b.botId === frame.botId);
        const prev = i >= 0 ? this.world.bots[i] : undefined;
        if (!prev) return this.unavailable("bot_not_found", "not_found", "No such bot.");
        if (prev.role === "main") return this.fail("not_allowed", "The main bot cannot be archived.");
        const bot: BotProfile = prev.archivedAt ? prev : { ...prev, archivedAt: now };
        this.world.bots[i] = bot;
        const t = this.world.threads[bot.sessionThreadId];
        if (t && !t.card.archivedAt) this.touch(t, { archivedAt: now });
        for (const sub of this.cardSubs) this.emit({ type: "bot_changed", subId: sub, bot });
        return this.ok({ botId: bot.botId, threadId: bot.sessionThreadId, bot });
      }
      case "restore_bot": {
        const i = this.world.bots.findIndex((b) => b.botId === frame.botId);
        const prev = i >= 0 ? this.world.bots[i] : undefined;
        if (!prev) return this.unavailable("bot_not_found", "not_found", "No such bot.");
        const { archivedAt: _archived, ...rest } = prev;
        const bot: BotProfile = rest;
        this.world.bots[i] = bot;
        const t = this.world.threads[bot.sessionThreadId];
        if (t && t.card.archivedAt) this.touch(t, { archivedAt: null });
        for (const sub of this.cardSubs) this.emit({ type: "bot_changed", subId: sub, bot });
        return this.ok({ botId: bot.botId, threadId: bot.sessionThreadId, bot });
      }
      case "bot_chat_tab": {
        // As the real host (crates/goat2-host-core/src/bot/chat_tabs.rs, #4246).
        const i = this.world.bots.findIndex((b) => b.botId === frame.botId);
        const prev = i >= 0 ? this.world.bots[i] : undefined;
        if (!prev) return this.unavailable("bot_not_found", "not_found", "No such bot.");
        if (prev.archivedAt) return this.fail("not_allowed", "this bot is archived; restore it before changing its chats");
        const tabs = [...(prev.chatTabs ?? [])];
        const action = frame.action;
        let threadId: string;
        if (action.op === "open") {
          const selection = action.modelSelection ?? prev.defaultModelSelection;
          threadId = `t-${prev.botId}-${frame.clientRequestId}`;
          const title = action.title?.trim() || prev.name;
          const card = blankCard(threadId, "bot", title, now, { botId: prev.botId, parent: null, model: selection.model, cwd: "~" });
          card.engine = { ...card.engine, providerInstanceId: selection.instanceId, modelSelection: selection };
          const t: FakeThread = { card, lines: [] };
          this.world.threads[threadId] = t;
          this.append(t, { type: "thread.created", kind: "bot", title, projectId: null, botId: prev.botId, parent: null, engine: card.engine, followUpMode: "followup" });
          this.touch(t, {});
          tabs.push({ threadId });
        } else if (action.op === "close") {
          if (action.threadId === prev.sessionThreadId) return this.fail("not_allowed", "the bot's first chat cannot be closed");
          const at = tabs.findIndex((t) => t.threadId === action.threadId);
          if (at < 0) return this.fail("thread_not_found", "not one of this bot's chats");
          tabs[at] = { threadId: action.threadId, closedAt: tabs[at]?.closedAt ?? now };
          threadId = action.threadId;
        } else {
          const closed = tabs.flatMap((t, at) => (t.closedAt ? [{ threadId: t.threadId, closedAt: t.closedAt, at }] : [])).sort((a, b) => (a.closedAt < b.closedAt ? -1 : a.closedAt > b.closedAt ? 1 : a.at - b.at));
          const target = action.threadId ?? closed.at(-1)?.threadId;
          const at = target ? tabs.findIndex((t) => t.threadId === target) : -1;
          if (!target || at < 0) return this.fail("thread_not_found", "this bot has no closed chat to reopen");
          tabs[at] = { threadId: target };
          threadId = target;
        }
        const bot: BotProfile = { ...prev, chatTabs: tabs };
        this.world.bots[i] = bot;
        for (const sub of this.cardSubs) this.emit({ type: "bot_changed", subId: sub, bot });
        return this.ok({ botId: bot.botId, threadId, bot });
      }
      case "delete_bot": {
        const i = this.world.bots.findIndex((b) => b.botId === frame.botId);
        const prev = i >= 0 ? this.world.bots[i] : undefined;
        if (!prev) return this.unavailable("bot_not_found", "not_found", "No such bot.");
        if (prev.role === "main") return this.fail("not_allowed", "The main bot cannot be deleted.");
        if (!prev.archivedAt) return this.fail("not_allowed", "Archive the bot before deleting it.");
        this.world.bots.splice(i, 1);
        const t = this.world.threads[prev.sessionThreadId];
        if (t) {
          delete this.world.threads[prev.sessionThreadId];
          const cardSeq = ++cardSeqCounter;
          for (const sub of this.cardSubs) this.emit({ type: "card_removed", subId: sub, threadId: prev.sessionThreadId, cardSeq });
        }
        for (const sub of this.cardSubs) this.emit({ type: "bot_removed", subId: sub, botId: prev.botId });
        return this.ok({ botId: prev.botId, threadId: prev.sessionThreadId });
      }
      case "get_turn_item": {
        const t = this.world.threads[frame.threadId];
        if (!t) return this.fail("thread_not_found", "No such thread.");
        // As the real host (C5-27, lane E goat2 ad93259): with runId exactly that run's item.completed of the id, else the
        // newest; an engine may reuse an item id in later runs.
        const copies = t.lines.flatMap((l) => (l.type === "item.completed" && l.item.id === frame.itemId && (frame.runId === undefined || l.runId === frame.runId) ? [l.item] : []));
        const runningMatch = t.running?.find((r) => r.item.id === frame.itemId && (frame.runId === undefined || r.item.runId === frame.runId))?.item;
        const item = copies.at(-1) ?? runningMatch;
        if (!item && frame.runId !== undefined) return this.unavailable("request_not_found", "not_found", "That run has no such item.");
        if (!item) return this.unavailable("item_not_found", "not_found", "No such item.");
        // As the real host: an omitted output it cannot read back (no engine detail) is not available.
        if ((item as { outputOmitted?: boolean }).outputOmitted === true && t.details?.[item.id] === undefined) {
          return this.fail("not_available", "this item has no engine locator");
        }
        const subagentActivity = t.subagentActivities?.[item.id];
        return this.ok({
          threadId: t.card.id,
          turnItem: t.details?.[item.id] ?? item,
          ...(subagentActivity ? { subagentActivity } : {}),
        });
      }
      // The demo host keeps no read state (the real host stores lastReadSeq in ui-state.json),
      // so mark_read is refused like the other commands it does not serve.
      case "refresh_providers":
      case "provider_install_start":
      case "provider_install_cancel":
      case "provider_auth_respond":
      case "provider_auth_start":
      case "provider_auth_cancel":
      case "provider_auth_logout":
      case "accept_acp_registry_url_auth":
      case "search_acp_registry":
      case "prepare_acp_registry_agent":
      case "set_provider_instance": {
        if (frame.type === "set_provider_instance") this.deletedProviders.delete(frame.instanceId);
        // Provider scenes answer from fakeProviders.ts; without a provider world the demo host says it does not serve them.
        const outcome = this.world.providers?.run(frame);
        if (!outcome) return this.unavailable("fake_host_unsupported", "unavailable", `The demo host does not serve ${frame.type}.`);
        return outcome.ok ? this.ok(outcome.value) : { type: "command_result", ok: false, error: outcome.error };
      }
      case "delete_provider_instance": {
        if (!this.world.providers) return this.unavailable("fake_host_unsupported", "unavailable", `The demo host does not serve ${frame.type}.`);
        if (!/^[A-Za-z][A-Za-z0-9_-]{0,63}$/.test(frame.instanceId)) {
          return { type: "command_result", ok: false, error: { code: "invalid_request", reason: "invalid_request", message: "instanceId must start with a letter and use only letters, digits, '_' or '-' (at most 64)", retryable: false } };
        }
        let current = this.lastProviders;
        if (current.length === 0) {
          this.world.providers.onList((list) => { current = list; })();
        }
        const existing = current.find((e) => e.instanceId === frame.instanceId && !this.deletedProviders.has(e.instanceId));
        if (!existing) {
          return { type: "command_result", ok: false, error: { code: "not_found", reason: "provider_not_found", message: `No provider instance ${frame.instanceId}.`, retryable: false } };
        }
        if (existing.driver !== "acpRegistry" && existing.instanceId === existing.driver) {
          return { type: "command_result", ok: false, error: { code: "invalid_request", reason: "invalid_request", message: `The built-in ${existing.driver} provider cannot be deleted. Disable it instead.`, retryable: false } };
        }
        this.deletedProviders.add(frame.instanceId);
        for (const emitList of this.providerSubEmitters.values()) emitList(current);
        return this.ok({});
      }
      case "update_settings": {
        // Instructions are trimmed and at most 4096 UTF-16 units after trimming (JS length counts UTF-16 units);
        // when they are not, nothing in this frame applies, as on the real host. The reply differs: the real host's
        // decode refuses the frame with a bad_frame error (no reqId), the demo answers a command_result error.
        const instructions = frame.threadTitleInstructions?.trim();
        if (instructions !== undefined && instructions.length > 4096) return this.fail("invalid_request", "invalid client frame");
        if (frame.goatBotAlerts) this.settings = { ...this.settings, goatBotAlerts: frame.goatBotAlerts };
        if (frame.newWorktreesStartFromOrigin !== undefined) this.settings = { ...this.settings, newWorktreesStartFromOrigin: frame.newWorktreesStartFromOrigin };
        if (frame.textGenerationModelSelection !== undefined) this.settings = { ...this.settings, textGenerationModelSelection: frame.textGenerationModelSelection };
        if (frame.sourceControlWritingStyle !== undefined) this.settings = { ...this.settings, sourceControlWritingStyle: frame.sourceControlWritingStyle };
        if (frame.githubAccountChoices !== undefined) this.settings = { ...this.settings, githubAccountChoices: frame.githubAccountChoices };
        if (frame.pullRequestWatchPolicy !== undefined) this.settings = { ...this.settings, pullRequestWatchPolicy: frame.pullRequestWatchPolicy };
        if (frame.githubAccountChoicePatch !== undefined) {
          const choices = { ...this.settings.githubAccountChoices };
          for (const [host, login] of Object.entries(frame.githubAccountChoicePatch)) {
            if (login === null) delete choices[host]; else choices[host] = login;
          }
          this.settings = { ...this.settings, githubAccountChoices: choices };
        }
        if (frame.sourceControlCustomInstructions !== undefined) this.settings = { ...this.settings, sourceControlCustomInstructions: frame.sourceControlCustomInstructions.trim() };
        if (frame.followChangeRequestTemplates !== undefined) this.settings = { ...this.settings, followChangeRequestTemplates: frame.followChangeRequestTemplates };
        if (frame.lanConnections !== undefined) {
          this.settings = { ...this.settings, lanConnections: frame.lanConnections };
          if (this.lanScene !== null) queueMicrotask(() => { for (const subId of this.hostStatusSubs) this.emitHostStatus(subId); });
        }
        if (instructions !== undefined) this.settings = { ...this.settings, threadTitleInstructions: instructions };
        if (frame.disabledGlobalSkills !== undefined) this.settings = { ...this.settings, disabledGlobalSkills: [...frame.disabledGlobalSkills] };
        if (frame.agentToolListing !== undefined) this.settings = { ...this.settings, agentToolListing: frame.agentToolListing };
        if (frame.mcpLazyStartServers !== undefined) this.settings = { ...this.settings, mcpLazyStartServers: frame.mcpLazyStartServers };
        if (frame.enableAgentThemeWrites !== undefined) this.settings = { ...this.settings, enableAgentThemeWrites: frame.enableAgentThemeWrites };
        if (frame.disabledBuiltInSkills !== undefined) this.settings = { ...this.settings, disabledBuiltInSkills: [...frame.disabledBuiltInSkills] };
        if (frame.storageCleanup !== undefined) this.settings = { ...this.settings, storageCleanup: { ...this.settings.storageCleanup, ...frame.storageCleanup } };
        // v1 WORKTREE_CLEANUP_OFF (Turn off): with every worktree rule off, the pending preview goes.
        if (frame.storageCleanup !== undefined) {
          const rules = this.settings.storageCleanup;
          if (rules.worktreeAfterDays === null && rules.worktreeSettledAfterDays === null && rules.worktreeKeepRecent === null && !rules.worktreeOnArchive && !rules.worktreeOnDelete && !rules.worktreeOnMerge && !rules.worktreeUnchanged) this.clearCleanupPreview();
        }
        if (frame.worktreeCleanup !== undefined) {
          if (frame.worktreeCleanup === null) {
            const { worktreeCleanup: _previous, ...remaining } = this.settings;
            this.settings = remaining;
          } else if (frame.worktreeCleanup.mode === "off") {
            this.settings = { ...this.settings, worktreeCleanup: { mode: "off" } };
          } else {
            const current = this.settings.worktreeCleanup;
            const global = this.settings.storageCleanup;
            const source = current?.mode === "custom" ? current.rules : {
              worktreeKeepWhen: global.worktreeKeepWhen, worktreeAfterDays: global.worktreeAfterDays,
              worktreeSettledAfterDays: global.worktreeSettledAfterDays, worktreeOnMerge: global.worktreeOnMerge,
              worktreeOnDelete: global.worktreeOnDelete, worktreeUnchanged: global.worktreeUnchanged,
              worktreeOnArchive: global.worktreeOnArchive, worktreeSnapshotChanges: global.worktreeSnapshotChanges,
              worktreeKeepRecent: global.worktreeKeepRecent,
            };
            this.settings = { ...this.settings, worktreeCleanup: { mode: "custom", rules: { ...source, ...frame.worktreeCleanup.rules } } };
          }
        }
        if (frame.snoozePresets !== undefined) this.settings = { ...this.settings, snoozePresets: [...frame.snoozePresets] };
        if (frame.snoozeLimitedThreads !== undefined) this.settings = { ...this.settings, snoozeLimitedThreads: frame.snoozeLimitedThreads };
        if (frame.autoResumeLimitedThreads !== undefined) this.settings = { ...this.settings, autoResumeLimitedThreads: frame.autoResumeLimitedThreads };
        if (frame.sidebarAutoSettleOnMerge !== undefined) this.settings = { ...this.settings, sidebarAutoSettleOnMerge: frame.sidebarAutoSettleOnMerge };
        if (frame.sidebarAutoSettleKeepPullRequests !== undefined) this.settings = { ...this.settings, sidebarAutoSettleKeepPullRequests: frame.sidebarAutoSettleKeepPullRequests };
        if (frame.keepAwakeWhileAgentsWork !== undefined) this.settings = { ...this.settings, keepAwakeWhileAgentsWork: frame.keepAwakeWhileAgentsWork };
        if (frame.providerOrder !== undefined) this.settings = { ...this.settings, providerOrder: [...frame.providerOrder] };
        if (frame.computerUseEnabled !== undefined) {
          this.settings = { ...this.settings, computerUseEnabled: frame.computerUseEnabled };
          if (this.computerUsePermissionsFixture !== null) {
            this.computerUsePermissionsFixture = {
              ...this.computerUsePermissionsFixture,
              enabled: frame.computerUseEnabled,
            };
          }
        }
        if (frame.showAgentCursor !== undefined) {
          this.settings = { ...this.settings, showAgentCursor: frame.showAgentCursor };
        }
        if (frame.cursorNameLabel !== undefined) {
          this.settings = { ...this.settings, cursorNameLabel: frame.cursorNameLabel };
        }
        if (frame.cursorWindowBorder !== undefined) {
          this.settings = { ...this.settings, cursorWindowBorder: frame.cursorWindowBorder };
        }
        if (frame.memoryEnabled !== undefined) {
          this.settings = { ...this.settings, memoryEnabled: frame.memoryEnabled };
        }
        if (frame.memorySyncEnabled !== undefined) {
          this.settings = { ...this.settings, memorySyncEnabled: frame.memorySyncEnabled };
        }
        this.memory?.applySettingsPatch({
          ...(frame.memoryEnabled !== undefined ? { memoryEnabled: frame.memoryEnabled } : {}),
          ...(frame.memorySyncEnabled !== undefined ? { memorySyncEnabled: frame.memorySyncEnabled } : {}),
        });
        for (const subId of this.settingsSubs) this.emit({ type: "settings", subId, settings: this.settings, externalMcpInjectionEnabled: false });
        return this.ok({});
      }
      case "upsert_mcp_server": {
        if (frame.name.toLowerCase() === "goat") {
          return this.fail("invalid_request", "The name 'goat' is reserved for GOAT's built-in MCP server.");
        }
        if (!/^[a-z0-9][a-z0-9-]{0,39}$/.test(frame.name)) {
          return this.fail("invalid_request", "Name must start with a lowercase letter or number and contain at most 40 lowercase letters, numbers, or hyphens.");
        }
        const existing = this.settings.mcpServers[frame.name];
        const stageSecrets = (
          kind: "env" | "header",
          entries: Record<string, { kind: "keep" } | { kind: "value"; value: string } | { kind: "reference"; reference: { provider: string; reference: string } }>,
          existingSlots: Record<string, McpSecretSlot> | undefined,
        ): Record<string, McpSecretSlot> | string => {
          const slots: Record<string, McpSecretSlot> = {};
          const keyRe = kind === "env" ? /^[A-Za-z_][A-Za-z0-9_]*$/ : /^[A-Za-z0-9-]{1,64}$/;
          for (const [k, v] of Object.entries(entries)) {
            if (!keyRe.test(k)) return `Invalid ${kind === "env" ? "environment variable" : "HTTP header"} name.`;
            const storeKey = `${frame.name}:${kind}:${k}`;
            if (v.kind === "keep" || (v.kind === "value" && v.value === "\u2022\u2022\u2022\u2022\u2022\u2022")) {
              const prev = existingSlots?.[k];
              if (!prev || !this.mcpSecrets.has(storeKey)) {
                return `Cannot keep secret for '${k}': no existing secret is stored.`;
              }
              slots[k] = prev;
            } else if (v.kind === "value") {
              this.mcpSecrets.set(storeKey, v.value);
              slots[k] = { hasValue: true, source: "stored" };
            } else {
              this.mcpSecrets.set(storeKey, JSON.stringify(v.reference));
              slots[k] = { hasValue: true, source: "reference", referenceProvider: v.reference.provider };
            }
          }
          return slots;
        };
        let nextConfig: McpServerConfig;
        if (frame.server.transport === "stdio") {
          if (!frame.server.command.trim()) return this.fail("invalid_request", "Command must not be empty.");
          const existingSlots = existing?.transport === "stdio" ? existing.env : undefined;
          const slots = stageSecrets("env", frame.server.env ?? {}, existingSlots);
          if (typeof slots === "string") return this.fail("invalid_request", slots);
          nextConfig = { transport: "stdio", enabled: frame.server.enabled ?? true, command: frame.server.command, args: frame.server.args ?? [], env: slots };
        } else {
          try {
            const raw = frame.server.url;
            const parsed = new URL(raw);
            const loopback = parsed.hostname === "localhost" || parsed.hostname === "[::1]" || /^127(?:\.\d{1,3}){3}$/.test(parsed.hostname);
            const hasUserAt = /^[a-z][a-z0-9+.-]*:\/\/[^/?#]*@/i.test(raw.trim().replace(/[\t\n\r]/g, "").replaceAll("\\", "/"));
            if (!((parsed.protocol === "https:" || (parsed.protocol === "http:" && loopback)) && !hasUserAt && !parsed.username && !parsed.password && !raw.includes("?") && !raw.includes("#"))) {
              throw new Error("bad url");
            }
          } catch {
            return this.fail("invalid_request", "URL must use HTTPS or loopback HTTP (localhost, 127.x.y.z, [::1]), without credentials, query, or fragment.");
          }
          const existingSlots = existing?.transport === "http" ? existing.headers : undefined;
          const slots = stageSecrets("header", frame.server.headers ?? {}, existingSlots);
          if (typeof slots === "string") return this.fail("invalid_request", slots);
          nextConfig = { transport: "http", enabled: frame.server.enabled ?? true, url: frame.server.url, headers: slots };
        }
        // Delete stale in-memory secrets for removed keys or switched transport.
        const activeKeys = new Set(
          Object.keys(nextConfig.transport === "stdio" ? nextConfig.env : nextConfig.headers).map(
            (k) => `${frame.name}:${nextConfig.transport === "stdio" ? "env" : "header"}:${k}`,
          ),
        );
        for (const key of [...this.mcpSecrets.keys()]) {
          if (key.startsWith(`${frame.name}:`) && !activeKeys.has(key)) this.mcpSecrets.delete(key);
        }
        this.settings = { ...this.settings, mcpServers: { ...this.settings.mcpServers, [frame.name]: nextConfig } };
        for (const subId of this.settingsSubs) this.emit({ type: "settings", subId, settings: this.settings, externalMcpInjectionEnabled: false });
        return this.ok({ mcpServer: nextConfig });
      }
      case "remove_mcp_server": {
        if (frame.name.toLowerCase() === "goat") {
          return this.fail("invalid_request", "The name 'goat' is reserved for GOAT's built-in MCP server.");
        }
        if (!(frame.name in this.settings.mcpServers)) {
          return this.unavailable("mcp_server_not_found", "not_found", `No MCP server named '${frame.name}'.`);
        }
        const nextServers = { ...this.settings.mcpServers };
        delete nextServers[frame.name];
        for (const key of [...this.mcpSecrets.keys()]) {
          if (key.startsWith(`${frame.name}:`)) this.mcpSecrets.delete(key);
        }
        this.settings = { ...this.settings, mcpServers: nextServers };
        for (const subId of this.settingsSubs) this.emit({ type: "settings", subId, settings: this.settings, externalMcpInjectionEnabled: false });
        return this.ok({});
      }
      case "patch_mcp_server": {
        // On/off and dropped keys of an existing server (the host's patch_mcp_server).
        const existing = this.settings.mcpServers[frame.name];
        if (!existing) return this.unavailable("mcp_server_not_found", "not_found", `No MCP server named '${frame.name}'.`);
        const removeKeys = frame.removeKeys ?? [];
        const keep = <T,>(slots: Record<string, T>) => Object.fromEntries(Object.entries(slots).filter(([key]) => !removeKeys.includes(key)));
        const enabled = frame.enabled ?? existing.enabled;
        const next = existing.transport === "stdio"
          ? { ...existing, enabled, env: keep(existing.env) }
          : { ...existing, enabled, headers: keep(existing.headers) };
        for (const key of removeKeys) {
          this.mcpSecrets.delete(`${frame.name}:${existing.transport === "stdio" ? "env" : "header"}:${key}`);
        }
        this.settings = { ...this.settings, mcpServers: { ...this.settings.mcpServers, [frame.name]: next } };
        for (const subId of this.settingsSubs) this.emit({ type: "settings", subId, settings: this.settings, externalMcpInjectionEnabled: false });
        return this.ok({});
      }
      case "rescan_global_skills": {
        if (frame.machine) {
          const remote = this.world.remoteSkills?.[frame.machine.nodeId];
          if (!remote) return this.fail("invalid_request", "Unsupported remote panel request");
          return this.ok({ globalSkills: { globalSkillsDir: "", skills: remote } });
        }
        const disabled = new Set(this.settings.disabledGlobalSkills);
        const goat = this.globalSkills.map((s) => ({ ...s, enabled: !disabled.has(s.name) }));
        if (this.composerSkillRoots === null) {
          return this.ok({ globalSkills: { globalSkillsDir: this.globalSkillsDir, skills: goat } });
        }
        // Send-path precedence as goat2-host lists it: workspace (with threadId/cwd) > goat > user-global roots >
        // built-ins (with includeBuiltIn), deduped by slug.
        const roots = this.composerSkillRoots;
        const scoped = frame.threadId !== undefined || frame.cwd !== undefined;
        const ordered = [
          ...(scoped ? roots.filter((s) => s.source === "workspace") : []),
          ...goat,
          ...roots.filter((s) => s.source !== "workspace" && s.source !== "builtin"),
          ...(frame.includeBuiltIn === true ? roots.filter((s) => s.source === "builtin") : []),
        ];
        const seen = new Set<string>();
        const skills = ordered.filter((s) => {
          const slug = s.slug ?? s.name;
          if (seen.has(slug)) return false;
          seen.add(slug);
          return true;
        });
        return this.ok({ globalSkills: { globalSkillsDir: this.globalSkillsDir, skills } });
      }
      case "remove_global_skill": {
        const prefix = "goat:";
        const folder = frame.name.startsWith(prefix) ? frame.name.slice(prefix.length) : "";
        if (!/^[a-z0-9][a-z0-9-]{0,63}$/.test(folder)) {
          return this.fail("invalid_request", "Invalid global skill name");
        }
        const before = this.globalSkills.length;
        this.globalSkills = this.globalSkills.filter((s) => s.name !== frame.name);
        if (this.globalSkills.length === before) {
          return this.unavailable("skill_not_found", "not_found", "Skill not found");
        }
        if (this.settings.disabledGlobalSkills.includes(frame.name)) {
          this.settings = {
            ...this.settings,
            disabledGlobalSkills: this.settings.disabledGlobalSkills.filter((n) => n !== frame.name),
          };
          for (const subId of this.settingsSubs) this.emit({ type: "settings", subId, settings: this.settings, externalMcpInjectionEnabled: false });
        }
        const disabled = new Set(this.settings.disabledGlobalSkills);
        const skills = this.globalSkills.map((s) => ({ ...s, enabled: !disabled.has(s.name) }));
        return this.ok({ globalSkills: { globalSkillsDir: this.globalSkillsDir, skills } });
      }
      case "answer_secret_request":
        // Refused in command() before the dedupe cache; never reached.
        return this.unavailable("not_available", "unavailable", "answer_secret_request is not available in the demo host.");
      case "get_machine_new_thread_options": {
        const options = this.world.machineOptions?.[frame.machine.nodeId];
        if (options) return this.ok({ machineNewThreadOptions: options });
        return this.unavailable("not_available", "unavailable", `${frame.type} is not available in the demo host.`);
      }
      case "retry_thread":
      case "approve_worktree_script":
        return this.unavailable("not_available", "unavailable", `${frame.type} is not available in the demo host.`);
      case "change_thread_workspace": {
        if (frame.machine) return this.unavailable("remote_unsupported", "unavailable", "Changing a remote thread's workspace is not available.");
        const thread = this.world.threads[frame.threadId];
        if (!thread) return this.fail("thread_not_found", "No such thread.");
        if (thread.card.archivedAt || this.activeRun(thread)) return this.fail("not_allowed", "Stop the thread before changing its worktree.");
        const previous = thread.card.workspace;
        if ((frame.expectedWorktreePath !== undefined && frame.expectedWorktreePath !== (previous?.worktreePath ?? null)) ||
            (frame.expectedBranch !== undefined && frame.expectedBranch !== (previous?.branch ?? null))) return this.fail("invalid_request", "thread workspace changed; retry");
        if (frame.workspaceStrategy.type !== "existing_worktree" && frame.workspaceStrategy.type !== "root") return this.fail("invalid_request", "select an existing worktree");
        if (frame.workspaceStrategy.type === "existing_worktree") {
          const { worktreePath, branch } = frame.workspaceStrategy;
          const refs = this.world.refs?.[previous?.worktreePath ?? previous?.root ?? thread.card.engine.cwd]?.refs ?? [];
          if (!refs.some((ref) => ref.worktreePath === worktreePath && (!branch || ref.name === branch))) return this.fail("invalid_request", "target is not a registered worktree of this repository");
        }
        const workspace = demoWorkspace(previous?.root ?? thread.card.engine.cwd, frame.workspaceStrategy, thread.card.id);
        this.append(thread, { type: "thread.changed", workspace });
        this.touch(thread, { workspace, effectiveCwd: workspace.worktreePath ?? workspace.root });
        return this.ok({});
      }
      case "handoff_worktree":
        return this.unavailable("not_available", "unavailable", `${frame.type} is not available in the demo host.`);
      // Like the real host's asset service (crates/goat2-host/src/assets), with data: URLs for the demo.
      case "create_asset_url": {
        const t = this.world.threads[frame.threadId];
        if (!t) return this.fail("thread_not_found", "No such thread.");
        const asset = t.assets?.[frame.attachmentId];
        if (!asset) return this.unavailable("attachment_not_found", "not_found", "This attachment is no longer available.");
        return this.ok({ assetUrl: { relativeUrl: asset.body.startsWith(`data:${asset.mime};base64,`) ? asset.body : `data:${asset.mime};charset=utf-8,${encodeURIComponent(asset.body)}`, expiresAt: Date.parse(this.opts.now()) + 3_600_000 } });
      }
      case "native_app_icon_url": {
        const listing = this.desktopAppsListing ?? DEFAULT_FAKE_DESKTOP_APPS;
        const appRef = frame.app;
        if (appRef._tag === "app-path") {
          const p = appRef.path;
          if (!p.startsWith("/") || p.includes("..") || !p.toLowerCase().endsWith(".app")) {
            return this.fail("invalid_request", "Invalid native app bundle path.");
          }
        }
        const matched = listing.apps.find((entry) => {
          if (appRef._tag === "app-path") return entry.path?.toLowerCase() === appRef.path.toLowerCase();
          if (appRef._tag === "bundle-id") return entry.bundleId?.toLowerCase() === appRef.bundleId.toLowerCase() || entry.id.toLowerCase() === appRef.bundleId.toLowerCase();
          if (appRef._tag === "app-id") return entry.bundleId?.toLowerCase() === appRef.appId.toLowerCase() || entry.id.toLowerCase() === appRef.appId.toLowerCase();
          return (
            entry.name.toLowerCase() === appRef.displayName.toLowerCase() ||
            (entry.aliases?.some((a) => a.toLowerCase() === appRef.displayName.toLowerCase()) ?? false)
          );
        });
        if (!matched) {
          return this.unavailable("not_found", "not_found", "Native app icon was not found.");
        }
        const relativeUrl =
          matched.iconUrl ??
          "data:image/png;base64,iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAYAAAAfFcSJAAAADUlEQVR42mP8z8BQDwAEhQGAhKmMIQAAAABJRU5ErkJggg==";
        return this.ok({ assetUrl: { relativeUrl, expiresAt: Date.parse(this.opts.now()) + 3_600_000 } });
      }
      // P3-R serves this in the real host (McpApp rows); the demo host does not.
      case "mcp_app_request":
        return this.unavailable("not_available", "unavailable", `${frame.type} is not available in the demo host.`);
      case "handoff_take_over":
      {
        // Checked like the real host (thread, open request, kind), then not available until a screen
        // owner (P3-B tab, P3-U desktop) takes it.
        const t = this.world.threads[frame.threadId];
        if (!t) return this.fail("thread_not_found", "No such thread.");
        if (!this.openRequestIds(t).has(frame.requestId)) return this.fail("request_not_found", "That request is no longer open.");
        const opened = t.lines.find((l) => l.type === "request.opened" && l.requestId === frame.requestId);
        if (opened?.type === "request.opened" && opened.kind !== "handoff") return this.fail("invalid_request", "Only a handoff request can be taken over.");
        return this.unavailable("not_available", "unavailable", "Taking over an agent's screen is not available in the demo host.");
      }
      case "mark_read":
        // Tests only: refuse a read with a real error (a read that failed, not a host without read state).
        if (this.refuseMarkRead !== null) return { type: "command_result", ok: false, error: { code: this.refuseMarkRead, reason: "internal", message: "The read was refused.", retryable: true } } as unknown as CommandResult;
        return this.unavailable("fake_host_unsupported", "unavailable", "The demo host does not serve mark_read.");
      case "list_bot_notes":
      case "write_bot_notes":
      case "work_stall_wait":
      case "work_stall_stop":
      case "list_bot_work":
        // Not simulated: the demo host says so instead of pretending the command worked.
        return this.unavailable("fake_host_unsupported", "unavailable", `The demo host does not serve ${frame.type}.`);
      case "stop_computer_use": {
        const nowMs = Date.parse(this.opts.now());
        const stoppedAt = Number.isFinite(nowMs) ? nowMs : Date.now();
        const reason =
          typeof frame.reason === "string" && frame.reason.trim().length > 0
            ? frame.reason
            : "Stopped computer use (Esc)";
        this.emitComputerUseState({ emergencyStopped: true, reason, stoppedAt });
        return this.ok({
          computerUseState: { emergencyStopped: true, reason, stoppedAt },
        });
      }
      case "resume_computer_use": {
        this.emitComputerUseState({ emergencyStopped: false });
        return this.ok({
          computerUseState: { emergencyStopped: false },
        });
      }
      case "memory_list_files":
      case "memory_read_file":
      case "memory_write_file":
      case "memory_search":
      case "memory_forget":
      case "memory_sync_now":
      case "memory_compact":
      case "memory_rebuild_index":
      case "memory_dream_now":
      case "memory_cancel_dream":
      case "memory_dream_pending":
      case "memory_dream_resolve":
      case "memory_turn_receipt":
      case "memory_approve_pending_l1":
      case "memory_reject_pending_l1":
      case "memory_list_history_runs":
      case "memory_revert_run":
      case "memory_semantic_action":
      case "memory_effective_prompt":
      case "memory_remove_file":
        if (this.memory) return this.memory.handleCommand(frame);
        return this.unavailable("not_available", "unavailable", "Memory is not available on this host yet.");
      case "list_scheduled_tasks":
      case "create_scheduled_task":
      case "update_scheduled_task":
      case "delete_scheduled_task":
      case "run_scheduled_task":
        return this.unavailable("not_available", "unavailable", "Scheduled tasks are not available on the demo host.");
      case "list_secrets":
        if (this.managedSecrets === null) {
          return this.unavailable("not_available", "unavailable", "Secrets vault is not available on this host yet.");
        }
        return this.ok({ secrets: this.managedSecrets.map((e) => ({ ...e })) });
      case "create_secret": {
        if (this.managedSecrets === null) {
          return this.unavailable("not_available", "unavailable", "Secrets vault is not available on this host yet.");
        }
        const name = frame.name.trim();
        if (!name || !frame.value) {
          return this.fail("invalid_request", "Secret name and value are required.");
        }
        if (this.managedSecrets.some((e) => e.name === name && e.scope === frame.scope)) {
          return {
            type: "command_result",
            ok: false,
            error: {
              code: "conflict",
              reason: "already_exists",
              message: `Secret "${name}" already exists in scope "${frame.scope}".`,
              retryable: false,
            },
          };
        }
        const entry: ManagedSecretEntry = {
          id: `sec_fake_${++this.managedSecretSeq}`,
          name,
          scope: frame.scope,
          ...(frame.domain ? { domain: frame.domain } : {}),
          ...(frame.description ? { description: frame.description } : {}),
          source: "local_vault",
          createdAt: this.opts.now(),
        };
        this.managedSecrets.push(entry);
        return this.ok({ secret: { ...entry } });
      }
      case "rotate_secret": {
        if (this.managedSecrets === null) {
          return this.unavailable("not_available", "unavailable", "Secrets vault is not available on this host yet.");
        }
        const idx = this.managedSecrets.findIndex((e) => e.id === frame.id);
        if (idx === -1) return this.unavailable("not_found", "not_found", `Secret "${frame.id}" not found.`);
        const updated: ManagedSecretEntry = { ...this.managedSecrets[idx]!, rotatedAt: this.opts.now() };
        this.managedSecrets[idx] = updated;
        return this.ok({ secret: { ...updated } });
      }
      case "revoke_secret": {
        if (this.managedSecrets === null) {
          return this.unavailable("not_available", "unavailable", "Secrets vault is not available on this host yet.");
        }
        const idx = this.managedSecrets.findIndex((e) => e.id === frame.id);
        if (idx === -1) return this.unavailable("not_found", "not_found", `Secret "${frame.id}" not found.`);
        this.managedSecrets.splice(idx, 1);
        return this.ok({ revokedSecretId: frame.id });
      }
      case "slack_channel":
        // The demo host never advertises host_status.slackChannel, so the web never sends this.
        return this.unavailable("not_available", "unavailable", "Slack is not available on the demo host.");
      case "import_from_dev": {
        if (this.devImportStatus === null || !this.devImportStatus.available) {
          return this.unavailable("not_available", "unavailable", "Import from GOAT 2 (Dev) is not available on this host.");
        }
        this.devImportStatus = { ...this.devImportStatus, offerPrompt: false };
        for (const subId of this.hostStatusSubs) this.emitHostStatus(subId);
        const report: DevImportReport = this.devImportReport ?? {
          settings: "imported",
          providerInstances: "imported",
          providerInstancesImported: 2,
          projects: "imported",
          projectsImported: 1,
          projectsSkipped: 0,
          approvedSetupScripts: "not_found",
          approvedSetupScriptsImported: 0,
        };
        return this.ok({ devImport: { ...report } });
      }
      case "dismiss_dev_import_offer": {
        if (this.devImportStatus === null) {
          return this.unavailable("not_available", "unavailable", "Import from GOAT 2 (Dev) is not available on this host.");
        }
        this.devImportStatus = { ...this.devImportStatus, offerPrompt: false };
        for (const subId of this.hostStatusSubs) this.emitHostStatus(subId);
        return this.ok({ accepted: true });
      }
    }
  }

  private unavailable(reason: string, code: "not_found" | "unavailable", message: string): Omit<CommandResult, "reqId"> {
    return { type: "command_result", ok: false, error: { code, reason, message, retryable: false } };
  }

  // ------------------------------------------------------------ log helpers
  private append(t: FakeThread, ev: Ev) {
    const l = line((t.lines.at(-1)?.seq ?? 0) + 1, this.opts.now(), ev);
    t.lines.push(l);
    for (const [subId, threadId] of this.threadSubs) if (threadId === t.card.id) this.emit({ type: "thread_event", subId, threadId, line: l });
  }
  private touch(t: FakeThread, patch: Partial<ThreadCard>) {
    t.card = { ...t.card, ...patch, updatedAt: this.opts.now(), appliedSeq: t.lines.at(-1)?.seq ?? 0, cardSeq: ++cardSeqCounter };
    for (const sub of this.cardSubs) this.emit({ type: "card_changed", subId: sub, card: t.card });
  }
  private activeRun(t: FakeThread): string | null {
    let run: string | null = null;
    for (const l of t.lines) {
      if (l.type === "run.started") run = l.runId;
      if (l.type === "run.finished" && l.runId === run) run = null;
    }
    return run;
  }
  /** Stop: end the active run as interrupted and hold the queue (nothing waiting starts until resume_queue or a send).
   * The thread's own children are left alone. */
  private stopRun(t: FakeThread) {
    const run = this.activeRun(t);
    if (run) this.append(t, { type: "run.finished", runId: run, outcome: "interrupted", reason: "Stopped" });
    // A Stop inside the start window: the start does not happen, the inputs wait (host: input.changed startsRun false).
    const pending = this.starts.get(t.card.id);
    if (pending) {
      clearTimeout(pending.timer);
      this.starts.delete(t.card.id);
      for (const id of pending.inputIds) this.append(t, { type: "input.changed", inputId: id, startsRun: false });
    }
    // Every run.finished stamps latestRunCompletedAt, as the host's card fold does (goat2-thread-store fold.rs).
    this.touch(t, { status: "idle", ...(run ? { latestRunCompletedAt: this.opts.now(), latestRunOutcome: "interrupted" } : {}) });
  }
  /** One stop_agents target (ClientFrame StopAgents rules). The demo has no native subagent stop; a thread target stops
   * only the run the client saw, then holds that child's queue like stop_thread. The demo's runs end at once, so it never
   * answers stopping. */
  private stopAgent(parentId: string, target: StopAgentTarget): StopAgentResult {
    if (target.kind === "native") return { target, status: "unsupported" };
    const child = this.world.threads[target.threadId];
    if (!child || child.card.parent?.threadId !== parentId) return { target, status: "failed" };
    if (this.activeRun(child) !== target.expectedRunId) return { target, status: "not_running" };
    this.stopRun(child);
    return { target, status: "stopped", runId: target.expectedRunId };
  }
  private openRequestIds(t: FakeThread): Set<string> {
    const open = new Set<string>();
    for (const l of t.lines) {
      if (l.type === "request.opened") open.add(l.requestId);
      if (l.type === "request.resolved") open.delete(l.requestId);
      if (l.type === "checkpoint") for (const r of l.fold.openRequests) open.add(r.requestId);
    }
    return open;
  }
  private queued(t: FakeThread): string[] {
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
  /** Idle sends waiting out the start window, per thread. */
  private starts = new Map<string, { inputIds: string[]; timer: ReturnType<typeof setTimeout> }>();
  private admitStart(t: FakeThread, inputId: string) {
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
  /** A demo run: honest about having no engine. */
  private startDemoRun(t: FakeThread, inputIds: string[]) {
    // Any run start consumes a pending delayed start of this thread.
    const pending = this.starts.get(t.card.id);
    if (pending) { clearTimeout(pending.timer); this.starts.delete(t.card.id); }
    const runId = `run-${t.lines.length + 1}-${t.card.id}`;
    this.append(t, { type: "run.started", runId, inputIds, generation: 1, engineRef: null });
    this.touch(t, { status: "running" });
    setTimeout(() => {
      if (this.world.threads[t.card.id] !== t || this.activeRun(t) !== runId) return;
      const at = this.opts.now();
      this.append(t, { type: "item.completed", runId, item: item(t.card.id, runId, `it-${runId}`, at, { type: "assistant_message", messageId: `m-${runId}`, text: "Demo host: no engine is connected here, so nothing ran.", streaming: false }), engineLocator: null });
      this.append(t, { type: "run.finished", runId, outcome: "completed" });
      const q = this.queued(t);
      this.touch(t, { status: "idle", latestAnswerExcerpt: "Demo host: no engine is connected here, so nothing ran.", latestRunCompletedAt: at, latestRunOutcome: "completed" });
      if (q.length) this.startDemoRun(t, [q[0]!]);
    }, this.opts.runStepMs);
  }
}

export function blankCard(id: string, kind: ThreadCard["kind"], title: string, at: string, o: { botId: string | null; parent: ThreadCard["parent"]; model: string; cwd: string; projectId?: string | null }): ThreadCard {
  return {
    interactionMode: "default", id, kind, title, projectId: o.projectId ?? null, botId: o.botId, parent: o.parent,
    ...(o.cwd.trim() ? { effectiveCwd: o.cwd.trim() } : {}),
    engine: { providerInstanceId: "codex", modelSelection: { instanceId: "codex", model: o.model }, runtimeMode: "full-access", cwd: o.cwd }, engineRef: null,
    status: "idle", needsYou: null, latestAnswerExcerpt: "", children: { running: 0, total: 0 }, archivedAt: null,
    followUpMode: kind === "bot" ? "followup" : "steer", updatedAt: at, epoch: "demo", appliedSeq: 0, cardSeq: ++cardSeqCounter,
  };
}

/** The workspace P5-W's host gives a thread started with a strategy (goat2 9fbe006: crates/goat2-host/src/worktree), the
 * demo's way: the host prepares a managed worktree or attaches an existing one (preparation "preparing", then "ready";
 * prepare.rs) and the demo skips straight to ready: a managed worktree on goat/<hex> (unless a branch is given), an
 * existing worktree attached unmanaged; root only records the branch (no checkout, v1 launchBranch.ts). */
function demoWorkspace(root: string, strategy: WorkspaceStrategy, threadId: string): ThreadWorkspace {
  if (strategy.type === "worktree") {
    const hex = Array.from(threadId).reduce((h, c) => (h * 31 + c.charCodeAt(0)) >>> 0, 7).toString(16).padStart(8, "0").slice(0, 8);
    const name = root.split("/").filter(Boolean).at(-1) ?? "project";
    return { mode: "worktree", root, worktreePath: `/Users/you/.goat2/worktrees/${name}-${hex}`, branch: strategy.branch ?? `goat/${hex}`, baseRef: strategy.baseRef, managed: true, preparation: "ready" };
  }
  if (strategy.type === "existing_worktree") {
    return { mode: "worktree", root, worktreePath: strategy.worktreePath, branch: strategy.branch ?? null, baseRef: null, managed: false, preparation: "ready" };
  }
  return { mode: "local", root, worktreePath: null, branch: strategy.branch ?? null, baseRef: null, managed: false, preparation: null };
}

import { HostCapabilityFeed, type HostCapabilityField } from "./computerUsePermissions.ts";
import { publishCardRevision } from "./cardRevisions.ts";
import { RemoteSettingsFeedRegistry, remoteProviderFlowsOutdatedError, remoteSettingsOutdatedError, type RemoteSettingsFeedState } from "./remoteSettingsFeeds.ts";
import { RemoteStorageCleanupRegistry, remoteStorageOutdatedError, type RemoteStorageCleanupFeed } from "./remoteStorageCleanup.ts";
import { HostStatusFeed, type HostStatus } from "./hostStatus.ts";
import { ArtifactsFeedController, type ArtifactsFeed } from "./artifacts.ts";
import type { MachineRef as ArtifactsMachineRef } from "@goat2/contracts-rs";
import { findThreadCard, threadKey, threadKeyParts } from "./threadIdentity.ts";
import { effectiveThreadCwd, isLegacyWorktreeCard, LEGACY_WORKTREE_UPDATE_REASON } from "./threadCwd.ts";
// HostClient: owns the transport, the folded state (store.ts) and the outbox; React reads it via HostProvider.
import type { StorageCleanupReport, StorageCleanupRun, StorageCleanupSettingsPatch } from "./wire.ts";
import type { ForgeGithubAppAction, MachineIdentity, ProjectCloneSnapshot, SourceControlCloneProtocol, SshConnectResult, SshForgetResult, SshHostList, TailnetPeerList, CodeJoinStarted, CodeJoinResult, CodeJoinAnswer, LanConnectionsStatus } from "@goat2/contracts-rs";
import { hostStatusBotModelPolicy, remoteThreadOp, remoteThreadOpRefusal } from "@goat2/contracts-rs";
import { goat2PerfHook } from "./perfHook.ts";
import { apply, botRows, clearEndedThreadTransient, presentFenced, dropToolOutput, emptyState, emptyThread, isEndedCardStatus, isToolOutputFrame, type HostState, type ThreadView } from "./store.ts";
import { sendSeenKey, withFirstSeen } from "./firstSeen.ts";
import { Outbox, type OutboxEntry, type OutboxStorage, type OutboxTarget } from "./outbox.ts";
import { hasRemoteThreadContextRecord, remoteThreadContextUnsupportedError } from "./remoteThreadContextCapability.ts";
import { getWebLocale } from "../i18n/index.ts";
import { recordCardsReset, recordSendTrace, sendTraceDigest } from "./sendTrace.ts";
import type { AccessRefusal, ConnectionState, Transport } from "./transport.ts";
import { TERMINAL_INPUT_OVERFLOW } from "./wire.ts";
import type { ClientFrame, CommandBody, CommandResult, DiffFileContents, DiffList, DiffPatch, FrameOf, HostFrame, HostSettings, InputModeKnown, LogLine, McpServerInput, TerminalCursor, TerminalFrame, ThreadCard, ThreadId, UsageLedgerSnapshot } from "./wire.ts";
import type { ProviderCommandBody, ServerProviderEntry } from "../providers/wire.ts";
import { sanitizeProviderEntries } from "../providers/sanitize.ts";
import type { AgentCursorSnapshot, AttachmentUploadRequest, AttachmentUploadUrl, ClientAppearanceSettings, CommandError, ComposerContextRecord, DecisionItem, InboxUnreadable, KeybindingEntry, EnvironmentThemeRecord, FleetSnapshot, GitActionProgressEvent, MachineColorRecord, MachineInterest, MachineRef, Project, ProjectSearchContentsInput, ProjectSearchEntriesInput, ThreadLocation, ThreadSearchResults, VcsListRefsResult, WorkspaceRestoreMode } from "@goat2/contracts-rs";

export type WorkspaceFileScope = { readonly threadId?: string | undefined; readonly machine?: MachineRef | undefined };
import { MachineInterestCoordinator, backoffCeilingMs, collectAcceptedClientRequestIds, createMachineCounterStore, extractRemoteHostCapabilities, isStaleCardUpdate, orderFleetMachines, type BackoffPolicy, type ElevatedMachineInterest, type MachineInterestHoldOptions, type RemoteHostCapabilities } from "@goat2/client";
import { PhonesFeedController, type PhonesFeed } from "./phones.ts";
import { MemoryStatusFeedController, type MemoryStatusFeed } from "./memory.ts";
import { hostHttpBase } from "./hostHttpBase.ts";
import { selectPrimaryDesktopAgentCursor } from "./agentCursor.ts";
import {
  isUnsupportedCommandError,
  parseComposerSkillCatalog,
  parseComputerUseTargets,
  type ComposerSkillCatalogAnswer,
  type ComputerUseTargetsAnswer,
} from "./composerCatalogRpc.ts";
import {
  parseFleetUpdateApplyResult,
  parseFleetUpdateCheckResult,
  parseOpenCodexSyncResult,
  parseSshHostPrepareResult,
  type FleetAppOrServerUpdateItem,
  type FleetAppOrServerUpdateStatus,
  type FleetRuntimeKind,
  type FleetRuntimeUpdateItem,
  type FleetRuntimeUpdateStatus,
  type FleetUpdateApplyAnswer,
  type FleetUpdateApplyInput,
  type FleetUpdateApplyItemResult,
  type FleetUpdateApplyResult,
  type FleetUpdateApplyTarget,
  type FleetUpdateCheckAnswer,
  type FleetUpdateCheckInput,
  type FleetUpdateCheckResult,
  type FleetUpdateCommandType,
  type OpenCodexSyncAnswer,
  type OpenCodexSyncFailure,
  type OpenCodexSyncInput,
  type OpenCodexSyncResult,
  type SshHostPrepareAnswer,
  type SshHostPrepareInput,
  type SshHostPrepareResult,
} from "./fleetUpdateRpc.ts";

export type {
  RemoteSettingsFeedState,
  ComposerSkillCatalogAnswer,
  ComputerUseTargetsAnswer,
  FleetAppOrServerUpdateItem,
  FleetAppOrServerUpdateStatus,
  FleetRuntimeKind,
  FleetRuntimeUpdateItem,
  FleetRuntimeUpdateStatus,
  FleetUpdateApplyAnswer,
  FleetUpdateApplyInput,
  FleetUpdateApplyItemResult,
  FleetUpdateApplyResult,
  FleetUpdateApplyTarget,
  FleetUpdateCheckAnswer,
  FleetUpdateCheckInput,
  FleetUpdateCheckResult,
  OpenCodexSyncAnswer,
  OpenCodexSyncFailure,
  OpenCodexSyncInput,
  OpenCodexSyncResult,
  SshHostPrepareAnswer,
  SshHostPrepareInput,
  SshHostPrepareResult,
};

/** The host's projects (subscribe_projects): the live list, or the host's refusal while its projects module is a lane. */
export type ProjectsFeed = { readonly projects: ReadonlyArray<Project>; readonly unavailable: string | null };
export interface ProjectClonesFeed { readonly clones: ReadonlyArray<ProjectCloneSnapshot>; readonly unavailable: string | null }
/**
 * The fleet (subscribe_fleet, lane R-E): the host's last whole snapshot, kept while the connection is down (stale
 * until the next snapshot replaces it, never cleared), or the host's refusal. Null snapshot only before the first one.
 */
export type FleetFeed = { readonly snapshot: FleetSnapshot | null; readonly unavailable: string | null };
/** The host's canonical decision inbox (subscribe_inbox, B-F09): whole or reassembled split snapshots. */
export interface InboxFeed {
  readonly loaded: boolean;
  readonly items: ReadonlyArray<DecisionItem>;
  readonly unreadable?: InboxUnreadable;
  readonly unavailable: string | null;
}
const INBOX_MAX_RESYNC_ATTEMPTS = 5;
/** Resync waits 25, 50, 100, 200, then 250 ms. */
const INBOX_RESYNC_BACKOFF: BackoffPolicy = { baseMs: 25, maxMs: 250 };
export const MAX_INBOX_PARTS = 256;
export const MAX_INBOX_ITEMS = 50_000;
export const INBOX_PARTIAL_STALL_MS = 10_000;
/** Latest `open_machine` dial outcome for a remote machine on the current connection. */
export type MachineOpenState =
  | { readonly status: "idle" }
  | { readonly status: "opening"; readonly machine: MachineRef }
  | { readonly status: "open"; readonly machine: MachineRef }
  | { readonly status: "error"; readonly machine: MachineRef; readonly error: CommandError };
const IDLE_MACHINE_OPEN_STATE: MachineOpenState = Object.freeze({ status: "idle" });
/**
 * The providers subscription (watchProviderState). generation changes with each new wire subscription, a disconnect and
 * the last watcher leaving; providers is the last list received (kept as history across a disconnect); refusal is the
 * current subscription's refusal, cleared by a current list.
 */
export type ProviderFeedState = {
  readonly generation: number;
  readonly status: "idle" | "connecting" | "live" | "disconnected" | "refused";
  readonly providers: ServerProviderEntry[] | null;
  readonly refusal: string | null;
  /** True when the host advertises cross-provider handoff on the providers feed (`HostFrame::Providers.providerHandoff`). */
  readonly providerHandoff: boolean;
};
/** The storage cleanup feed (C5-37): ready once the host serves it; its latest report, if any. */
/** The host's storage cleanup feed: the latest finished report and, on a host that sends it (lane WC), the latest run
 * with its progress (`run.state === "running"` while one is going, from any client or the schedule). */
export type StorageCleanupFeed = {
  readonly ready: boolean;
  readonly report: StorageCleanupReport | null;
  readonly run?: StorageCleanupRun | null;
};
const NO_STORAGE_CLEANUP: StorageCleanupFeed = { ready: false, report: null, run: null };
/** Per-command options for HostClient.command(). */
export interface CommandOptions {
  /** Timeout override honored when `commandTimeoutMs` is at its default (tests overriding `commandTimeoutMs` still win). */
  readonly timeoutMs?: number;
  /** Read-only command: a client timeout or disconnect reports a retryable read error instead of write `unknown_outcome`. */
  readonly readOnly?: boolean;
  /** Retain the pending waiter while connected (same mechanism as `fork_thread`, c443bf9c673) so slow host answers are never discarded. */
  readonly retainWhileConnected?: boolean;
  /** Optional listener receiving live `git_action_progress` frames for this command's `reqId`. */
  readonly onGitActionProgress?: (event: GitActionProgressEvent) => void;
}

/** list_refs's answer: v1 VcsListRefsResult, or the host's command error. */
export type ListRefsAnswer = { readonly ok: true; readonly value: VcsListRefsResult } | { readonly ok: false; readonly error: CommandError };
/** search_threads's answer (P5-S): the host's ThreadSearchResults, or its command error. */
export type SearchThreadsAnswer = { readonly ok: true; readonly value: ThreadSearchResults } | { readonly ok: false; readonly error: CommandError };
export type AttachmentUploadUrlAnswer = { readonly ok: true; readonly value: AttachmentUploadUrl } | { readonly ok: false; readonly kind: "unavailable" | "failed"; readonly error?: CommandError };
/** Forward-compatible host appearance read/update answers (`<dataDir>/settings/client.json`). */
export type AppearanceSettingsPatch = {
  readonly themeMode?: string;
  readonly themeId?: string | null;
  readonly customThemes?: ReadonlyArray<EnvironmentThemeRecord>;
};
export type AppearanceReadAnswer =
  | { readonly ok: true; readonly value: ClientAppearanceSettings }
  | { readonly ok: false; readonly unsupported: boolean; readonly error?: CommandError };
export type AppearanceUpdateAnswer =
  | { readonly ok: true; readonly value?: ClientAppearanceSettings }
  | { readonly ok: false; readonly unsupported: boolean; readonly error?: CommandError };
/** Live agent cursor update delivered from the host over a dedicated fast path. */
export interface AgentCursorFrameEvent {
  readonly threadId: ThreadId;
  readonly snapshot: AgentCursorSnapshot;
  readonly subId: string;
  readonly machine?: MachineRef | undefined;
}
export type BrowserOwnerEvent = FrameOf<HostFrame, "browser_tab_owner" | "browser_tab_owners_caught_up"> | { type: "browser_tab_owners_reset"; threadId: string | null };

type VcsAnswer = FrameOf<HostFrame, "vcs_commits" | "vcs_diff" | "vcs_patch" | "vcs_diff_file_contents" | "error">;

export interface CacheSnapshot extends Pick<HostState, "cards" | "bots"> {
  /** Last lines of recently shown threads, so a cold start draws them at once. */
  lines?: Record<string, LogLine[]>;
  /** The host replay rule each thread's lines were kept under (thread_caught_up replayRule; G28). A thread with lines
   * and no entry was saved before the rule was kept, which reads as rule 0. */
  replayRules?: Record<string, number>;
}
export interface CacheStorage {
  load(): CacheSnapshot | null;
  save(snapshot: CacheSnapshot): void;
  /** Drops what is cached (a host that refused this device, P1-01.5). */
  clear?(): void;
  /** The refusal remembered across restarts, offline too, until the host accepts this device again. */
  refusal?(): AccessRefusal | null;
  setRefusal?(reason: AccessRefusal | null): void;
}
const CACHE_LINES = 60;
/** A remote thread's subscribe waits for its card to name the machine (subscribeThreadView). */
const REMOTE_MACHINE_UNAVAILABLE = "Remote machine is unavailable.";

/** What changed in the cards since a card watcher last ran (HostClient.watchCards): the ids of cards the host changed or
 * removed one by one, or all = true when anything else moved (a reset, a full sync, the bots, the connection or the
 * catch-up state), after which the reader looks at everything again. */
export interface CardChanges {
  readonly all: boolean;
  readonly ids: ReadonlySet<string>;
}
/** At most one card-watcher wake per this many ms (owner 2026-11-30: background wakes are coalesced, so a thread
 * streaming next to 10,000 cards stays within PRD perf.md's hidden-window budget). */
export const CARD_WATCH_INTERVAL_MS = 250;
/** Card frames are published together at most this often while no animation frame runs. */
export const CARD_PUBLISH_MS = 16;
/** ... and at most this often while the document is hidden (owner 2026-11-30, P5-N: the same 250 ms as the card
 * watchers, so a hidden window streaming next to 10,000 cards stays within PRD perf.md's hidden-window budget). */
export const CARD_PUBLISH_HIDDEN_MS = 250;
/** Frames of one thread's stream: they change only that thread's view, never the cards. */
const THREAD_STREAM_FRAMES: ReadonlySet<string> = new Set(["thread_event", "thread_event_batch", "text_append", "thread_usage", "agent_cursor"]);
interface CardWatcher {
  readonly cb: (changes: CardChanges) => void;
  readonly intervalMs: number;
  all: boolean;
  ids: Set<string>;
  scheduled: boolean;
  last: number;
  timer: ReturnType<typeof setTimeout> | null;
}

/** Trailing debounce window for synchronous localStorage cache writes (avoids main-thread stalls on reconnect bursts). */
export const LOCAL_STORAGE_CACHE_DEBOUNCE_MS = 2_000;
/** Maximum cards persisted to localStorage cache (keeps waiting, running, pinned, bot, and most recently updated cards). */
export const CACHE_CARDS_MAX = 200;
/** Maximum thread transcripts persisted to localStorage cache (never serializes up-to-200 InboxBridge watches). */
export const CACHE_THREADS_MAX = 8;

export const localStorageCache = (key = "goat2.cards.v1", debounceMs = LOCAL_STORAGE_CACHE_DEBOUNCE_MS): CacheStorage => {
  let pending: Parameters<CacheStorage["save"]>[0] | null = null;
  let timer: ReturnType<typeof setTimeout> | null = null;
  let idleId: number | null = null;
  let flushBound = false;

  const writeNow = () => {
    if (timer !== null) { clearTimeout(timer); timer = null; }
    if (idleId !== null && typeof cancelIdleCallback === "function") { cancelIdleCallback(idleId); idleId = null; }
    if (pending === null) return;
    const payload = pending;
    pending = null;
    try { localStorage.setItem(key, JSON.stringify(payload)); } catch { /* ignore */ }
  };

  const bindFlush = () => {
    if (flushBound || typeof window === "undefined") return;
    flushBound = true;
    window.addEventListener("pagehide", writeNow);
  };

  return {
    load() { try { const v = localStorage.getItem(key); return v ? JSON.parse(v) : null; } catch { return null; } },
    clear() {
      pending = null;
      writeNow();
      try { localStorage.removeItem(key); } catch { /* ignore */ }
    },
    refusal() {
      try { const v = localStorage.getItem(key + ".refused"); return v === "authentication" || v === "permission" ? v : null; } catch { return null; }
    },
    setRefusal(reason) {
      try { if (reason) localStorage.setItem(key + ".refused", reason); else localStorage.removeItem(key + ".refused"); } catch { /* ignore */ }
    },
    save(s) {
      pending = s;
      if (debounceMs <= 0) {
        writeNow();
        return;
      }
      bindFlush();
      if (timer !== null) clearTimeout(timer);
      if (idleId !== null && typeof cancelIdleCallback === "function") { cancelIdleCallback(idleId); idleId = null; }
      timer = setTimeout(() => {
        timer = null;
        if (typeof requestIdleCallback === "function") {
          idleId = requestIdleCallback(() => {
            idleId = null;
            writeNow();
          }, { timeout: 1_000 });
        } else {
          writeNow();
        }
      }, debounceMs);
    },
  };
};

export interface ComputerUseStateSnapshot {
  readonly emergencyStopped: boolean;
  readonly reason: string | null;
  readonly stoppedAt: number | null;
}

export const INITIAL_COMPUTER_USE_STATE: ComputerUseStateSnapshot = {
  emergencyStopped: false,
  reason: null,
  stoppedAt: null,
};

export interface HostSnapshot {
  state: HostState;
  connection: ConnectionState;
  /** True once the WebSocket/transport has opened at least once in this session (distinguishes cold offline from drop/crash). */
  everConnected?: boolean;
  /** Number of times an open connection dropped unexpectedly (helps surface host restart/crash reconnection banners). */
  disconnectCount?: number;
  /** True when the client was intentionally closed via close(); cleared on reconnect so clean shutdowns don't look like crashes. */
  intentionallyClosed?: boolean;
  /** Cards shown come from the last session's cache until cards_caught_up. */
  fromCache: boolean;
  /** The host refused this device (P1-01.5): nothing it sent or the cache held is shown until it accepts it again. */
  accessRefused?: AccessRefusal | null;
  outbox: ReturnType<Outbox["list"]>;
  /** Fake host in use (verification / demo); the UI marks it. */
  demo: string | null;
  /** Local CLI usage ledger snapshot (subscribe_usage / query_usage); null until received or when unsupported. */
  usageLedger?: UsageLedgerSnapshot | null;
  /** The host refused or failed subscribe_usage (or sent a snapshot this client cannot read): Usage says so. */
  usageLedgerUnavailable?: boolean;
  /** Host-wide computer-use emergency stop state (updated by computer_use_state frames). */
  computerUseState?: ComputerUseStateSnapshot;
}

let seq = 0;
export const newId = () => `${Date.now().toString(36)}-${(++seq).toString(36)}-${Math.random().toString(36).slice(2, 8)}`;

/** How many closed threads keep their transcript in memory (perf budget, PRD perf). */
export const CLOSED_THREADS_KEPT = 5;
/** Tool output (command_output / file_change_output deltas) wakes the UI at most this often (PRD part3 toolcalls 6.6). */
export const TOOL_OUTPUT_BATCH_MS = 100;

type TerminalGrid = { cols: number; rows: number };
type TerminalWatch = {
  terminalId: string;
  grid: TerminalGrid;
  after?: TerminalCursor;
  subId: string | null;
  scope?: WorkspaceFileScope;
  receive: (frame: TerminalFrame) => void;
};

export type WorkspaceWatchFrame = Extract<HostFrame, { type: "workspace_watching" | "workspace_changed" | "error" }>;
type WorkspaceWatch = {
  cwd: string;
  directories: string[];
  subId: string | null;
  scope?: WorkspaceFileScope;
  receive: (frame: WorkspaceWatchFrame) => void;
};
type PullRequestWatch = {
  readonly cwd: string;
  readonly pullRequest: import("@goat2/contracts-rs").PullRequestRef;
  readonly threadId?: import("@goat2/contracts-rs").ThreadId;
  readonly machine?: MachineRef;
  subId: string | null;
  readonly cb: (detail: import("@goat2/contracts-rs").PullRequestDetail) => void;
  readonly onError?: (error: { readonly code: string; readonly message: string }) => void;
};
export interface VcsStatusUpdateEvent {
  readonly cwd: string;
  readonly revision: number;
  readonly updateKind?: import("@goat2/contracts-rs").VcsStatusUpdateKind;
  readonly status: import("@goat2/contracts-rs").GitStatusResult;
  readonly machine?: MachineRef;
}
export interface VcsBranchUpdateEvent {
  readonly cwd: string;
  readonly refName: string | null;
  readonly isRepo: boolean;
  readonly machine?: MachineRef;
}
type VcsStatusWatch = {
  readonly cwd: string;
  readonly includePr?: boolean;
  readonly includeBranchChanges?: boolean;
  readonly threadId?: import("@goat2/contracts-rs").ThreadId;
  readonly machine?: MachineRef;
  subId: string | null;
  readonly cb: (event: VcsStatusUpdateEvent) => void;
  readonly onError?: (error: { readonly code: string; readonly message: string }) => void;
};
type VcsBranchWatch = {
  readonly cwd: string;
  readonly threadId?: import("@goat2/contracts-rs").ThreadId;
  readonly machine?: MachineRef;
  subId: string | null;
  readonly cb: (event: VcsBranchUpdateEvent) => void;
  readonly onError?: (error: { readonly code: string; readonly message: string }) => void;
};
export type PreviewFrameSubscribeInput = {
  readonly threadId: ThreadId;
  /** The thread's machine when the caller knows it (a remote card); otherwise resolved from the thread. */
  readonly machine?: MachineRef | null;
  /** Live surface to watch (`"desktop"` default when absent, or `"browser"`). */
  readonly surface?: import("@goat2/contracts-rs").PreviewFrameSurface;
  /** Optional browser tab id when `surface === "browser"`; absent watches the thread's active tab. */
  readonly tabId?: import("@goat2/contracts-rs").ScreenRelayTabId;
  readonly bundleId?: string;
  readonly target?: string;
  readonly maxWidth?: number;
  readonly frameIntervalMs?: number;
};
export type LiveViewTargetInput = {
  readonly threadId: ThreadId;
  readonly machine?: MachineRef | null;
  readonly surface: import("@goat2/contracts-rs").PreviewFrameSurface;
  readonly tabId?: import("@goat2/contracts-rs").ScreenRelayTabId;
};
type PreviewFrameWatch = PreviewFrameSubscribeInput & {
  subId: string | null;
  /** Set for a thread on another machine: subscribed there only while this host relays (remotePreview). */
  readonly remoteMachine: MachineRef | null;
  readonly cb: (event: import("@goat2/contracts-rs").PreviewFrameEvent) => void;
  readonly onDisconnect?: () => void;
};
/** contracts limits::WORKSPACE_WATCH_DIRS_MAX: folders one subscription may watch (the nearest the root are kept). */
export const WORKSPACE_WATCH_DIRS_MAX = 1024;
function capWatch(directories: readonly string[]): string[] {
  const unique = [...new Set(directories)];
  if (unique.length <= WORKSPACE_WATCH_DIRS_MAX) return unique.sort();
  const depth = (path: string) => (path === "" ? 0 : path.split("/").length);
  return unique.sort((a, b) => depth(a) - depth(b) || (a < b ? -1 : 1)).slice(0, WORKSPACE_WATCH_DIRS_MAX).sort();
}

export class HostClient {
  private transport: Transport;
  private intentionallyClosed = false;
  private snapshot: HostSnapshot;
  private listeners = new Set<() => void>();
  /** Threads no view shows any more, oldest first (their lines are dropped past CLOSED_THREADS_KEPT). */
  private closedThreads: string[] = [];
  private watched = new Map<string, number>();
  /** Watched local threads known unfenced when a card replay began; a follow-up to them need not wait for catch-up. */
  private replayKnownUnfenced = new Set<string>();
  /** True while reconnect resubscribes watched threads, so no input goes out ahead of their subscriptions. */
  private resubscribingThreads = false;
  private pending = new Map<string, (r: CommandResult) => void>();
  /** vcs_diff / vcs_patch reads in flight (lane P3-D), by reqId: answered by their frame, an error naming it, or timeout. */
  private vcsPending = new Map<string, { resolve: (frame: VcsAnswer) => void; reject: (error: Error) => void; timer: ReturnType<typeof setTimeout> }>();
  private agentPages = new Map<string, { resolve: ((page: FrameOf<HostFrame, "page">) => void) | null; reject: ((error: Error) => void) | null; timer?: ReturnType<typeof setTimeout> }>();
  private subCounter = 0;
  /** Thread subscriptions sent with a cursor whose thread_caught_up has not come yet (G28: their kept lines are checked
   * against the host's replay rule there). */
  private resumedSubs = new Set<string>();
  private terminalWatches = new Set<TerminalWatch>();
  private terminalSubs = new Map<string, TerminalWatch>();
  private terminalScopes = new Map<string, { readonly threadId: string; readonly machine?: MachineRef }>();
  private terminalInput = new Map<string, { tail: Promise<void>; pendingUnits: number; overflowed?: boolean }>();
  /** Files tab folder watches (subscribe_workspace, lane P3-F): resubscribed with their latest set on reconnect. */
  private workspaceWatches = new Set<WorkspaceWatch>();
  private workspaceSubs = new Map<string, WorkspaceWatch>();
  private workspaceChangeListeners = new Set<(cwd: string, scope?: WorkspaceFileScope | null) => void>();
  private providerWatchers = new Set<(providers: ServerProviderEntry[]) => void>();
  private providersSubId: string | null = null;
  private providerRefusalWatchers = new Set<(message: string) => void>();
  private lastProviders: ServerProviderEntry[] | null = null;
  /** The providers feed as one snapshot per transition (watchProviderState); its watchers share the one wire subscription. */
  private providerFeed: ProviderFeedState = { generation: 0, status: "idle", providers: null, refusal: null, providerHandoff: false };
  private providerFeedWatchers = new Set<(state: ProviderFeedState) => void>();
  /** Snapshots published while watchers are being called (a watcher caused a transition): delivered in order after. */
  private providerFeedQueue: ProviderFeedState[] | null = null;
  private projectWatchers = new Set<(feed: ProjectsFeed) => void>();
  private projectsSubId: string | null = null;
  private lastProjects: ProjectsFeed | null = null;
  private projectCloneWatchers = new Set<(feed: ProjectClonesFeed) => void>();
  private projectClonesSubId: string | null = null;
  private lastProjectClones: ProjectClonesFeed | null = null;
  private fleetWatchers = new Set<(feed: FleetFeed) => void>();
  private fleetSubId: string | null = null;
  private lastFleet: FleetFeed | null = null;
  /** Host ThreadCounters order (#4495) of the fleet feed: every snapshot passes it before it is published. */
  private readonly fleetCounters = createMachineCounterStore();
  private inboxWatchers = new Set<(feed: InboxFeed) => void>();
  private inboxSubId: string | null = null;
  private lastInbox: InboxFeed | null = null;
  private inboxPartial: { readonly snapshotId: string; nextIndex: number; readonly items: DecisionItem[] } | null = null;
  private inboxPartialStallTimer: ReturnType<typeof setTimeout> | null = null;
  private inboxResyncAttempts = 0;
  private inboxResyncTimer: ReturnType<typeof setTimeout> | null = null;
  /** Ref-counted CLI usage ledger subscription (subscribe_usage / query_usage). */
  private usageWatchers = 0;
  private usageSubId: string | null = null;
  private usagePending = new Map<string, { resolve: (snapshot: UsageLedgerSnapshot | null) => void; timer: ReturnType<typeof setTimeout> }>();
  private readonly hostStatusFeed = new HostStatusFeed((frame) => this.send(frame), () => "host-status-" + (++this.subCounter));
  private workspaceFilesThreadScope = false;
  private static readonly REMOTE_PANEL_COMMAND_TYPES = new Set<string>([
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
  private static readonly REMOTE_SETTINGS_COMMAND_TYPES = new Set<string>([
    "update_settings",
    "refresh_providers",
    "set_provider_instance",
    "delete_provider_instance",
  ]);
  /** Provider setup for another machine: sent only when the host says it forwards these (host_status
   * remoteProviderSetup). An older host drops the unknown machine and would install or sign out on itself. */
  private static readonly REMOTE_PROVIDER_SETUP_COMMAND_TYPES = new Set<string>([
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
  ]);
  /** Settings > Skills & MCP for another machine: sent only when the host says it forwards these (host_status
   * remoteSkillsMcp). An older host drops the unknown machine and would act on itself. A rescan with a thread is the
   * composer's thread skills path (remoteSkills), gated elsewhere. */
  /** Settings > Bots & Channels frames a client sends with machine only when host_status.remoteBots. */
  private static readonly REMOTE_BOT_COMMAND_TYPES = new Set<string>([
    "list_bots", "create_bot", "update_bot", "archive_bot", "restore_bot", "delete_bot", "slack_channel",
  ]);
  private static readonly REMOTE_SKILLS_MCP_COMMAND_TYPES = new Set<string>([
    "rescan_global_skills",
    "remove_global_skill",
    "patch_mcp_server",
    "remove_mcp_server",
  ]);
  /** The host_status remote* flags (@goat2/client extractRemoteHostCapabilities) of the latest status; null without one.
   * The fields below that read a remote* flag derive from it. */
  private remoteCaps: RemoteHostCapabilities | null = null;
  private remotePanels = false;
  private remotePanelsSupported: boolean | null = null;
  private vcsLiveStatusSupported: boolean | null = null;
  private remoteSettings = false;
  private remoteSettingsSupported: boolean | null = null;
  private remoteProviderSetup = false;
  /** host_status.remoteProviderFlows: this host runs provider steps on another machine; null until a status. */
  private remoteProviderFlowsSupported: boolean | null = null;
  /** host_status.remoteStorage: Settings > Storage frames for another machine are forwarded; null before a status. */
  private remoteStorageSupported: boolean | null = null;
  private remoteSkillsMcp = false;
  /** host_status.remoteMcpEdit: this host adds and changes MCP servers on another machine (upsert_mcp_server). */
  private remoteMcpEdit = false;
  /** host_status.remoteSourceControl: this host runs Settings > Source Control on another machine (forge_providers
   * without a thread, forge_github_app). */
  private remoteSourceControl = false;
  /** host_status.remoteComputerUse: this host reads another machine's computer-use permissions and its threads'
   * always-allowed apps (computer_use_permissions, list_computer_use_apps, revoke_computer_use_app with machine). */
  private remoteComputerUse = false;
  /** host_status.remoteDevices: this host runs Settings > Devices on another machine (device_settings with machine). */
  private remoteDevices = false;
  /** host_status.remoteMemory: this host runs Settings > Memory on another machine (memory frames with machine). */
  private remoteMemory = false;
  /** host_status.remoteSecrets: this host runs Settings > Security & System > Secrets on another machine (secret frames with machine). */
  private remoteSecrets = false;
  private remoteArtifacts = false;
  /** host_status.remoteBots: this host runs Settings > Bots & Channels on another machine (bot and Slack frames with machine). */
  private remoteBots = false;
  /** host_status.remoteFleetRouting: this host runs Fleet > Routing's Remote MCP Connect on another machine (fleet_routing with machine). */
  private remoteFleetRouting = false;
  private remoteThreadContextSupported: boolean | null = null;
  /** S5c-C1b host_status.botModelPolicy: one-reply overrides, approved fallbacks, actualExecution; null before a status. */
  private botModelPolicySupported: boolean | null = null;
  /** The host forwards mark_read for another machine's thread (host_status remoteMarkRead); null until a status. */
  private remoteMarkReadSupported: boolean | null = null;
  /** The host forwards the other thread commands naming another machine (host_status remoteThreadCommands). */
  private remoteThreadCommandsSupported: boolean | null = null;
  /** The host forwards delete_thread / archive_thread for another machine's thread (host_status remoteDeleteArchive). */
  private remoteDeleteArchiveSupported: boolean | null = null;
  /** The host's host_status.softDeleteReceipts: false = delete is permanent; null until a status or from an older host. */
  private softDeleteReceiptsValue: boolean | null = null;
  /** host_status.botChatTabs (#4246): the host opens, closes and reopens bot chat tabs (bot_chat_tab). */
  private botChatTabsValue = false;
  /** The host carries a remote thread's secret answer to its machine (host_status remoteSecretAnswers). */
  private remoteSecretAnswersSupported: boolean | null = null;
  /** The host serves images and files of another machine's thread (host_status remoteAssets). */
  private remoteAssetsSupported: boolean | null = null;
  /** The host reads a remote thread's skills from its machine (host_status remoteSkills). */
  private remoteSkillsSupported: boolean | null = null;
  /** The host forwards a side chat start and fork_thread for another machine's thread (host_status remoteSideChatFork). */
  private remoteSideChatForkSupported: boolean | null = null;
  /** The host forwards reorder_pinned_thread and stop_held_turn for another machine's thread (host_status remoteMoreThreadCommands). */
  private remoteMoreThreadCommandsSupported: boolean | null = null;
  private remoteThreadWorkspaceSupported: boolean | null = null;
  private remoteMergeAndReceiptsSupported: boolean | null = null;
  private remoteRemoveWorktreeSupported: boolean | null = null;
  /** The host forwards Approve & Run of another machine's setup script or Git hook (host_status remoteWorktreeScripts). */
  private remoteWorktreeScriptsSupported: boolean | null = null;
  /** host_status.storageCleanupBackground: cleanup commands may ask for an answer at once (lane WC). */
  private storageCleanupBackgroundSupported = false;
  /** The host marks checkpoint-reverted turns itself (host_status checkpointRevertMarkers, backlog P1.md:318). */
  private checkpointRevertMarkersSupported: boolean | null = null;
  /** The host relays a remote thread's live preview frames from its machine (host_status remotePreview). */
  private remotePreviewSupported: boolean | null = null;
  /** The host takes a typed answer to a durable decision (host_status decisionFreeText). */
  private decisionFreeTextSupported: boolean | null = null;
  private readonly hostCapability = new HostCapabilityFeed(this.hostStatusFeed);
  /** In-flight forward-compatible read reqIds settled immediately if an older host replies with unscoped `bad_frame`. */
  private readonly forwardReadReqIds = new Set<string>();
  /** In-flight appearance read/update reqIds isolated so an unsupported appearance `bad_frame` never fails concurrent skill/app reads. */
  private readonly appearanceReqIds = new Set<string>();
  private readonly clientSettingsReqIds = new Map<string, "client_settings_get" | "client_settings_update">();
  /** In-flight fleet update reqIds mapped to command name so unscoped `bad_frame` matches accurately. */
  private readonly fleetUpdateReqIds = new Map<string, FleetUpdateCommandType>();
  private readonly pullRequestWatches = new Set<PullRequestWatch>();
  private readonly pullRequestSubs = new Map<string, PullRequestWatch>();
  private readonly vcsStatusWatches = new Set<VcsStatusWatch>();
  private readonly vcsStatusSubs = new Map<string, VcsStatusWatch>();
  private readonly vcsBranchWatches = new Set<VcsBranchWatch>();
  private readonly vcsBranchSubs = new Map<string, VcsBranchWatch>();
  private readonly previewFrameWatches = new Set<PreviewFrameWatch>();
  private readonly previewFrameSubs = new Map<string, PreviewFrameWatch>();
  private readonly liveViewControlListeners = new Set<(control: import("@goat2/contracts-rs").LiveViewControlState) => void>();
  private previewDisconnectEpoch = 0;
  /** Paired phones (lane R-E, phones.ts): subscribed only while host_status says the host serves phones. */
  private readonly phonesFeed = new PhonesFeedController((frame) => this.send(frame), (prefix) => `${prefix}-${++this.subCounter}`, this.hostStatusFeed);
  /** Durable artifacts per machine (GOAT Artifacts P1-D, artifacts.ts): subscribed while a view uses a machine. */
  private readonly artifactsFeed = new ArtifactsFeedController((frame) => this.send(frame), (prefix) => `${prefix}-${++this.subCounter}`, this.hostStatusFeed, (frame) => this.command(frame));
  /** Live memory status feed (MS-H subscribe_memory -> memory_status). */
  private readonly memoryFeed = new MemoryStatusFeedController((frame) => this.send(frame), () => `memory-${++this.subCounter}`);
  /** Per-machine remote settings & providers feeds (P1 machine-scoped settings). */
  private readonly remoteSettingsFeeds = new RemoteSettingsFeedRegistry({
    isOpen: () => this.snapshot.connection === "open",
    capability: () => this.remoteSettingsSupported,
    send: (frame) => this.send(frame),
    nextSubId: (prefix) => `${prefix}-${++this.subCounter}`,
  });
  /** Per-machine Settings > Storage cleanup feeds and runs (R2 remote parity S4). */
  private readonly remoteStorage = new RemoteStorageCleanupRegistry({
    isOpen: () => this.snapshot.connection === "open",
    capability: () => this.remoteStorageSupported,
    send: (frame) => this.send(frame),
    nextSubId: (prefix) => `${prefix}-${++this.subCounter}`,
    newKey: () => newId(),
    command: (frame, clientRequestId) => this.command(frame, clientRequestId),
  });
  /** Per-machine `open_machine` status & error tracking, keyed by `machine.nodeId`. */
  private machineOpenStates = new Map<string, MachineOpenState>();
  private machineOpenGen = new Map<string, number>();
  private machineOpenWatchers = new Map<string, Set<() => void>>();
  /** Per-machine Pen 2 interest holds (@goat2/client machineInterest.ts, open once per elevation): keeps unselected remote machines at summary. */
  private readonly machineInterest = new MachineInterestCoordinator(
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
  private cleanupWatchers = new Set<(feed: StorageCleanupFeed) => void>();
  private cleanupSubId: string | null = null;
  private cleanupFeed: StorageCleanupFeed = NO_STORAGE_CLEANUP;
  /** Cleanup runs that ended, by id (the last 32): a waiter finds its run's end even after the next run started. */
  private cleanupRunEnds = new Map<string, StorageCleanupRun>();
  /** The highest cleanup run number this connection saw: runs never overlap, so a higher one means every lower run ended. */
  private cleanupRunHighest = 0;
  /** Host settings feed (subscribe_settings): watchers, the live subscription, and its last answer or refusal. */
  private settingsWatchers = new Set<(settings: HostSettings | null) => void>();
  private settingsSubId: string | null = null;
  /** This machine's custom keybindings pushed by the host after every saved change (`keybindings_updated`). */
  private keybindingsWatchers = new Set<(rules: ReadonlyArray<KeybindingEntry>) => void>();
  /** Live appearance updates pushed by the host (`appearance_updated` frame). */
  private appearanceWatchers = new Set<(appearance: ClientAppearanceSettings) => void>();
  private lastAppearance: ClientAppearanceSettings | null = null;
  /** High-frequency agent cursor frames dispatched outside HostSnapshot to stay within 60fps budgets. */
  private agentCursorWatchers = new Set<(event: AgentCursorFrameEvent) => void>();
  private agentCursorResetWatchers = new Set<(threadId: ThreadId | null) => void>();
  private lastAgentCursors = new Map<string, AgentCursorFrameEvent>();
  private threadAgentCursors = new Map<string, Map<string, AgentCursorSnapshot>>();
  private threadAgentCursorWatchers = new Map<string, Set<() => void>>();
  private browserOwnerWatchers = new Set<(event: BrowserOwnerEvent) => void>();
  private browserOwners = new Map<string, Map<string, FrameOf<HostFrame, "browser_tab_owner">>>();
  private browserOwnersReady = new Map<string, string | undefined>();
  /** The host's settings, or null while unknown or refused (a host without the settings feed). */
  private lastSettings: HostSettings | null = null;
  /** Whether the connected host injects external MCP servers into engine sessions (W4-3 Slice 2). */
  private lastExternalMcpInjectionEnabled = false;
  readonly outbox: Outbox;
  private outboxSending = false;
  private outboxLastSendEnd = 0;
  getOutboxLastSendEnd = () => this.outboxLastSendEnd;
  private readonly cache: CacheStorage | null;
  private static readonly DEFAULT_COMMAND_TIMEOUT_MS = 15000;
  commandTimeoutMs = HostClient.DEFAULT_COMMAND_TIMEOUT_MS;
  vcsTimeoutMs = 30000;
  /** A thread on another machine: how long its git_status may take before the panel shows an error with Retry. Above the
   * host's own bound on a peer request (DEFAULT_PEER_RPC_TIMEOUT, 30 s, goat2-host-core remote_dispatch.rs:68), so
   * the host's own answer (an offline machine) normally arrives first; this one covers a host that never answers. */
  remoteGitStatusTimeoutMs = 40000;
  private pendingReadOnly = new Set<string>();
  private gitActionProgressListeners = new Map<string, (event: GitActionProgressEvent) => void>();
  /** The current subscribe_cards was sent without a cursor (a cold start from the cache): the host answers "from the
   * start" with every current card and no cards_reset. Its cards replace the cached ones whatever their cardSeq (after
   * a host crash the index starts a new epoch whose cardSeqs begin low again), and cached cards and bots it does not
   * send are dropped at cards_caught_up. */
  private fullSync: { subId: string; cards: Set<string>; bots: Set<string> } | null = null;

  constructor(transport: Transport, opts: { outbox: OutboxStorage; cache: CacheStorage | null; demo: string | null }) {
    this.transport = transport;
    this.cache = opts.cache;
    this.outbox = new Outbox(opts.outbox, newId);
    // A refusal remembered from an earlier run hides the cache, offline too (GOAT 1 #3473).
    const refusedAtStart = opts.cache?.refusal?.() ?? null;
    if (refusedAtStart) opts.cache?.clear?.();
    const cached = refusedAtStart ? null : (opts.cache?.load() ?? null);
    const state = emptyState();
    if (cached) {
      // A cache written before machine-scoped keys (L1 S2) holds remote cards under their bare id: re-key them so a
      // remote card can never stand in for a local thread with the same id.
      state.cards = Object.fromEntries(Object.entries(cached.cards).map(([key, card]) => [card.machine && key === card.id ? threadKey(card.id, card.machine) : key, card]));
      state.bots = cached.bots;
      const cachedAcceptedIds = new Set<string>();
      for (const [threadId, lines] of Object.entries(cached.lines ?? {})) {
        const card = cached.cards[threadId];
        const last = lines.at(-1);
        const replayRule = cached.replayRules?.[threadId];
        for (const id of collectAcceptedClientRequestIds(lines)) cachedAcceptedIds.add(id);
        state.threads[threadId] = { ...emptyThread(threadId, null), lines, hasOlder: (lines[0]?.seq ?? 1) > 1,
          cursor: card && last ? { epoch: card.epoch, seq: last.seq } : null, ...(replayRule === undefined ? {} : { replayRule }) };
      }
      if (cachedAcceptedIds.size > 0) this.outbox.onAccepted(cachedAcceptedIds);
      // Cached transcripts are closed threads too: newest by card time are kept, the rest dropped (and not re-saved).
      const byAge = Object.keys(state.threads).sort((a, b) => (cached.cards[a]?.updatedAt ?? "").localeCompare(cached.cards[b]?.updatedAt ?? ""));
      for (const id of byAge.slice(0, Math.max(0, byAge.length - CLOSED_THREADS_KEPT))) delete state.threads[id];
      this.closedThreads = byAge.slice(-CLOSED_THREADS_KEPT);
    }
    this.snapshot = { state, connection: transport.state, everConnected: transport.state === "open", disconnectCount: 0, intentionallyClosed: false, fromCache: cached !== null, accessRefused: refusedAtStart, outbox: this.outbox.list(), demo: opts.demo, usageLedger: null, computerUseState: INITIAL_COMPUTER_USE_STATE };
    this.outbox.subscribe(() => {
      const sending = this.outbox.list().some((entry) => entry.status === "sending");
      if (this.outboxSending && !sending) this.outboxLastSendEnd = Date.now();
      this.outboxSending = sending;
      this.set({ outbox: this.outbox.list() });
    });
    this.hostStatusFeed.watch((status, event) => {
      const typed = status as (HostStatus & { workspaceFilesThreadScope?: boolean; checkpointRevertMarkers?: boolean; softDeleteReceipts?: boolean; vcsLiveStatus?: boolean; decisionFreeText?: boolean }) | null;
      const caps = event === "status" ? extractRemoteHostCapabilities(status) : null;
      this.remoteCaps = caps;
      this.workspaceFilesThreadScope = typed?.workspaceFilesThreadScope === true;
      this.vcsLiveStatusSupported =
        event === "status"
          ? typed?.vcsLiveStatus === true
          : event === "error"
            ? false
            : null;
      const prevRemotePanelsSupported = this.remotePanelsSupported;
      this.remotePanelsSupported = caps ? caps.remotePanels : event === "error" ? false : null;
      this.remotePanels = this.remotePanelsSupported === true;
      if (this.remotePanelsSupported !== prevRemotePanelsSupported && this.snapshot.connection === "open") {
        this.syncDeferredRemotePanelWatches();
      }
      const prevRemoteSettingsSupported = this.remoteSettingsSupported;
      this.remoteSettingsSupported = caps ? caps.remoteSettings : event === "error" ? false : null;
      this.remoteSettings = this.remoteSettingsSupported === true;
      this.remoteProviderSetup = caps?.remoteProviderSetup === true;
      const prevRemoteStorage = this.remoteStorageSupported;
      this.remoteStorageSupported = caps ? caps.remoteStorage : event === "error" ? false : null;
      if (this.remoteStorageSupported !== prevRemoteStorage && this.snapshot.connection === "open") {
        this.remoteStorage.onCapabilityChanged();
      }
      this.remoteSkillsMcp = caps?.remoteSkillsMcp === true;
      this.remoteMcpEdit = caps?.remoteMcpEdit === true;
      this.remoteSourceControl = caps?.remoteSourceControl === true;
      this.remoteComputerUse = caps?.remoteComputerUse === true;
      this.remoteDevices = caps?.remoteDevices === true;
      this.remoteMemory = caps?.remoteMemory === true;
      this.remoteSecrets = caps?.remoteSecrets === true;
      this.remoteArtifacts = caps?.remoteArtifacts === true;
      this.remoteBots = caps?.remoteBots === true;
      this.remoteFleetRouting = caps?.remoteFleetRouting === true;
      if (this.remoteSettingsSupported !== prevRemoteSettingsSupported && this.snapshot.connection === "open") {
        this.remoteSettingsFeeds.onCapabilityChanged();
      }
      this.remoteProviderFlowsSupported = caps ? caps.remoteProviderFlows : event === "error" ? false : null;
      this.remoteMarkReadSupported = caps?.remoteMarkRead ?? null;
      this.remoteThreadCommandsSupported = caps?.remoteThreadCommands ?? null;
      this.remoteDeleteArchiveSupported = caps?.remoteDeleteArchive ?? null;
      this.softDeleteReceiptsValue = event === "status" && typeof typed?.softDeleteReceipts === "boolean" ? typed.softDeleteReceipts : null;
      this.botChatTabsValue = event === "status" && typed?.botChatTabs === true;
      this.remoteSecretAnswersSupported = caps?.remoteSecretAnswers ?? null;
      this.remoteAssetsSupported = caps?.remoteAssets ?? null;
      this.remoteSkillsSupported = caps?.remoteSkills ?? null;
      this.remoteSideChatForkSupported = caps?.remoteSideChatFork ?? null;
      this.remoteMoreThreadCommandsSupported = caps?.remoteMoreThreadCommands ?? null;
      this.remoteThreadWorkspaceSupported = caps?.remoteThreadWorkspace ?? null;
      this.remoteMergeAndReceiptsSupported = caps?.remoteMergeAndReceipts ?? null;
      this.remoteRemoveWorktreeSupported = caps?.remoteRemoveWorktree ?? null;
      this.remoteWorktreeScriptsSupported = caps?.remoteWorktreeScripts ?? null;
      this.storageCleanupBackgroundSupported = event === "status" && typed?.storageCleanupBackground === true;
      this.checkpointRevertMarkersSupported = event === "status" ? typed?.checkpointRevertMarkers === true : null;
      this.remotePreviewSupported = caps?.remotePreview ?? null;
      // A remote card's preview that waited for this host's status starts once the host relays it.
      if (this.remotePreviewSupported === true && this.snapshot.connection === "open") {
        for (const watch of this.previewFrameWatches) if (watch.subId === null && watch.remoteMachine) this.subscribePreviewFrameWatch(watch);
      }
      this.decisionFreeTextSupported = event === "status" ? typed?.decisionFreeText === true : null;
      this.remoteThreadContextSupported = caps ? caps.remoteThreadContext : event === "error" ? false : null;
      this.botModelPolicySupported = event === "status" ? hostStatusBotModelPolicy(status) : event === "error" ? false : null;
      if (this.remoteThreadContextSupported !== null || this.botModelPolicySupported !== null) {
        this.flushOutbox();
      }
    });
    transport.onState((s) => this.onState(s));
    transport.onFrame((f) => this.onFrame(f));
    transport.onRefusal?.((reason) => this.onRefusal(reason));
    if (transport.state === "open") this.onState("open");
    else if (transport.state === "closed") this.memoryFeed.onClosed();
  }

  // Cards (owner 2026-11-30, perf.md #14 / P5-N): card_changed / card_removed go into a private draft map, copied on its
  // first write only if the published map left the client (copy on write, below) and then changed in place, and the
  // snapshot is rebuilt at most once per animation frame (or CARD_PUBLISH_MS while no frame runs, CARD_PUBLISH_HIDDEN_MS
  // while the document is hidden), and at once before any other frame or read. A 10,000-card reset is one copy
  // instead of 10,000, and a card that did not change keeps its object, so its row does not re-render. The resume cursor
  // still moves only at cards_caught_up: the host can send live cards out of cardSeq order (each thread publishes under
  // its own lock), so following the newest card could skip an older one for good across a reconnect.
  private cardDraft: { cards: Record<string, ThreadCard>; ids: Set<string>; clearEnded: Map<string, ThreadCard>; orderChanged: boolean } | null = null;
  private cardPublishTimer: ReturnType<typeof setTimeout> | null = null;
  private cardPublishFrame: number | null = null;
  // Copy on write (owner 2026-11-30, P5-N's hidden-window find): the published card map is copied only if it left the
  // client (getSnapshot, the cache) since it was published; while nobody has seen it, later cards are written into it in
  // place, so a publish costs the changed cards, not all of them. Whoever read a map keeps an unchanged one.
  private cardsShared = true;
  private clearThreadTransientNow(id: string, ended: ThreadCard) {
    const next = clearEndedThreadTransient(this.snapshot.state, id, ended);
    if (next !== this.snapshot.state) this.setState(next);
  }
  private writeCard(id: string, card: ThreadCard | null) {
    const prev = (this.cardDraft?.cards ?? this.snapshot.state.cards)[id];
    if (card === null && prev === undefined) return;
    if (card !== null && prev === card) return;
    const d = (this.cardDraft ??= {
      cards: this.cardsShared ? { ...this.snapshot.state.cards } : this.snapshot.state.cards,
      ids: new Set(),
      clearEnded: new Map(),
      orderChanged: false,
    });
    if (prev === undefined || card === null) d.orderChanged = true;
    if (card) d.cards[id] = card;
    else delete d.cards[id];
    d.ids.add(id);
    if (card && isEndedCardStatus(card.status)) {
      if (!prev || !isEndedCardStatus(prev.status)) d.clearEnded.set(id, card);
    } else {
      const ended = d.clearEnded.get(id);
      if (ended !== undefined) {
        d.clearEnded.delete(id);
        // The thread ended and then immediately became active again inside the same card batch:
        // clear the ended run's stale transient state now before any new run frames arrive.
        this.clearThreadTransientNow(id, ended);
      }
    }
    // Card watchers wake from the host frames themselves (see watchCards: no animation frame while hidden); they read
    // through getSnapshot, which publishes the draft first. The publish below then does not wake them again.
    for (const w of this.cardWatchers) {
      if (!w.all) w.ids.add(id);
      this.wakeCardWatcher(w);
    }
    if (this.cardPublishTimer !== null) return;
    const hidden = typeof document !== "undefined" && document.visibilityState === "hidden";
    this.cardPublishTimer = setTimeout(() => this.publishCards(), hidden ? CARD_PUBLISH_HIDDEN_MS : CARD_PUBLISH_MS);
    // In an animation frame the listeners hear the cards in that same frame (not one frame later).
    if (typeof requestAnimationFrame === "function") this.cardPublishFrame = requestAnimationFrame(() => { this.publishCards(); this.notifyNow(); });
  }
  private publishCards() {
    if (this.cardPublishTimer !== null) { clearTimeout(this.cardPublishTimer); this.cardPublishTimer = null; }
    if (this.cardPublishFrame !== null) {
      if (typeof cancelAnimationFrame === "function") cancelAnimationFrame(this.cardPublishFrame);
      this.cardPublishFrame = null;
    }
    const d = this.cardDraft;
    if (!d) return;
    this.cardDraft = null;
    const s = this.snapshot.state;
    publishCardRevision(s.cards, d.cards, d.orderChanged ? null : d.ids);
    this.cardChangeIds = d.ids;
    // The new map has not left the client yet (set it before setState: a listener may read it at once).
    this.cardsShared = false;
    try {
      let next: HostState = { ...s, cards: d.cards };
      for (const [id, ended] of d.clearEnded) {
        next = clearEndedThreadTransient(next, id, ended);
      }
      this.setState(next);
    } finally {
      this.cardChangeIds = undefined;
    }
  }

  getSnapshot = () => {
    if (this.cardDraft) this.publishCards();
    this.cardsShared = true;
    return this.snapshot;
  };
  subscribe = (cb: () => void) => { this.listeners.add(cb); return () => { this.listeners.delete(cb); }; };
  private connectionListeners = new Set<() => void>();
  subscribeConnection = (cb: () => void) => { this.connectionListeners.add(cb); return () => { this.connectionListeners.delete(cb); }; };
  /** Watches the cards, woken from the host frames themselves (a microtask), never from an animation frame: Chromium
   * runs no animation frames for a hidden or covered window, and the readers that must act while the app is in the
   * background (P5-N notifications and the dock badge, S19) would otherwise hear nothing until the person comes back.
   * Wakes are coalesced: the first change after a quiet spell wakes the watcher at once, later ones at most once per
   * intervalMs (one timer), each with what changed since the last wake, so a reader can look at those cards only. Thread
   * lines (a streamed answer) never wake it unless the host also changed the thread's card. */
  watchCards = (cb: (changes: CardChanges) => void, opts: { intervalMs?: number } = {}) => {
    const w: CardWatcher = { cb, intervalMs: opts.intervalMs ?? CARD_WATCH_INTERVAL_MS, all: true, ids: new Set(), scheduled: false, last: -Infinity, timer: null };
    this.cardWatchers.add(w);
    this.wakeCardWatcher(w); // a first look at everything
    return () => {
      this.cardWatchers.delete(w);
      if (w.timer !== null) clearTimeout(w.timer);
    };
  };
  private cardWatchers = new Set<CardWatcher>();
  /** Set while a card draft is published: its cards already woke the card watchers (writeCard). */
  private cardChangeIds: Set<string> | undefined;
  /** When any card watcher last woke: watchers share this clock after their first look, so the readers that wake while
   * the window is hidden (notifications, the dock badge) read the cards in the same tick, and the copy-on-write card map
   * is copied at most once per interval for all of them (review P2 on c647dd7). */
  private cardWakeAt = -Infinity;
  private runCardWatcher(w: CardWatcher) {
    w.scheduled = false;
    if (w.timer !== null) { clearTimeout(w.timer); w.timer = null; }
    if (!this.cardWatchers.has(w)) return;
    w.last = this.cardWakeAt = Date.now();
    const changes: CardChanges = { all: w.all, ids: w.ids };
    w.all = false;
    w.ids = new Set();
    w.cb(changes);
  }
  private wakeCardWatcher(w: CardWatcher) {
    if (w.scheduled) return;
    w.scheduled = true;
    const run = () => {
      if (!w.scheduled) return;
      // Only a watcher on the shared clock pulls its peers: a first look, or a watcher stopped before it ran, never wakes
      // the others early (review P2 on 3b043c9).
      const pulls = w.last !== -Infinity && this.cardWatchers.has(w);
      this.runCardWatcher(w);
      if (!pulls) return;
      // Watchers on the same interval that are waiting wake in this tick too (one read, one copy).
      for (const o of this.cardWatchers) if (o !== w && o.scheduled && o.timer !== null && o.intervalMs === w.intervalMs) this.runCardWatcher(o);
    };
    // A watcher's first look is at once; after that it follows the shared clock. Never longer than one interval: a wall
    // clock stepped back after the last wake must not hold the wake (review P3 on e7053fc).
    const last = w.last === -Infinity ? -Infinity : Math.max(w.last, this.cardWakeAt);
    const wait = Math.min(w.intervalMs, last + w.intervalMs - Date.now());
    if (wait <= 0) queueMicrotask(run);
    else w.timer = setTimeout(run, wait);
  }

  private notifyScheduled = false;
  private toolOutputTimer: ReturnType<typeof setTimeout> | null = null;
  private set(patch: Partial<HostSnapshot>) {
    const before = this.snapshot;
    this.snapshot = { ...this.snapshot, ...patch };
    if (this.cardWatchers.size > 0) {
      const a = before.state;
      const b = this.snapshot.state;
      const cards = a.cards !== b.cards;
      const other =
        a.bots !== b.bots || a.cardsCaughtUp !== b.cardsCaughtUp || a.cardsSubId !== b.cardsSubId || a.cardsResets !== b.cardsResets ||
        a.machinesReplaying !== b.machinesReplaying ||
        before.connection !== this.snapshot.connection || before.fromCache !== this.snapshot.fromCache;
      if ((cards || other) && !(cards && !other && this.cardChangeIds !== undefined)) {
        for (const w of this.cardWatchers) {
          w.all = true;
          this.wakeCardWatcher(w);
        }
      }
    }
    // At most one wake-up per animation frame (perf budget: a streamed answer sends many deltas per frame).
    // getSnapshot always returns the latest state; only the listeners wait. Without requestAnimationFrame (tests),
    // listeners run at once.
    if (typeof requestAnimationFrame !== "function") { this.notify(); return; }
    if (this.notifyScheduled) return;
    this.notifyScheduled = true;
    requestAnimationFrame(() => this.notifyNow());
  }
  /** Run a scheduled notify now (an animation frame that just published cards); the scheduled one then does nothing. */
  private notifyNow() {
    if (!this.notifyScheduled) return;
    this.notifyScheduled = false;
    this.notify();
  }
  private notify() {
    const perf = goat2PerfHook();
    const t0 = perf ? performance.now() : 0;
    // Listeners now see every tool-output delta received so far: a pending batch has nothing left to deliver.
    if (this.toolOutputTimer !== null) { clearTimeout(this.toolOutputTimer); this.toolOutputTimer = null; }
    for (const cb of this.listeners) cb();
    // mesh-30: how long the listeners (React's store reads and the renders they trigger) took.
    if (perf) perf("notify", { ms: performance.now() - t0, listeners: this.listeners.size });
  }
  /**
   * A tool-output delta (HostState.toolOutput): listeners wake at most once per TOOL_OUTPUT_BATCH_MS (PRD part3
   * toolcalls.md 6.6: tool output refreshes at most 10 times a second), or sooner with any other change.
   */
  private setToolOutput(state: HostState) {
    this.snapshot = { ...this.snapshot, state };
    if (this.notifyScheduled || this.toolOutputTimer !== null) return;
    this.toolOutputTimer = setTimeout(() => { this.toolOutputTimer = null; this.notify(); }, TOOL_OUTPUT_BATCH_MS);
  }
  private setState(state: HostState) { this.set({ state }); }

  private send(frame: ClientFrame) { this.transport.send(frame); }

  /** P1-01.5 (GOAT 1 #3472): the host refused this device. What it showed (cards, Bot chats, roster previews) leaves the
   * screen now and the cache, and the refusal is remembered until the host accepts this device (onState "open"). Like
   * v1's refuseConnection (keptPerComputerStore.ts:170-178): purge what was kept and start the reads over. */
  private onRefusal(reason: AccessRefusal) {
    if (this.cardPublishTimer !== null) { clearTimeout(this.cardPublishTimer); this.cardPublishTimer = null; }
    if (this.cardPublishFrame !== null && typeof cancelAnimationFrame === "function") cancelAnimationFrame(this.cardPublishFrame);
    this.cardPublishFrame = null;
    this.cardDraft = null;
    this.fullSync = null;
    this.closedThreads = [];
    this.cache?.setRefusal?.(reason);
    this.cache?.clear?.();
    this.set({ state: emptyState(), fromCache: false, accessRefused: reason });
  }

  private onState(s: ConnectionState) {
    if (this.cardDraft) this.publishCards();
    if (s === "open" || s === "connecting") {
      this.intentionallyClosed = false;
    }
    if (s === "open" && this.snapshot.accessRefused) {
      this.cache?.setRefusal?.(null);
      this.set({ accessRefused: null });
    }
    const prev = this.snapshot;
    if (prev.connection === "open" && s !== "open") this.clearBrowserOwners(null);
    const everConnected = prev.everConnected === true || s === "open";
    const disconnectCount =
      s === "closed" && prev.connection === "open" && !this.intentionallyClosed
        ? (prev.disconnectCount ?? 0) + 1
        : (prev.disconnectCount ?? 0);
    this.set({ connection: s, everConnected, disconnectCount, intentionallyClosed: this.intentionallyClosed });
    if (s !== prev.connection) for (const cb of this.connectionListeners) cb();
    if (s === "open") {
      this.resubscribingThreads = true;
      if (prev.state.cardsCaughtUp && !prev.fromCache) this.rememberUnfencedWatched(prev.state.cards);
      const cardsSubId = `cards-${++this.subCounter}`;
      let state = { ...this.snapshot.state, cardsSubId, cardsCaughtUp: false };
      // Resubscribe every watched thread from its cursor with a fresh subId (older frames become stale).
      this.resumedSubs.clear();
      const threads = { ...state.threads };
      for (const threadId of this.watched.keys()) {
        const prev = threads[threadId] ?? emptyThread(threadId, null);
        threads[threadId] = { ...prev, subId: `thread-${++this.subCounter}`, caughtUp: false, pageReqId: null, subscriptionError: null, subscriptionErrorCode: null };
      }
      state = { ...state, threads };
      this.setState(state);
      const after = this.snapshot.fromCache ? null : state.cardCursor;
      this.fullSync = after === null ? { subId: cardsSubId, cards: new Set(), bots: new Set() } : null;
      // includeRemote (R-D): remote machines' cards too; a machine-scoped cards_reset then resets that machine only
      // (store.ts). A host without remote cards ignores it and serves local cards.
      this.send({ type: "subscribe_cards", subId: cardsSubId, after, includeRemote: true });
      let resubscribed = threads;
      for (const t of Object.values(threads)) {
        if (!this.watched.has(t.threadId) || !t.subId) continue;
        const next = this.subscribeThreadView(t);
        if (next !== t) resubscribed = { ...resubscribed, [t.threadId]: next };
      }
      if (resubscribed !== threads) this.setState({ ...this.snapshot.state, threads: { ...this.snapshot.state.threads, ...resubscribed } });
      this.resubscribingThreads = false;
      this.flushOutbox();
      if (this.providerSubscribers() > 0) this.subscribeProviders();
      if (this.projectWatchers.size > 0) this.subscribeProjects();
      if (this.projectCloneWatchers.size > 0) this.subscribeProjectClones();
      if (this.fleetWatchers.size > 0) this.subscribeFleet();
      if (this.inboxWatchers.size > 0) {
        this.inboxResyncAttempts = 0;
        this.subscribeInbox();
      }
      if (this.usageWatchers > 0) this.subscribeUsage();
      this.phonesFeed.onOpen();
      this.artifactsFeed.onOpen();
      this.memoryFeed.onOpen();
      this.hostStatusFeed.onOpen();
      this.remoteSettingsFeeds.onOpen();
      this.remoteStorage.onOpen();
      this.machineInterest.onOpen();
      if (this.settingsWatchers.size > 0) this.subscribeSettings();
      if (this.cleanupWatchers.size > 0) this.subscribeStorageCleanup();
      for (const watch of this.terminalWatches) this.subscribeTerminal(watch);
      for (const watch of this.workspaceWatches) this.subscribeWorkspace(watch);
      for (const watch of this.pullRequestWatches) this.subscribePullRequestWatch(watch);
      for (const watch of this.vcsStatusWatches) this.subscribeVcsStatusWatch(watch);
      for (const watch of this.vcsBranchWatches) this.subscribeVcsBranchWatch(watch);
      for (const watch of this.previewFrameWatches) this.subscribePreviewFrameWatch(watch);
    } else if (s === "closed") {
      this.cleanupSubId = null;
      this.resetCleanupRuns();
      this.setCleanupFeed(NO_STORAGE_CLEANUP);
      this.remoteStorage.onClosed();
      this.inboxSubId = null;
      this.clearInboxPartial();
      this.inboxResyncAttempts = 0;
      this.clearInboxResyncTimer();
      this.usageSubId = null;
      for (const waiter of this.usagePending.values()) {
        clearTimeout(waiter.timer);
        waiter.resolve(null);
      }
      this.usagePending.clear();
      this.phonesFeed.onClosed();
      this.artifactsFeed.onClosed();
      this.memoryFeed.onClosed();
      this.hostStatusFeed.onClosed();
      this.remoteSettingsFeeds.onClosed();
      this.machineInterest.onClosed();
      this.resetMachineOpenStates();
      // The providers subscription ends with the connection: its list stays as history, a refusal does not carry over.
      if (this.providerSubscribers() > 0) {
        this.providersSubId = null;
        this.publishProviderFeed({ generation: this.providerFeed.generation + 1, status: "disconnected", refusal: null });
      }
      this.terminalSubs.clear();
      for (const watch of this.terminalWatches) watch.subId = null;
      this.workspaceSubs.clear();
      for (const watch of this.workspaceWatches) watch.subId = null;
      this.pullRequestSubs.clear();
      for (const watch of this.pullRequestWatches) watch.subId = null;
      this.vcsStatusSubs.clear();
      for (const watch of this.vcsStatusWatches) watch.subId = null;
      this.vcsBranchSubs.clear();
      for (const watch of this.vcsBranchWatches) watch.subId = null;
      this.previewDisconnectEpoch += 1;
      this.previewFrameSubs.clear();
      for (const watch of this.previewFrameWatches) {
        watch.subId = null;
        watch.onDisconnect?.();
      }
      this.terminalInput.clear();
      this.outbox.onDisconnect();
      for (const [reqId, resolve] of this.pending) {
        const readOnly = this.pendingReadOnly.delete(reqId);
        resolve({
          type: "command_result",
          reqId,
          ok: false,
          error: readOnly
            ? { code: "unavailable", reason: "disconnected", message: "Lost the connection to the host before it answered.", retryable: true }
            : { code: "unknown_outcome", reason: "disconnected", message: "Lost the connection before the host answered. The action may have completed; check its state before trying again.", retryable: false },
        });
      }
      this.pending.clear();
      this.pendingReadOnly.clear();
      this.gitActionProgressListeners.clear();
      this.forwardReadReqIds.clear();
      this.appearanceReqIds.clear();
      this.clientSettingsReqIds.clear();
      this.fleetUpdateReqIds.clear();
      for (const { reject, timer } of this.vcsPending.values()) {
        clearTimeout(timer);
        reject(new Error("Lost the connection to the host before it answered."));
      }
      this.vcsPending.clear();
      for (const waiter of this.agentPages.values()) { clearTimeout(waiter.timer); waiter.reject?.(new Error("Lost the connection to the host before it answered.")); }
      this.agentPages.clear();
      this.clearAllAgentCursorsInternal();
      this.clearBrowserOwners(null);
    }
  }

  private onFrame(frame: HostFrame) {
    // A refused device takes nothing from that host until it is accepted again (a late frame of the old socket).
    if (this.snapshot.accessRefused) return;
    if (frame.type === "browser_tab_owner" || frame.type === "browser_tab_owners_caught_up") {
      if (this.snapshot.state.threads[frame.threadId]?.subId !== frame.subId) return;
      if (frame.type === "browser_tab_owner") {
        if (frame.machine !== undefined) return;
        if (typeof frame.tabId !== "string" || !Number.isSafeInteger(frame.sequence) || frame.sequence < 1 || !Number.isSafeInteger(frame.generation) || frame.generation < 1 || typeof frame.owner !== "string") {
          this.clearBrowserOwners(frame.threadId);
          return;
        }
        const owners = this.browserOwners.get(frame.threadId) ?? new Map();
        const previous = owners.get(frame.tabId);
        if (previous && frame.sequence <= previous.sequence) return;
        owners.set(frame.tabId, frame); // Keep closed records as sequence watermarks until the next replay.
        this.browserOwners.set(frame.threadId, owners);
      } else {
        if (!this.browserOwners.has(frame.threadId)) this.browserOwners.set(frame.threadId, new Map());
        this.browserOwnersReady.set(frame.threadId, frame.ownerEpoch);
      }
      for (const listener of [...this.browserOwnerWatchers]) listener(frame);
      return;
    }
    if ((frame.type === "thread_caught_up" || frame.type === "thread_reset") && this.snapshot.state.threads[frame.threadId]?.subId === frame.subId) this.clearBrowserOwners(frame.threadId);
    if (frame.type === "error" && frame.subId && frame.code === "owner_stream_lagged") {
      for (const [id, view] of Object.entries(this.snapshot.state.threads)) if (view.subId === frame.subId) this.clearBrowserOwners(id);
    }
    if (this.hostStatusFeed.onFrame(frame)) return;
    if (frame.type === "error" && (frame.code === "bad_frame" || frame.code === "unknown_frame") && frame.reqId === undefined && frame.subId === undefined && this.clientSettingsReqIds.size > 0) {
      const message = frame.message ?? "";
      const rejectedType = /not a valid ([a-z_]+) frame/.exec(message)?.[1] ?? /unknown variant [`'"]([a-z_]+)[`'"]/.exec(message)?.[1];
      const named = [...this.clientSettingsReqIds].find(([, type]) => rejectedType === type);
      const sole = !rejectedType && this.pending.size === 1 ? this.clientSettingsReqIds.entries().next().value : undefined;
      const target = named ?? sole;
      if (target) {
        const [reqId] = target;
        this.clientSettingsReqIds.delete(reqId);
        const resolve = this.pending.get(reqId);
        this.pending.delete(reqId);
        resolve?.({ type: "command_result", reqId, ok: false, error: { code: "unavailable", reason: "unsupported", message: message || "Unsupported command on this host.", retryable: false } });
        return;
      }
      // An anonymous error without a command name cannot be attributed while requests overlap.
      if (!rejectedType) return;
    }
    if (frame.type === "error" && (frame.code === "bad_frame" || frame.code === "unknown_frame") && frame.reqId === undefined && frame.subId === undefined) {
      const msg = typeof frame.message === "string" ? frame.message : "";
      if (this.usageSubId !== null && msg.includes("subscribe_usage")) {
        this.usageSubId = null;
        this.set({ usageLedgerUnavailable: true });
        return;
      }
      if (this.usagePending.size > 0 && (msg.includes("query_usage") || (this.forwardReadReqIds.size === 0 && this.appearanceReqIds.size === 0 && this.fleetUpdateReqIds.size === 0))) {
        for (const [reqId, waiter] of [...this.usagePending]) {
          this.usagePending.delete(reqId);
          clearTimeout(waiter.timer);
          waiter.resolve(null);
        }
        return;
      }
    }
    if (frame.type === "error" && (frame.code === "bad_frame" || frame.code === "unknown_frame") && frame.reqId === undefined && frame.subId === undefined && this.appearanceReqIds.size > 0 && (this.clientSettingsReqIds.size === 0 || /(?:not a valid |unknown variant [`'\"])(?:read_appearance|update_appearance)/.test(frame.message ?? ""))) {
      for (const reqId of [...this.appearanceReqIds]) {
        this.appearanceReqIds.delete(reqId);
        const resolve = this.pending.get(reqId);
        if (resolve) {
          this.pending.delete(reqId);
          resolve({
            type: "command_result",
            reqId,
            ok: false,
            error: {
              code: "unavailable",
              reason: "unsupported",
              message: frame.message || "Unsupported command on this host.",
              retryable: false,
            },
          });
        }
      }
      return;
    }
    if (frame.type === "error" && frame.code === "bad_frame" && frame.reqId === undefined && frame.subId === undefined && this.fleetUpdateReqIds.size > 0) {
      const lowerMessage = (frame.message ?? "").toLowerCase();
      const matchedByCommand: string[] = [];
      for (const [reqId, commandType] of this.fleetUpdateReqIds) {
        if (lowerMessage.includes(commandType)) {
          matchedByCommand.push(reqId);
        }
      }
      const targetReqIds =
        matchedByCommand.length > 0
          ? matchedByCommand
          : this.forwardReadReqIds.size === 0
            ? [...this.fleetUpdateReqIds.keys()]
            : [];
      if (targetReqIds.length > 0) {
        for (const reqId of targetReqIds) {
          this.fleetUpdateReqIds.delete(reqId);
          const resolve = this.pending.get(reqId);
          if (resolve) {
            this.pending.delete(reqId);
            resolve({
              type: "command_result",
              reqId,
              ok: false,
              error: {
                code: "unavailable",
                reason: "unsupported",
                message: frame.message || "Unsupported command on this host.",
                retryable: false,
              },
            });
          }
        }
        return;
      }
    }
    if (frame.type === "error" && frame.code === "bad_frame" && frame.reqId === undefined && frame.subId === undefined && this.forwardReadReqIds.size > 0 && (this.clientSettingsReqIds.size === 0 || /(?:not a valid |unknown variant [`'\"])(?:rescan_global_skills|list_desktop_apps)/.test(frame.message ?? ""))) {
      for (const reqId of [...this.forwardReadReqIds]) {
        this.forwardReadReqIds.delete(reqId);
        const resolve = this.pending.get(reqId);
        if (resolve) {
          this.pending.delete(reqId);
          resolve({
            type: "command_result",
            reqId,
            ok: false,
            error: {
              code: "unavailable",
              reason: "unsupported",
              message: frame.message || "Unsupported command on this host.",
              retryable: false,
            },
          });
        }
      }
      return;
    }
    // Another machine's cleanup feed (its own subIds) first: the local branches below take every cleanup frame.
    if (this.remoteStorage.handleFrame(frame)) return;
    if (frame.type === "storage_cleanup_report") {
      if (frame.subId === this.cleanupSubId) this.setCleanupFeed({ ready: true, report: frame.report ?? null, run: this.cleanupFeed.run ?? null });
      return;
    }
    if (frame.type === "storage_cleanup_run") {
      if (frame.subId !== this.cleanupSubId) return;
      this.cleanupRunHighest = Math.max(this.cleanupRunHighest, frame.run.number);
      if (frame.run.state !== "running") {
        this.cleanupRunEnds.delete(frame.run.runId);
        this.cleanupRunEnds.set(frame.run.runId, frame.run);
        for (const id of this.cleanupRunEnds.keys()) {
          if (this.cleanupRunEnds.size <= 32) break;
          this.cleanupRunEnds.delete(id);
        }
      }
      this.setCleanupFeed({ ready: true, report: this.cleanupFeed.report, run: frame.run });
      return;
    }
    if (frame.type === "error" && frame.subId && frame.subId === this.cleanupSubId) {
      // The host refused the subscription (not_available until P5-W's slices): it is gone, so nothing to unsubscribe.
      this.cleanupSubId = null;
      this.resetCleanupRuns();
      this.setCleanupFeed(NO_STORAGE_CLEANUP);
      return;
    }
    if ((frame.type === "page" || frame.type === "error") && frame.reqId !== undefined) {
      const waiter = this.agentPages.get(frame.reqId);
      if (waiter) {
        this.agentPages.delete(frame.reqId);
        clearTimeout(waiter.timer);
        if (frame.type === "page") waiter.resolve?.(frame);
        else waiter.reject?.(new Error(frame.message || frame.code));
        return;
      }
    }
    if ((frame.type === "card_changed" || frame.type === "card_removed") && frame.subId === this.snapshot.state.cardsSubId) {
      const full = this.fullSync !== null && this.fullSync.subId === frame.subId ? this.fullSync : null;
      if (frame.type === "card_removed") {
        const removed = threadKey(frame.threadId, frame.machine);
        this.replayKnownUnfenced.delete(removed);
        this.writeCard(removed, null);
        return;
      }
      const key = threadKey(frame.card.id, frame.card.machine);
      const prev = (this.cardDraft?.cards ?? this.snapshot.state.cards)[key];
      if (full) full.cards.add(key);
      // A no-cursor catch-up replaces cached cards whatever their cardSeq (see fullSync); otherwise an older seq loses.
      else if (isStaleCardUpdate(prev, frame.card)) return;
      if (frame.card.fenced) this.replayKnownUnfenced.delete(key);
      // A fenced card (lane C C5-3) is stored as stopped, so the inbox, rail, badge, notifications, bot home and faces
      // all read it as stopped.
      this.writeCard(key, presentFenced(frame.card));
      return;
    }
    if ("threadId" in frame && "machine" in frame && frame.machine && typeof frame.threadId === "string") {
      frame = { ...frame, threadId: threadKey(frame.threadId, frame.machine) } as HostFrame;
    }
    // Every other frame sees the cards before it, except a thread's own stream (its lines, live text, token usage): those
    // never read unrelated cards, and publishing for them would undo the hidden cadence while a thread streams (review P1
    // on c35b7fb). If THIS thread has a pending ended-run clear in cardDraft (an earlier card_changed(idle/queued/failed)
    // before a new run's run.started / text_append), apply that thread's transient clear now without flushing cardDraft
    // so the delayed card publish cannot retroactively wipe the new run's live streaming text.
    const pendingEnd = this.cardDraft !== null && (frame.type === "thread_event" || frame.type === "thread_event_batch" || frame.type === "text_append") ? this.cardDraft.clearEnded.get(frame.threadId) : undefined;
    if (pendingEnd !== undefined && (frame.type === "thread_event" || frame.type === "thread_event_batch" || frame.type === "text_append")) {
      this.cardDraft!.clearEnded.delete(frame.threadId);
      this.clearThreadTransientNow(frame.threadId, pendingEnd);
    }
    if (this.cardDraft && !THREAD_STREAM_FRAMES.has(frame.type)) this.publishCards();
    this.applyFrame(frame);
  }

  private applyFrame(frame: HostFrame) {
    // Hot path: streaming text / tool-output deltas only ever fold through store.apply (never match feeds below).
    if (frame.type === "text_append") {
      const toolOutput = isToolOutputFrame(this.snapshot.state, frame);
      const { state, outgoing } = apply(this.snapshot.state, frame);
      if (state !== this.snapshot.state) {
        if (toolOutput) this.setToolOutput(state);
        else this.setState(state);
      }
      for (const f of outgoing) this.send(f);
      return;
    }
    if (
      frame.type === "vcs_commits" ||
      frame.type === "vcs_diff" ||
      frame.type === "vcs_patch" ||
      frame.type === "vcs_diff_file_contents" ||
      (frame.type === "error" && frame.reqId !== undefined && this.vcsPending.has(frame.reqId))
    ) {
      const reqId = frame.reqId;
      if (reqId === undefined) return;
      const waiter = this.vcsPending.get(reqId);
      if (!waiter) return;
      this.vcsPending.delete(reqId);
      clearTimeout(waiter.timer);
      if (frame.type === "error") waiter.reject(new Error(frame.message || frame.code));
      else waiter.resolve(frame);
      return;
    }
    if (frame.type === "workspace_watching" || frame.type === "workspace_changed" || (frame.type === "error" && frame.subId !== undefined && this.workspaceSubs.has(frame.subId))) {
      const watch = frame.subId === undefined ? undefined : this.workspaceSubs.get(frame.subId);
      watch?.receive(frame);
      if (frame.type === "workspace_changed" && watch) {
        const resolvedScope = this.resolveOptionalThreadScope(watch.scope);
        for (const cb of [...this.workspaceChangeListeners]) cb(watch.cwd, resolvedScope);
      }
      return;
    }
    if (frame.type === "error" && frame.code === "terminal_error" && frame.subId === undefined && frame.reqId === undefined) {
      const separator = frame.message.indexOf(":");
      if (separator <= 0) return;
      const terminalId = frame.message.slice(0, separator);
      const detail = frame.message.slice(separator);
      const affected = [...this.terminalSubs.values()].filter((watch) => watch.terminalId === terminalId);
      for (const watch of affected) watch.receive(frame);
      if (detail === TERMINAL_INPUT_OVERFLOW) {
        // The notice above is the one message: a paste it cut short ends without a second one.
        const queued = this.terminalInput.get(terminalId);
        if (queued) queued.overflowed = true;
        this.terminalInput.delete(terminalId);
        // Recover from the last output cursor and latest size without asking the user to reopen the drawer.
        for (const watch of affected) {
          if (this.terminalWatches.has(watch)) this.subscribeTerminal(watch);
        }
      }
      return;
    }
    if (frame.type === "terminal_output" || frame.type === "terminal_exited" || frame.type === "terminal_resized" || (frame.type === "error" && frame.subId !== undefined && this.terminalSubs.has(frame.subId))) {
      const watch = frame.subId === undefined ? undefined : this.terminalSubs.get(frame.subId);
      if (!watch || ("terminalId" in frame && frame.terminalId !== watch.terminalId)) return;
      if (frame.type === "terminal_output") watch.after = frame.cursor;
      watch.receive(frame);
      return;
    }
    if (this.remoteSettingsFeeds.handleFrame(frame)) return;
    // A host without the providers module refuses the subscription (error {subId, code: not_available}): tell the
    // provider screens so they say so instead of loading forever.
    if (frame.type === "error" && frame.subId !== undefined && frame.subId === this.providersSubId) {
      const message = frame.message || frame.code;
      this.publishProviderFeed({ status: "refused", refusal: message, providerHandoff: false });
      for (const cb of [...this.providerRefusalWatchers]) {
        if (!this.providerRefusalWatchers.has(cb)) continue;
        try { cb(message); } catch (error) { console.warn("[goat2] providers refusal watcher failed", error); }
      }
      return;
    }
    // A host that does not serve settings yet refuses the feed (error {subId, code: not_available}): watchers get null and
    // keep their own value.
    if (frame.type === "error" && frame.subId !== undefined && frame.subId === this.settingsSubId) {
      this.lastSettings = null;
      this.lastExternalMcpInjectionEnabled = false;
      this.notifySettingsWatchers(null);
      return;
    }
    if (frame.type === "settings") {
      if (frame.subId !== this.settingsSubId) return; // a stale subscription's settings
      this.lastSettings = frame.settings;
      this.lastExternalMcpInjectionEnabled = frame.externalMcpInjectionEnabled === true;
      this.notifySettingsWatchers(frame.settings);
      return;
    }
    if (frame.type === "keybindings_updated") {
      for (const cb of [...this.keybindingsWatchers]) cb(frame.rules);
      return;
    }
    if (frame.type === "appearance_updated") {
      this.lastAppearance = frame.appearance;
      for (const cb of [...this.appearanceWatchers]) cb(frame.appearance);
      return;
    }
    if (frame.type === "providers") {
      if (frame.subId !== this.providersSubId) return; // a stale subscription's list
      const providers = sanitizeProviderEntries(frame.providers);
      this.lastProviders = providers;
      this.publishProviderFeed({ status: "live", providers, refusal: null, providerHandoff: frame.providerHandoff === true });
      for (const cb of [...this.providerWatchers]) {
        if (!this.providerWatchers.has(cb)) continue;
        try { cb(providers); } catch (error) { console.warn("[goat2] providers watcher failed", error); }
      }
      return;
    }
    // Projects (C5-2c subscribe_projects): a host whose projects module has not landed refuses with not_available; the
    // views then show v1's no-project state with the reason instead of waiting.
    if (frame.type === "error" && frame.subId !== undefined && frame.subId === this.projectsSubId) {
      this.publishProjects({ projects: [], unavailable: frame.message || frame.code });
      return;
    }
    if (frame.type === "projects") {
      if (frame.subId !== this.projectsSubId) return; // a stale subscription's list
      this.publishProjects({ projects: frame.projects, unavailable: null });
      return;
    }
    if (frame.type === "error" && frame.subId !== undefined && frame.subId === this.projectClonesSubId) {
      this.publishProjectClones({ clones: [], unavailable: frame.message || frame.code });
      return;
    }
    if (frame.type === "project_clones") {
      if (frame.subId === this.projectClonesSubId) this.publishProjectClones({ clones: frame.clones, unavailable: null });
      return;
    }
    // Fleet (lane R-E): one whole snapshot per change, batched by the host; a refusal keeps the last snapshot shown.
    if (frame.type === "error" && frame.subId !== undefined && frame.subId === this.fleetSubId) {
      this.publishFleet({ snapshot: this.lastFleet?.snapshot ?? null, unavailable: frame.message || frame.code });
      return;
    }
    if (frame.type === "fleet") {
      if (frame.subId !== this.fleetSubId) return; // a stale subscription's snapshot
      // A machine's counters never step back to an older (storeEpoch, counterSeq) the host already moved past.
      const machines = orderFleetMachines(this.fleetCounters, frame.snapshot.machines, Date.now());
      const snapshot = machines === frame.snapshot.machines ? frame.snapshot : { ...frame.snapshot, machines: [...machines] };
      this.publishFleet({ snapshot, unavailable: null });
      return;
    }
    // Canonical inbox feed (subscribe_inbox, B-F09 / C5-20 / C5-31): supports whole and split snapshots.
    if (frame.type === "error" && frame.subId !== undefined && frame.subId === this.inboxSubId) {
      if (frame.code === "store_error") {
        this.scheduleInboxResync(frame.message || frame.code);
      } else {
        this.inboxSubId = null;
        this.clearInboxPartial();
        this.clearInboxResyncTimer();
        this.publishInbox({ loaded: false, items: [], unavailable: frame.message || frame.code });
      }
      return;
    }
    if (frame.type === "inbox") {
      if (frame.subId !== this.inboxSubId) return; // a stale subscription's snapshot
      if (!Array.isArray(frame.items)) {
        this.scheduleInboxResync("Received malformed inbox frame: items must be an array.");
        return;
      }
      if (frame.part === undefined) {
        if (this.inboxPartial !== null) {
          this.scheduleInboxResync("Received whole inbox frame during an incomplete split snapshot.");
          return;
        }
        if (frame.items.length > MAX_INBOX_ITEMS) {
          this.scheduleInboxResync(`Inbox snapshot exceeded item cap (${MAX_INBOX_ITEMS}).`);
          return;
        }
        this.inboxResyncAttempts = 0;
        this.publishInbox({
          loaded: true,
          items: frame.items,
          ...(frame.unreadable !== undefined ? { unreadable: frame.unreadable } : {}),
          unavailable: null,
        });
        return;
      }
      const { part } = frame;
      if (
        !part ||
        typeof part !== "object" ||
        Array.isArray(part) ||
        typeof part.snapshotId !== "string" ||
        part.snapshotId.length === 0 ||
        typeof part.index !== "number" ||
        !Number.isSafeInteger(part.index) ||
        part.index < 0 ||
        typeof part.last !== "boolean" ||
        (!part.last && frame.unreadable !== undefined)
      ) {
        this.scheduleInboxResync("Received invalid split inbox part metadata.");
        return;
      }
      if (part.index >= MAX_INBOX_PARTS) {
        this.scheduleInboxResync(`Split inbox snapshot exceeded part cap (${MAX_INBOX_PARTS}).`);
        return;
      }
      if (this.inboxPartial === null) {
        if (part.index !== 0) {
          this.scheduleInboxResync(`Expected first inbox part index 0, received ${part.index}.`);
          return;
        }
        if (frame.items.length > MAX_INBOX_ITEMS) {
          this.scheduleInboxResync(`Split inbox snapshot exceeded item cap (${MAX_INBOX_ITEMS}).`);
          return;
        }
        if (part.last) {
          this.inboxResyncAttempts = 0;
          this.publishInbox({
            loaded: true,
            items: frame.items,
            ...(frame.unreadable !== undefined ? { unreadable: frame.unreadable } : {}),
            unavailable: null,
          });
          return;
        }
        const items: DecisionItem[] = [];
        for (const item of frame.items) items.push(item);
        this.inboxPartial = { snapshotId: part.snapshotId, nextIndex: 1, items };
        this.armInboxPartialStallTimer(part.snapshotId, frame.subId);
        return;
      }
      if (part.snapshotId !== this.inboxPartial.snapshotId || part.index !== this.inboxPartial.nextIndex) {
        this.scheduleInboxResync(`Out-of-order inbox part ${part.snapshotId}#${part.index}.`);
        return;
      }
      if (this.inboxPartial.items.length + frame.items.length > MAX_INBOX_ITEMS) {
        this.scheduleInboxResync(`Split inbox snapshot exceeded item cap (${MAX_INBOX_ITEMS}).`);
        return;
      }
      for (const item of frame.items) this.inboxPartial.items.push(item);
      this.inboxPartial.nextIndex += 1;
      if (!part.last) {
        this.armInboxPartialStallTimer(part.snapshotId, frame.subId);
        return;
      }
      const completedItems = this.inboxPartial.items;
      this.clearInboxPartial();
      this.inboxResyncAttempts = 0;
      this.publishInbox({
        loaded: true,
        items: completedItems,
        ...(frame.unreadable !== undefined ? { unreadable: frame.unreadable } : {}),
        unavailable: null,
      });
      return;
    }
    // Usage ledger (subscribe_usage / query_usage): tolerate older hosts gracefully without breaking the WS connection.
    if (frame.type === "usage") {
      if (frame.subId === this.usageSubId) {
        const parsed = extractUsageLedgerSnapshot(frame.snapshot);
        this.set(parsed ? { usageLedger: parsed, usageLedgerUnavailable: false } : { usageLedgerUnavailable: true });
      }
      return;
    }
    if (frame.type === "error" && frame.subId !== undefined && frame.subId === this.usageSubId) {
      this.usageSubId = null;
      this.set({ usageLedgerUnavailable: true });
      return;
    }
    if (frame.type === "error" && frame.reqId !== undefined) {
      const waiter = this.usagePending.get(frame.reqId);
      if (waiter) {
        this.usagePending.delete(frame.reqId);
        clearTimeout(waiter.timer);
        waiter.resolve(null);
        return;
      }
    }
    if (frame.type === "computer_use_state") {
      const prev = this.snapshot.computerUseState ?? INITIAL_COMPUTER_USE_STATE;
      const reason = typeof frame.reason === "string" && frame.reason.trim().length > 0 ? frame.reason : null;
      const stoppedAt = typeof frame.stoppedAt === "number" && Number.isFinite(frame.stoppedAt) ? frame.stoppedAt : null;
      const next: ComputerUseStateSnapshot = {
        emergencyStopped: frame.emergencyStopped === true,
        reason,
        stoppedAt,
      };
      if (
        prev.emergencyStopped !== next.emergencyStopped ||
        prev.reason !== next.reason ||
        prev.stoppedAt !== next.stoppedAt
      ) {
        this.set({ computerUseState: next });
      }
      if (!prev.emergencyStopped && next.emergencyStopped && typeof window !== "undefined") {
        window.dispatchEvent(new CustomEvent("goat2:cua-emergency-stop", { detail: { reason } }));
      }
      return;
    }
    if (frame.type === "agent_cursor") {
      // Dedicated fast path: notify overlay & per-thread cursor subscribers without mutating HostSnapshot.
      const event: AgentCursorFrameEvent = {
        threadId: frame.threadId,
        snapshot: frame.snapshot,
        subId: frame.subId,
        ...(frame.machine !== undefined ? { machine: frame.machine } : {}),
      };
      const targetId = frame.snapshot.identity.targetId;
      const key = `${frame.threadId}\u0000${targetId}`;
      if (frame.snapshot.phase === "hidden" || frame.snapshot.phase === "yielded") {
        this.lastAgentCursors.delete(key);
      } else {
        this.lastAgentCursors.set(key, event);
      }
      for (const listener of this.agentCursorWatchers) listener(event);
      const view = this.snapshot.state.threads[frame.threadId];
      if (!view || view.subId !== frame.subId) return;
      let byTarget = this.threadAgentCursors.get(frame.threadId);
      const prev = byTarget?.get(targetId);
      if (prev === frame.snapshot) return;
      if (frame.snapshot.phase === "hidden") {
        if (byTarget?.delete(targetId)) {
          if (byTarget.size === 0) this.threadAgentCursors.delete(frame.threadId);
          this.notifyThreadAgentCursor(frame.threadId);
        }
        return;
      }
      if (!byTarget) {
        byTarget = new Map();
        this.threadAgentCursors.set(frame.threadId, byTarget);
      }
      // Re-insert so Map iteration order tracks recency (oldest -> newest).
      byTarget.delete(targetId);
      byTarget.set(targetId, frame.snapshot);
      this.notifyThreadAgentCursor(frame.threadId);
      return;
    }
    if (frame.type === "thread_reset" && this.snapshot.state.threads[frame.threadId]?.subId === frame.subId) {
      this.clearThreadAgentCursorsInternal(frame.threadId);
    }
    if (this.phonesFeed.onFrame(frame)) return;
    if (this.artifactsFeed.onFrame(frame)) return;
    if (this.memoryFeed.onFrame(frame)) return;
    if (frame.type === "error" && frame.subId !== undefined && this.pullRequestSubs.has(frame.subId)) {
      const watch = this.pullRequestSubs.get(frame.subId);
      this.pullRequestSubs.delete(frame.subId);
      if (watch) {
        if (watch.subId === frame.subId) watch.subId = null;
        watch.onError?.({ code: frame.code, message: frame.message || frame.code });
      }
      return;
    }
    if (frame.type === "pull_request_changed") {
      this.pullRequestSubs.get(frame.subId)?.cb(frame.detail);
      return;
    }
    if (frame.type === "error" && frame.subId !== undefined && this.vcsStatusSubs.has(frame.subId)) {
      const watch = this.vcsStatusSubs.get(frame.subId);
      this.vcsStatusSubs.delete(frame.subId);
      if (watch) {
        if (watch.subId === frame.subId) watch.subId = null;
        watch.onError?.({ code: frame.code, message: frame.message || frame.code });
      }
      return;
    }
    if (frame.type === "vcs_status_changed") {
      this.vcsStatusSubs.get(frame.subId)?.cb({
        cwd: frame.cwd,
        revision: frame.revision,
        ...(frame.updateKind !== undefined ? { updateKind: frame.updateKind } : {}),
        status: frame.status,
        ...(frame.machine !== undefined ? { machine: frame.machine } : {}),
      });
      return;
    }
    if (frame.type === "error" && frame.subId !== undefined && this.vcsBranchSubs.has(frame.subId)) {
      const watch = this.vcsBranchSubs.get(frame.subId);
      this.vcsBranchSubs.delete(frame.subId);
      if (watch) {
        if (watch.subId === frame.subId) watch.subId = null;
        watch.onError?.({ code: frame.code, message: frame.message || frame.code });
      }
      return;
    }
    if (frame.type === "vcs_branch_changed") {
      this.vcsBranchSubs.get(frame.subId)?.cb({
        cwd: frame.cwd,
        refName: frame.refName,
        isRepo: frame.isRepo,
        ...(frame.machine !== undefined ? { machine: frame.machine } : {}),
      });
      return;
    }
    if (frame.type === "error" && frame.subId !== undefined && this.previewFrameSubs.has(frame.subId)) {
      const watch = this.previewFrameSubs.get(frame.subId);
      this.previewFrameSubs.delete(frame.subId);
      if (watch) {
        if (watch.subId === frame.subId) watch.subId = null;
        // A preview whose stream failed (for a remote thread: its link to that machine) keeps no
        // picture from before it (fail closed), until a fresh frame.
        watch.onDisconnect?.();
        watch.cb({ type: "unavailable", reason: "unsupported" });
      }
      return;
    }
    if (
      frame.type === "error" &&
      frame.subId === undefined &&
      frame.code === "bad_frame" &&
      this.previewFrameSubs.size > 0 &&
      /subscribe_preview_frames/i.test(frame.message)
    ) {
      const active = [...this.previewFrameSubs.entries()];
      this.previewFrameSubs.clear();
      for (const [subId, watch] of active) {
        if (watch.subId === subId) watch.subId = null;
        watch.cb({ type: "unavailable", reason: "unsupported" });
      }
      return;
    }
    if (frame.type === "preview_frame") {
      this.previewFrameSubs.get(frame.subId)?.cb(frame.event);
      return;
    }
    if (frame.type === "live_view_control_changed") {
      this.notifyLiveViewControlListeners(frame.control);
      return;
    }
    if (frame.type === "git_action_progress") {
      this.gitActionProgressListeners.get(frame.reqId)?.(frame.event);
      return;
    }
    if (frame.type === "command_result") {
      this.gitActionProgressListeners.delete(frame.reqId);
      const usageWaiter = this.usagePending.get(frame.reqId);
      if (usageWaiter) {
        this.usagePending.delete(frame.reqId);
        clearTimeout(usageWaiter.timer);
        const parsed = frame.ok ? extractUsageLedgerFromCommandValue(frame.value) : null;
        if (parsed) this.set({ usageLedger: parsed, usageLedgerUnavailable: false });
        usageWaiter.resolve(parsed);
        return;
      }
      this.outbox.onResult(frame);
      const r = this.pending.get(frame.reqId);
      if (r) { this.pending.delete(frame.reqId); r(frame); }
      return;
    }
    if (frame.type === "cards_reset" && frame.subId === this.snapshot.state.cardsSubId) {
      recordCardsReset((this.snapshot.state.cardsResets ?? 0) + 1, frame.machine?.nodeId ?? null);
      goat2PerfHook()?.("cards_reset");
      if (!frame.machine && !this.snapshot.fromCache) this.rememberUnfencedWatched(this.snapshot.state.cards);
      // Only a full reset replaces the cached view; a machine's reset leaves the local cards as they are.
      if (this.snapshot.fromCache && !frame.machine) this.set({ fromCache: false });
    }
    if (this.applyFullSync(frame)) return;
    if (frame.type === "thread_caught_up" && this.retryUnderNewReplayRule(frame)) return;
    const toolOutput = isToolOutputFrame(this.snapshot.state, frame);
    const { state, outgoing } = apply(this.snapshot.state, frame);
    if (state !== this.snapshot.state) {
      if (toolOutput) this.setToolOutput(state);
      else this.setState(state);
    }
    for (const f of outgoing) this.send(f);
    if (frame.type === "thread_event" && frame.line.type === "input.accepted") {
      this.outbox.onAccepted(new Set([(frame.line as Extract<LogLine, { type: "input.accepted" }>).clientRequestId]));
    }
    if (frame.type === "thread_event_batch") {
      const accepted = collectAcceptedClientRequestIds(frame.lines, { includeEmpty: true });
      if (accepted.size > 0) this.outbox.onAccepted(accepted);
    }
    if (frame.type === "thread_caught_up") this.saveCache();
    if (frame.type === "cards_caught_up" && frame.subId === this.snapshot.state.cardsSubId) {
      this.replayKnownUnfenced.clear();
      this.set({ fromCache: false });
      const perf = goat2PerfHook();
      if (perf) perf("cards_caught_up", { cards: Object.keys(this.getSnapshot().state.cards).length });
      this.saveCache();
      this.flushOutbox();
      this.subscribeViewsWaitingForTheirMachine();
    }
  }

  /** Watched remote threads whose subscribe waited for their card's machine (a refusal emptied the cards, P1-01.5):
   * their cards are back once the feed has caught up, so they subscribe on their machine now. */
  private subscribeViewsWaitingForTheirMachine() {
    if (this.cardDraft) this.publishCards();
    const s = this.snapshot.state;
    let threads: Record<string, ThreadView> | null = null;
    for (const [threadId, view] of Object.entries(s.threads)) {
      if (view.subscriptionError !== REMOTE_MACHINE_UNAVAILABLE || !view.subId || !this.watched.has(threadId)) continue;
      if (!s.cards[threadId]?.machine) continue;
      (threads ??= { ...s.threads })[threadId] = this.subscribeThreadView({ ...view, subscriptionError: null, subscriptionErrorCode: null });
    }
    if (threads) this.setState({ ...this.snapshot.state, threads });
  }

  /** The no-cursor subscription's answer (see fullSync). True when the frame is handled here. */
  private applyFullSync(frame: HostFrame): boolean {
    const full = this.fullSync;
    if (!full || !("subId" in frame) || frame.subId !== full.subId) return false;
    const s = this.snapshot.state;
    switch (frame.type) {
      // card_changed is applied (and recorded in full.cards) by onFrame's card draft.
      case "bot_changed":
        full.bots.add(frame.bot.botId);
        return false;
      case "cards_reset":
        // A machine-scoped reset forgets only that machine's cards (its fresh ones follow); a full one forgets all.
        if (frame.machine) {
          const nodeId = frame.machine.nodeId;
          for (const id of full.cards) if (s.cards[id]?.machine?.nodeId === nodeId) full.cards.delete(id);
          return false;
        }
        full.cards.clear();
        full.bots.clear();
        return false;
      case "cards_caught_up": {
        let droppedCard = false;
        for (const id in s.cards) {
          if (!full.cards.has(id)) { droppedCard = true; break; }
        }
        let cards = s.cards;
        if (droppedCard) {
          const kept: Record<string, ThreadCard> = {};
          for (const id in s.cards) {
            const c = s.cards[id];
            if (c && full.cards.has(id)) kept[id] = c;
          }
          cards = kept;
        }
        let droppedBot = false;
        for (const id in s.bots) {
          if (!full.bots.has(id)) { droppedBot = true; break; }
        }
        let bots = s.bots;
        if (droppedBot) {
          const kept: typeof s.bots = {};
          for (const id in s.bots) {
            const b = s.bots[id];
            if (b && full.bots.has(id)) kept[id] = b;
          }
          bots = kept;
        }
        this.fullSync = null;
        // The host's answer is complete: the cached view is replaced (the real host sends no cards_reset here, which
        // is what cleared fromCache before, so the "Updating" line would never go away).
        this.set({ state: cards === s.cards && bots === s.bots ? s : { ...s, cards, bots }, fromCache: false });
        return false;
      }
      default:
        return false;
    }
  }

  private saveCache() {
    if (!this.cache || this.snapshot.accessRefused) return;
    const allCards = this.snapshot.state.cards;
    const cardList = Object.values(allCards);
    let cards: Record<string, ThreadCard>;
    if (cardList.length <= CACHE_CARDS_MAX) {
      cards = allCards;
      this.cardsShared = true;
    } else {
      const priority: ThreadCard[] = [];
      const running: ThreadCard[] = [];
      const rest: ThreadCard[] = [];
      for (const c of cardList) {
        if (c.kind === "bot" || Boolean(c.pinnedAt) || c.status === "needs_you" || (c.openAsks ?? 0) > 0 || (c.openResends ?? 0) > 0) {
          priority.push(c);
        } else if (c.status === "running") {
          // Running work next (docs/lanes/goat2_fleet_scale_100.md W5): at 100 machines the first paint after a
          // restart shows the threads in flight, not only the newest idle ones; waiting ones still come first.
          running.push(c);
        } else {
          rest.push(c);
        }
      }
      const byRecent = (a: ThreadCard, b: ThreadCard) => b.updatedAt.localeCompare(a.updatedAt) || b.id.localeCompare(a.id);
      priority.sort(byRecent);
      running.sort(byRecent);
      rest.sort(byRecent);
      const selected = [...priority, ...running, ...rest].slice(0, CACHE_CARDS_MAX);
      cards = Object.fromEntries(selected.map((c) => [threadKey(c.id, c.machine), c]));
    }
    const lines: Record<string, LogLine[]> = {};
    const replayRules: Record<string, number> = {};
    const threadEntries = Object.values(this.snapshot.state.threads)
      .filter((t) => t.lines.length > 0)
      .sort((a, b) => {
        const ua = allCards[a.threadId]?.updatedAt ?? "";
        const ub = allCards[b.threadId]?.updatedAt ?? "";
        return ub.localeCompare(ua) || b.threadId.localeCompare(a.threadId);
      })
      .slice(0, CACHE_THREADS_MAX);
    for (const t of threadEntries) {
      lines[t.threadId] = t.lines.slice(-CACHE_LINES);
      if (t.replayRule !== undefined) replayRules[t.threadId] = t.replayRule;
    }
    this.cache.save({ cards, bots: this.snapshot.state.bots, lines, replayRules });
  }

  /** Send subscribe_thread for this view: from its cursor, or without one when its kept lines cannot be trusted. A
   * finished thread whose kept lines hold no input.accepted (kept under an older replay rule, or a cache tail cut inside
   * a long turn) would open with its question missing (G28), so it starts again from the host's replay start. Returns
   * the view to keep (emptied when it starts again). */
  private subscribeThreadView(view: ThreadView): ThreadView {
    if (!view.subId) return view;
    const card = this.snapshot.state.cards[view.threadId];
    const finished = card !== undefined && !card.activeRunId && card.latestRunOutcome != null;
    const questionless = view.lines.length > 0 && !view.lines.some((line) => line.type === "input.accepted");
    const fresh = view.cursor !== null && ((finished && questionless) || (card?.forkedFrom != null && view.inherited === undefined));
    const base = fresh ? { ...emptyThread(view.threadId, view.subId), resetCount: view.resetCount + 1 } : view;
    const next: ThreadView = card?.forkedFrom && base.inherited === undefined ? { ...base, inheritedStatus: "loading" } : base;
    if (next.cursor) this.resumedSubs.add(view.subId);
    const parts = threadKeyParts(next.threadId);
    const machine = parts ? this.snapshot.state.cards[next.threadId]?.machine : undefined;
    if (parts && !machine) return { ...next, subscriptionError: REMOTE_MACHINE_UNAVAILABLE };
    // Replay in batches (up to 128 lines a frame): one store update per batch instead of one per line.
    this.send({ type: "subscribe_thread", subId: view.subId, threadId: parts?.threadId ?? next.threadId, after: next.cursor, includeInherited: true, acceptBatches: true, ...(machine ? { machine } : {}) });
    return next;
  }

  /** thread_caught_up of a subscription resumed from kept lines: when the host's replay rule differs from the one the
   * lines were kept under, they are dropped and the thread subscribes again without a cursor. True when it did. */
  private retryUnderNewReplayRule(frame: FrameOf<HostFrame, "thread_caught_up">): boolean {
    if (!this.resumedSubs.delete(frame.subId)) return false;
    const view = this.snapshot.state.threads[frame.threadId];
    if (!view || view.subId !== frame.subId || (view.replayRule ?? 0) === (frame.replayRule ?? 0)) return false;
    this.send({ type: "unsubscribe", subId: frame.subId });
    const subId = `thread-${++this.subCounter}`;
    const fresh: ThreadView = { ...emptyThread(view.threadId, subId), resetCount: view.resetCount + 1, ...(this.snapshot.state.cards[view.threadId]?.forkedFrom ? { inheritedStatus: "loading" as const } : {}) };
    const state = dropToolOutput(this.snapshot.state, view.threadId);
    const next = this.subscribeThreadView(fresh);
    this.setState({ ...state, threads: { ...state.threads, [view.threadId]: next } });
    return true;
  }

  resolveTarget = (t: OutboxTarget): string | null => {
    if (this.cardDraft) this.publishCards();
    if (t.threadId) return t.threadId;
    if (t.botId) {
      const bot = this.snapshot.state.bots[t.botId];
      if (bot) return bot.sessionThreadId;
      this.cardsShared = true;
      const row = botRows(this.snapshot.state).find((r) => r.botId === t.botId);
      return row?.threadId ?? null;
    }
    return null;
  };

  private rememberUnfencedWatched(cards: Readonly<Record<string, ThreadCard>>) {
    for (const key of this.watched.keys()) {
      const card = cards[key];
      if (card && !card.machine && !card.fenced) this.replayKnownUnfenced.add(key);
      else this.replayKnownUnfenced.delete(key);
    }
  }

  /** Where an outbox entry can go now: its thread, or null while it must wait. A fenced thread waits (lane C C5-3: the
   * host takes nothing for it until GOAT restarts), as does a remote thread whose machine replays its cards. While
   * cards replay, only a watched, subscribed local thread known unfenced before the replay takes input; others wait
   * for catch-up, when a replayed fence or removal is known. */
  private sendTarget = (t: OutboxTarget, clientRequestId: string): string | null => {
    const threadId = this.resolveTarget(t);
    if (threadId === null || this.resubscribingThreads) {
      recordSendTrace({ clientRequestId, stage: "target_fence", targetResolved: threadId !== null, targetFenced: false });
      return null;
    }
    const state = this.snapshot.state;
    const key = t.machine ? threadKey(threadId, t.machine) : threadId;
    const card = state.cards[key];
    const fenced = Boolean(card?.fenced);
    recordSendTrace({ clientRequestId, stage: "target_fence", targetResolved: threadId !== null, targetFenced: fenced });
    if (fenced) return null;
    const remote = t.machine?.nodeId ?? threadKeyParts(key)?.nodeId ?? card?.machine?.nodeId;
    if (remote && state.machinesReplaying?.includes(remote)) return null;
    if (!state.cardsCaughtUp) {
      const view = state.threads[key];
      if (remote || !this.watched.has(key) || !view?.subId || view.subscriptionError || !this.replayKnownUnfenced.has(key)) return null;
    }
    return threadId;
  };

  private checkOutboxEntryCapability = (entry: OutboxEntry): "defer" | string | null => {
    // S5c-C2: a one-reply model override goes only to a host that runs the bot model policy; an older host would
    // ignore the field and answer on the thread's own model, the silent switch B1 forbids.
    if (entry.modelOverride) {
      if (this.botModelPolicySupported === null) return "defer";
      if (!this.botModelPolicySupported) return "This host can't switch the model for one reply. Update GOAT on it to use this.";
    }
    if (!hasRemoteThreadContextRecord(entry.contextRecords)) return null;
    if (this.remoteThreadContextSupported === null) return "defer";
    return remoteThreadContextUnsupportedError(
      entry.contextRecords ?? [],
      this.remoteThreadContextSupported,
      getWebLocale(),
    );
  };

  private flushOutbox() {
    const machinesReplaying = this.snapshot.state.machinesReplaying ?? [];
    const machinesReplayingDigests = machinesReplaying.slice(0, 100).map(sendTraceDigest);
    for (const entry of this.outbox.list()) {
      if (entry.status === "queued") recordSendTrace({ clientRequestId: entry.clientRequestId, stage: "flush_gate", connectionOpen: this.snapshot.connection === "open", cardsCaughtUp: this.snapshot.state.cardsCaughtUp, machinesReplayingCount: machinesReplaying.length, machinesReplayingDigests });
    }
    if (this.snapshot.connection !== "open") return;
    this.outbox.flush(this.sendTarget, (f) => this.send(f), this.checkOutboxEntryCapability);
  }

  /** Send a message: shows at once (outbox), goes out once the socket is up. */
  sendMessage(
    target: OutboxTarget,
    text: string,
    mode: InputModeKnown,
    attachments?: ReadonlyArray<import("@goat2/contracts-rs").ChatAttachmentInput>,
    contextRecords?: ReadonlyArray<ComposerContextRecord>,
    modelOverride?: import("@goat2/contracts-rs").PolicyReplyOverride,
  ) {
    const entry = this.outbox.add(target, text, mode, attachments, contextRecords, modelOverride);
    if (mode === "steer") this.noteSteerSent(target, entry.clientRequestId);
    this.flushOutbox();
    return entry;
  }
  /** The moment a steer was sent, on its thread view's clock (firstSeen.ts): its bubble stays below what showed before. */
  private noteSteerSent(target: OutboxTarget, clientRequestId: string) {
    const threadId = this.resolveTarget(target);
    if (threadId === null) return;
    const key = target.machine ? threadKey(threadId, target.machine) : threadId;
    const state = this.snapshot.state;
    const view = state.threads[key];
    if (!view) return;
    const next = withFirstSeen(view, sendSeenKey(clientRequestId));
    if (next !== view) this.setState({ ...state, threads: { ...state.threads, [key]: next } });
  }
  resend(clientRequestId: string) {
    // A fenced thread takes nothing until GOAT restarts: the message keeps its state (and its Delete), never "Sent"
    // (fenced review round 2).
    const entry = this.outbox.list().find((e) => e.clientRequestId === clientRequestId);
    const threadId = entry ? this.resolveTarget(entry.target) : null;
    const key = threadId !== null && entry?.target.machine ? threadKey(threadId, entry.target.machine) : threadId;
    if (key !== null && this.snapshot.state.cards[key]?.fenced) return;
    const open = this.snapshot.connection === "open";
    this.outbox.resend(clientRequestId, open, this.sendTarget, (f) => this.send(f), this.checkOutboxEntryCapability);
  }
  discard(clientRequestId: string) { this.outbox.remove(clientRequestId); }

  private remotePanelsOutdatedError(machine: MachineRef) {
    const label = machine.name.trim() || machine.nodeId;
    return {
      code: "unavailable" as const,
      reason: "remote_outdated",
      message: `This host runs an older GOAT 2; update it to use remote Files, terminal and Git on ${label}.`,
      retryable: false,
    };
  }

  private remotePanelCapabilityBlock(body: CommandBody) {
    if (this.remotePanels) return null;
    const machine = (body as { machine?: MachineRef }).machine;
    if (!machine) return null;
    const isThreadScopedListRefs =
      body.type === "list_refs" && Boolean((body as { threadId?: string }).threadId);
    if (!HostClient.REMOTE_PANEL_COMMAND_TYPES.has(body.type) && !isThreadScopedListRefs) {
      return null;
    }
    // Another machine's own CLIs (Settings > Source Control, no thread) are a settings read, gated below.
    if (body.type === "forge_providers" && !(body as { threadId?: string }).threadId) return null;
    return this.remotePanelsOutdatedError(machine);
  }

  private remoteSettingsCapabilityBlock(body: CommandBody): CommandError | null {
    if (body.type === "run_storage_cleanup" || body.type === "subscribe_storage_cleanup") {
      const target = (body as { machine?: MachineRef }).machine;
      return target && this.remoteStorageSupported !== true ? remoteStorageOutdatedError(target) : null;
    }
    if (HostClient.REMOTE_PROVIDER_SETUP_COMMAND_TYPES.has(body.type)) {
      const target = (body as { machine?: MachineRef }).machine;
      return target && !this.remoteProviderSetup ? remoteSettingsOutdatedError(target) : null;
    }
    if (body.type === "upsert_mcp_server") {
      const target = (body as { machine?: MachineRef }).machine;
      return target && !this.remoteMcpEdit ? remoteSettingsOutdatedError(target) : null;
    }
    if (
      body.type === "forge_github_app" ||
      (body.type === "forge_providers" && !(body as { threadId?: string }).threadId)
    ) {
      const target = (body as { machine?: MachineRef }).machine;
      return target && !this.remoteSourceControl ? remoteSettingsOutdatedError(target) : null;
    }
    if (
      body.type === "computer_use_permissions" ||
      body.type === "list_computer_use_apps" ||
      body.type === "revoke_computer_use_app"
    ) {
      const target = (body as { machine?: MachineRef }).machine;
      return target && !this.remoteComputerUse ? remoteSettingsOutdatedError(target) : null;
    }
    if (body.type === "device_settings") {
      const target = (body as { machine?: MachineRef }).machine;
      return target && !this.remoteDevices ? remoteSettingsOutdatedError(target) : null;
    }
    if (body.type === "list_secrets" || body.type === "create_secret" || body.type === "rotate_secret" || body.type === "revoke_secret") {
      const target = (body as { machine?: MachineRef }).machine;
      return target && !this.remoteSecrets ? remoteSettingsOutdatedError(target) : null;
    }
    if (body.type.startsWith("memory_") && body.type !== "memory_turn_receipt") {
      const target = (body as { machine?: MachineRef }).machine;
      return target && !this.remoteMemory ? remoteSettingsOutdatedError(target) : null;
    }
    if (body.type === "fleet_routing") {
      const target = (body as { machine?: MachineRef }).machine;
      return target && !this.remoteFleetRouting ? remoteSettingsOutdatedError(target) : null;
    }
    if (HostClient.REMOTE_BOT_COMMAND_TYPES.has(body.type)) {
      const target = (body as { machine?: MachineRef }).machine;
      return target && !this.remoteBots ? remoteSettingsOutdatedError(target) : null;
    }
    if (
      HostClient.REMOTE_SKILLS_MCP_COMMAND_TYPES.has(body.type) &&
      !(body as { threadId?: string }).threadId
    ) {
      const target = (body as { machine?: MachineRef }).machine;
      return target && !this.remoteSkillsMcp ? remoteSettingsOutdatedError(target) : null;
    }
    const machine = (body as { machine?: MachineRef }).machine;
    if (machine && HostClient.REMOTE_PROVIDER_FLOW_COMMAND_TYPES.has(body.type) && this.remoteProviderFlowsSupported !== true) {
      return remoteProviderFlowsOutdatedError(machine);
    }
    if (this.remoteSettings) return null;
    if (!machine) return null;
    if (!HostClient.REMOTE_SETTINGS_COMMAND_TYPES.has(body.type)) return null;
    return remoteSettingsOutdatedError(machine);
  }

  /** This host runs provider sign-in and ACP registry steps on another machine (host_status
   * remoteProviderFlows); null until a status arrives. */
  remoteProviderFlowsCapability(): boolean | null {
    return this.remoteProviderFlowsSupported;
  }

  /**
   * A thread-scoped command the host does not forward, for a thread on another machine (REMOTE_THREAD_OPS in
   * @goat2/contracts-rs): refused with its reason before it reaches this host, which does not have the thread and would
   * refuse it (thread_not_found) or act on a local thread with the same id. A local thread with that id wins, as in
   * findThreadCard; a machine-scoped key (threadKey) or an explicit machine always names the remote thread.
   */
  private remoteThreadOpBlock(body: CommandBody): CommandError | null {
    const threadId = (body as { threadId?: unknown }).threadId;
    if (typeof threadId !== "string") return null;
    const op = remoteThreadOp(body.type, this.remoteHostCapabilities());
    if (op?.remote !== "unsupported") return null;
    const { machine } = this.resolveThreadTarget(threadId, (body as { machine?: MachineRef }).machine);
    if (!machine) return null;
    return { code: "failed_precondition", reason: "remote_unsupported", message: remoteThreadOpRefusal(op, machine.name || machine.nodeId), retryable: false };
  }

  /**
   * A frame the host forwards (REMOTE_THREAD_OPS owner) for a thread on another machine leaves with the thread's own
   * id and machine, whichever caller built it (a card id or a machine-scoped key, without machine). A local thread
   * with the same id wins (resolveThreadTarget), and an explicit machine is kept.
   */
  private scopeRemoteThreadBody<T extends CommandBody>(body: T): T {
    const threadId = (body as { threadId?: unknown }).threadId;
    if (typeof threadId !== "string" || (body as { machine?: unknown }).machine) return body;
    if (remoteThreadOp(body.type, this.remoteHostCapabilities())?.remote !== "owner") return body;
    const target = this.resolveThreadTarget(threadId);
    return target.machine ? { ...body, threadId: target.threadId, machine: target.machine } : body;
  }

  private syncDeferredRemotePanelWatches() {
    for (const watch of this.workspaceWatches) {
      if (watch.subId !== null) continue;
      const scope = this.workspaceScope(watch.scope);
      if (!scope.machine) continue;
      if (this.remotePanels) {
        this.subscribeWorkspace(watch);
      } else if (this.remotePanelsSupported === false) {
        const err = this.remotePanelsOutdatedError(scope.machine);
        watch.receive({ type: "error", code: err.reason, message: err.message });
      }
    }
    for (const watch of this.terminalWatches) {
      if (watch.subId !== null) continue;
      const resolved = this.resolveTerminalScope(watch.terminalId, watch.scope);
      if (!resolved.machine) continue;
      if (this.remotePanels) {
        this.subscribeTerminal(watch);
      } else if (this.remotePanelsSupported === false) {
        const err = this.remotePanelsOutdatedError(resolved.machine);
        watch.receive({ type: "error", code: err.reason, message: err.message });
      }
    }
    for (const watch of this.pullRequestWatches) {
      if (watch.subId !== null) continue;
      const scope = this.panelThreadFields(watch.threadId, watch.machine);
      if (!scope.machine) continue;
      if (this.remotePanels) {
        this.subscribePullRequestWatch(watch);
      } else if (this.remotePanelsSupported === false) {
        const err = this.remotePanelsOutdatedError(scope.machine);
        watch.onError?.({ code: err.reason, message: err.message });
      }
    }
    for (const watch of this.vcsStatusWatches) {
      if (watch.subId !== null) continue;
      const scope = this.panelThreadFields(watch.threadId, watch.machine);
      if (!scope.machine) continue;
      if (this.remotePanels) {
        this.subscribeVcsStatusWatch(watch);
      } else if (this.remotePanelsSupported === false) {
        const err = this.remotePanelsOutdatedError(scope.machine);
        watch.onError?.({ code: err.reason, message: err.message });
      }
    }
    for (const watch of this.vcsBranchWatches) {
      if (watch.subId !== null) continue;
      const scope = this.panelThreadFields(watch.threadId, watch.machine);
      if (!scope.machine) continue;
      if (this.remotePanels) {
        this.subscribeVcsBranchWatch(watch);
      } else if (this.remotePanelsSupported === false) {
        const err = this.remotePanelsOutdatedError(scope.machine);
        watch.onError?.({ code: err.reason, message: err.message });
      }
    }
  }

  /** Any other command; resolves with its command_result (or a local failure when not connected). */
  command<T extends CommandBody>(body: T, clientRequestId = newId(), options?: CommandOptions): Promise<CommandResult> {
    const reqId = newId();
    if (this.snapshot.connection !== "open") {
      return Promise.resolve({ type: "command_result", reqId, ok: false, error: { code: "unavailable", reason: "not_connected", message: "Not connected to the host.", retryable: true } });
    }
    const capabilityBlock = this.remotePanelCapabilityBlock(body);
    if (capabilityBlock) {
      return Promise.resolve({ type: "command_result", reqId, ok: false, error: capabilityBlock });
    }
    const remoteSettingsBlock = this.remoteSettingsCapabilityBlock(body);
    if (remoteSettingsBlock) {
      return Promise.resolve({ type: "command_result", reqId, ok: false, error: remoteSettingsBlock });
    }
    if (body.type === "merge_back") {
      const source = this.resolveThreadTarget(body.threadId, body.machine);
      const sourceKey = threadKeyParts(body.threadId);
      const targetKey = threadKeyParts(body.targetThreadId);
      if ((sourceKey && sourceKey.nodeId !== source.machine?.nodeId) ||
          (targetKey && targetKey.nodeId !== source.machine?.nodeId)) {
        return Promise.resolve({ type: "command_result", reqId, ok: false, error: {
          code: "failed_precondition", reason: "cross_machine_merge", retryable: false,
          message: "Merge-back requires the fork and its origin to be on the same machine.",
        } });
      }
      // A raw targetThreadId is relative to the fork owner. The owner checks its lineage.
      body = { ...body, ...source, targetThreadId: targetKey?.threadId ?? body.targetThreadId };
    } else if (body.type === "memory_turn_receipt") {
      const source = threadKeyParts(body.threadId);
      if (source && body.machine && source.nodeId !== body.machine.nodeId) {
        return Promise.resolve({ type: "command_result", reqId, ok: false, error: {
          code: "failed_precondition", reason: "conflicting_machine", retryable: false,
          message: "The memory receipt must be read from its thread’s machine.",
        } });
      }
      body = { ...body, ...this.resolveThreadTarget(body.threadId, body.machine) };
    }
    const remoteBlock = this.remoteThreadOpBlock(body);
    if (remoteBlock) {
      return Promise.resolve({ type: "command_result", reqId, ok: false, error: remoteBlock });
    }
    const deleteArchive = this.scopeRemoteDeleteArchive(body);
    if ("error" in deleteArchive) {
      return Promise.resolve({ type: "command_result", reqId, ok: false, error: deleteArchive.error });
    }
    body = this.scopeRemoteThreadBody(deleteArchive.body);
    const retain = options?.retainWhileConnected === true || body.type === "fork_thread" || body.type === "start_thread" ||
      body.type === "git_run_action" || body.type === "remove_worktree" || body.type === "delete_thread";
    // This read also goes through the generic command path in the thread details panel.
    const readOnly = options?.readOnly === true || body.type === "list_computer_use_apps" || body.type === "memory_turn_receipt";
    const effectiveTimeoutMs =
      options?.timeoutMs !== undefined && this.commandTimeoutMs === HostClient.DEFAULT_COMMAND_TIMEOUT_MS
        ? options.timeoutMs
        : this.commandTimeoutMs;
    return new Promise((resolve) => {
      // Retained commands (fork_thread, start_thread, git actions, worktree removal, thread deletion, slow cold-start
      // git_status) stay pending while connected; other commands time out after a bound (read-only: retryable
      // timeout; writes: unknown_outcome).
      const timer = retain ? null : setTimeout(() => {
        if (!this.pending.delete(reqId)) return;
        this.pendingReadOnly.delete(reqId);
        this.gitActionProgressListeners.delete(reqId);
        resolve({
          type: "command_result",
          reqId,
          ok: false,
          error: readOnly
            ? { code: "timeout", reason: "no_answer", message: "Timed out waiting for the host to respond.", retryable: true }
            : { code: "unknown_outcome", reason: "no_answer", message: "No answer from the host yet; it may still apply. Check before trying again.", retryable: false },
        });
      }, effectiveTimeoutMs);
      if (readOnly) this.pendingReadOnly.add(reqId);
      if (options?.onGitActionProgress) {
        this.gitActionProgressListeners.set(reqId, options.onGitActionProgress);
      }
      this.pending.set(reqId, (r) => {
        if (timer !== null) clearTimeout(timer);
        this.pendingReadOnly.delete(reqId);
        this.gitActionProgressListeners.delete(reqId);
        resolve(r);
      });
      this.send({ ...body, reqId, clientRequestId } as unknown as ClientFrame);
    });
  }

  /** Where attachment bytes are POSTed: the host page's origin, or the demo host's own (C5-36). */
  get uploadHttpBase(): string | null { return hostHttpBase() ?? this.transport.uploadHttpBase ?? null; }

  async createAttachmentUploadUrl(input: { threadId?: string; attachment: AttachmentUploadRequest; clientRequestId?: string }): Promise<AttachmentUploadUrlAnswer> {
    const { threadId, attachment, clientRequestId } = input;
    const result = await this.command({ type: "create_attachment_upload_url", ...(threadId === undefined ? {} : { threadId }), attachment }, clientRequestId);
    if (!result.ok) return { ok: false, kind: result.error?.reason === "not_available" ? "unavailable" : "failed", ...(result.error ? { error: result.error } : {}) };
    if (!result.value?.attachmentUpload) return { ok: false, kind: "failed" };
    return { ok: true, value: result.value.attachmentUpload };
  }

  /** Subscribe to a thread while at least one view shows it. */
  watchThread(threadId: string): () => void {
    const n = this.watched.get(threadId) ?? 0;
    this.watched.set(threadId, n + 1);
    this.closedThreads = this.closedThreads.filter((id) => id !== threadId);
    if (n === 0) {
      const subId = `thread-${++this.subCounter}`;
      const prev = this.snapshot.state.threads[threadId];
      let view = prev ? { ...prev, subId, caughtUp: false, subscriptionError: null, subscriptionErrorCode: null } : emptyThread(threadId, subId);
      if (this.snapshot.connection === "open") view = this.subscribeThreadView(view);
      this.setState({ ...this.snapshot.state, threads: { ...this.snapshot.state.threads, [threadId]: view } });
    }
    return () => {
      const m = (this.watched.get(threadId) ?? 1) - 1;
      if (m > 0) { this.watched.set(threadId, m); return; }
      this.watched.delete(threadId);
      this.clearBrowserOwners(threadId);
      this.clearThreadAgentCursorsInternal(threadId);
      const t = this.snapshot.state.threads[threadId];
      if (t?.subId && this.snapshot.connection === "open") this.send({ type: "unsubscribe", subId: t.subId });
      if (!t) return;
      // Closed threads keep their lines (reopening is instant) for the CLOSED_THREADS_KEPT most recently closed only.
      this.closedThreads = [...this.closedThreads.filter((id) => id !== threadId), threadId];
      const threads = { ...this.snapshot.state.threads, [threadId]: { ...t, subId: null } };
      // A closed thread receives no more output; reopening resubscribes and the host resends live text from offset 0.
      let state = dropToolOutput(this.snapshot.state, threadId);
      while (this.closedThreads.length > CLOSED_THREADS_KEPT) {
        const evicted = this.closedThreads.shift()!;
        if (!this.watched.has(evicted)) { delete threads[evicted]; state = dropToolOutput(state, evicted); }
      }
      this.setState({ ...state, threads });
    };
  }

  retryThreadView(threadId: string): void {
    const view = this.snapshot.state.threads[threadId];
    if (!view?.subId || this.snapshot.connection !== "open") return;
    this.clearBrowserOwners(threadId);
    this.send({ type: "unsubscribe", subId: view.subId });
    const fresh = { ...emptyThread(threadId, `thread-${++this.subCounter}`), resetCount: view.resetCount + 1 };
    const next = this.subscribeThreadView(fresh);
    this.setState({ ...this.snapshot.state, threads: { ...this.snapshot.state.threads, [threadId]: next } });
  }

  /** A detached history page, isolated from transcript scroll-back. */
  readAgentHistoryPage(threadId: string, before: number, limit = 256) {
    if (this.snapshot.connection !== "open") throw new Error("Not connected to the host.");
    if (!Number.isInteger(before) || before < 1 || !Number.isInteger(limit) || limit < 1 || limit > 256) throw new Error("Invalid history page bounds.");
    const reqId = newId();
    let waiter!: { resolve: ((page: FrameOf<HostFrame, "page">) => void) | null; reject: ((error: Error) => void) | null; timer?: ReturnType<typeof setTimeout> };
    const promise = new Promise<FrameOf<HostFrame, "page">>((resolve, reject) => {
      waiter = { resolve, reject };
      this.agentPages.set(reqId, waiter);
    });
    const parts = threadKeyParts(threadId);
    const machine = parts ? this.snapshot.state.cards[threadId]?.machine : undefined;
    if (parts && !machine) { this.agentPages.delete(reqId); throw new Error("Remote machine is unavailable."); }
    try { this.send({ type: "read_page", reqId, threadId: parts?.threadId ?? threadId, before, limit, ...(machine ? { machine } : {}) }); }
    catch (error) { this.agentPages.delete(reqId); throw error; }
    return { promise, cancel: () => {
      if (!waiter.reject || this.agentPages.get(reqId) !== waiter) return;
      waiter.reject(new Error("Agent history request cancelled."));
      waiter.resolve = null; waiter.reject = null;
      waiter.timer = setTimeout(() => this.agentPages.delete(reqId), this.commandTimeoutMs);
    } };
  }

  /** Scroll-back: one page of older lines. */
  readOlder(threadId: string, limit = 50) {
    const t = this.snapshot.state.threads[threadId];
    if (!t || !t.hasOlder || t.pageReqId || this.snapshot.connection !== "open") return;
    const before = t.lines[0]?.seq ?? 1;
    const reqId = newId();
    const cursor = !t.childHasOlder ? t.inherited?.nextCursor : undefined;
    this.setState({ ...this.snapshot.state, threads: { ...this.snapshot.state.threads, [threadId]: { ...t, pageReqId: reqId, pageCursor: cursor, pageError: null, ...(t.inherited ? { inheritedStatus: "loading" as const } : {}) } } });
    const parts = threadKeyParts(threadId);
    const machine = parts ? this.snapshot.state.cards[threadId]?.machine : undefined;
    if (parts && !machine) {
      this.setState({ ...this.snapshot.state, threads: { ...this.snapshot.state.threads, [threadId]: { ...t, pageReqId: null, pageError: "Remote machine is unavailable." } } });
      return;
    }
    this.send({ type: "read_page", reqId, threadId: parts?.threadId ?? threadId, before, limit, includeInherited: true, ...(cursor ? { inheritedCursor: cursor } : {}), ...(machine ? { machine } : {}) });
  }

  /** Resolves a thread key (raw id or `:remote:[nodeId,id]`) to `{ threadId: rawCardId, machine? }`. */
  private resolveThreadTarget(
    threadId: string,
    explicitMachine?: MachineRef,
  ): { readonly threadId: string; readonly machine?: MachineRef } {
    // Cards not yet published (a frame batch in flight) count too: a just-arrived remote card routes to its machine.
    const cards = this.cardDraft?.cards ?? this.snapshot.state.cards;
    const parts = threadKeyParts(threadId);
    if (parts) {
      const card = cards[threadId];
      const machine = explicitMachine ?? card?.machine ?? { nodeId: parts.nodeId, name: parts.nodeId };
      return { threadId: card?.id ?? parts.threadId, machine };
    }
    const card = findThreadCard(cards, threadId);
    const machine = explicitMachine ?? card?.machine;
    return { threadId: card?.id ?? threadId, ...(machine ? { machine } : {}) };
  }

  private resolveOptionalThreadScope(
    scope?: WorkspaceFileScope | null,
  ): { readonly threadId?: string; readonly machine?: MachineRef } | null {
    if (!scope) return null;
    if (scope.threadId) return this.resolveThreadTarget(scope.threadId, scope.machine);
    return scope.machine ? { machine: scope.machine } : null;
  }

  private panelThreadFields(
    threadId?: string,
    machine?: MachineRef,
  ): { readonly threadId?: string; readonly machine?: MachineRef } {
    if (threadId) return this.resolveThreadTarget(threadId, machine);
    return machine ? { machine } : {};
  }

  private recordTerminalScope(
    terminalId: string,
    target: { readonly threadId: string; readonly machine?: MachineRef },
  ) {
    if (target.machine) this.terminalScopes.set(terminalId, target);
    else this.terminalScopes.delete(terminalId);
  }

  private resolveTerminalScope(
    terminalId: string,
    explicit?: WorkspaceFileScope,
  ): { readonly threadId?: string; readonly machine?: MachineRef } {
    const fromExplicit = this.resolveOptionalThreadScope(explicit);
    if (fromExplicit?.machine) return fromExplicit;
    const tracked = this.terminalScopes.get(terminalId);
    if (tracked?.machine) return tracked;
    for (const watch of this.terminalWatches) {
      if (watch.terminalId === terminalId && watch.scope) {
        const fromWatch = this.resolveOptionalThreadScope(watch.scope);
        if (fromWatch?.machine) return fromWatch;
      }
    }
    return {};
  }

  /** Commits authored in a thread or one of its turns. */
  async vcsCommits(input: Omit<FrameOf<ClientFrame, "vcs_commits">, "type" | "reqId">): Promise<FrameOf<HostFrame, "vcs_commits">["list"]> {
    const target = this.resolveThreadTarget(input.threadId, input.machine);
    const frame = await this.vcsRequest({
      type: "vcs_commits", reqId: newId(), ...input,
      threadId: target.threadId,
      ...(target.machine ? { machine: target.machine } : {}),
    });
    if (frame.type !== "vcs_commits") throw new Error("The host answered with the wrong frame.");
    return frame.list;
  }

  /** A thread's Changes tab list for one scope, without patches (lane P3-D, `vcs_diff`). */
  async vcsDiff(input: Omit<FrameOf<ClientFrame, "vcs_diff">, "type" | "reqId">): Promise<DiffList> {
    const target = this.resolveThreadTarget(input.threadId, input.machine);
    const frame = await this.vcsRequest({
      type: "vcs_diff",
      reqId: newId(),
      ...input,
      threadId: target.threadId,
      ...(target.machine ? { machine: target.machine } : {}),
    });
    if (frame.type !== "vcs_diff") throw new Error("The host answered with the wrong frame.");
    return frame.diff;
  }

  /** The patch of some files between two commits a `vcs_diff` answer named (lane P3-D, `vcs_patch`). */
  async vcsPatch(input: Omit<FrameOf<ClientFrame, "vcs_patch">, "type" | "reqId">): Promise<DiffPatch> {
    const target = this.resolveThreadTarget(input.threadId, input.machine);
    const frame = await this.vcsRequest({
      type: "vcs_patch",
      reqId: newId(),
      ...input,
      threadId: target.threadId,
      ...(target.machine ? { machine: target.machine } : {}),
    });
    if (frame.type !== "vcs_patch") throw new Error("The host answered with the wrong frame.");
    return frame.patch;
  }

  /** Full old/new text blobs of one file between two commits a `vcs_diff` answer named (`vcs_diff_file_contents`). */
  async vcsDiffFileContents(
    input: Omit<FrameOf<ClientFrame, "vcs_diff_file_contents">, "type" | "reqId">,
  ): Promise<DiffFileContents> {
    const target = this.resolveThreadTarget(input.threadId, input.machine);
    const frame = await this.vcsRequest({
      type: "vcs_diff_file_contents",
      reqId: newId(),
      ...input,
      threadId: target.threadId,
      ...(target.machine ? { machine: target.machine } : {}),
    });
    if (frame.type !== "vcs_diff_file_contents") {
      throw new Error("The host answered with the wrong frame.");
    }
    return frame.contents;
  }

  private vcsRequest(
    frame: FrameOf<ClientFrame, "vcs_commits" | "vcs_diff" | "vcs_patch" | "vcs_diff_file_contents">,
  ): Promise<VcsAnswer> {
    if (this.snapshot.connection !== "open") return Promise.reject(new Error("Not connected to the host."));
    if (frame.machine && !this.remotePanels) {
      return Promise.reject(new Error(this.remotePanelsOutdatedError(frame.machine).message));
    }
    return new Promise((resolve, reject) => {
      const timer = setTimeout(() => {
        if (!this.vcsPending.delete(frame.reqId)) return;
        reject(new Error("Timed out waiting for diff response from the host."));
      }, this.vcsTimeoutMs);
      this.vcsPending.set(frame.reqId, { resolve, reject, timer });
      try {
        this.send(frame);
      } catch (error) {
        if (this.vcsPending.delete(frame.reqId)) clearTimeout(timer);
        reject(error instanceof Error ? error : new Error(String(error)));
      }
    });
  }

  async terminalOpen(input: Omit<CommandBody<"terminal_open">, "type">) {
    const target = this.resolveThreadTarget(input.threadId, input.machine);
    const result = await this.command({
      type: "terminal_open",
      ...input,
      threadId: target.threadId,
      ...(target.machine ? { machine: target.machine } : {}),
    });
    if (result.ok && result.value?.terminal) {
      this.recordTerminalScope(result.value.terminal.terminalId, target);
    }
    return result;
  }

  /** P3-T TUI hand-off: the thread's native session in its own CLI (`codex resume` / `claude --resume`), as a GOAT
   * terminal of the thread. The host refuses while a run or queued work is active, without a native session, for other
   * engines and while that session's TUI is already open; while the TUI is open it refuses the thread's sends. */
  async terminalOpenTui(input: Omit<CommandBody<"terminal_open_tui">, "type">) {
    const target = this.resolveThreadTarget(input.threadId, input.machine);
    const result = await this.command({
      type: "terminal_open_tui",
      ...input,
      threadId: target.threadId,
      ...(target.machine ? { machine: target.machine } : {}),
    });
    if (result.ok && result.value?.terminal) {
      this.recordTerminalScope(result.value.terminal.terminalId, target);
    }
    return result;
  }

  /**
   * Whether this host forwards a remote thread's mark_read to its machine: true, false (an older host that would
   * ignore the machine and mark a same-id local thread), or null while no host status has arrived.
   */
  remoteMarkRead(): boolean | null {
    return this.remoteMarkReadSupported;
  }

  /**
   * Whether this host forwards change_thread, queue edits, rename, settle/snooze/pin and the other thread commands
   * of REMOTE_THREAD_OPS (since "remoteThreadCommands") to a remote thread's machine; null before a host status.
   */
  remoteThreadCommands(): boolean | null {
    return this.remoteThreadCommandsSupported;
  }

  /** Whether this host reads a remote thread's skills from its machine (host_status remoteSkills); null before a status. */
  remoteSkills(): boolean | null {
    return this.remoteSkillsSupported;
  }

  /**
   * Whether this host forwards a side chat start and fork_thread of a remote thread to its machine, which creates
   * them there (host_status remoteSideChatFork; GOAT 1 creates both in the thread's own environment,
   * SideChatSurface.tsx:92-105, useForkThread.ts:80-82 @ 916b5ccc1b2); null before a host status.
   */
  remoteSideChatFork(): boolean | null {
    return this.remoteSideChatForkSupported;
  }

  /** Whether this host forwards a remote thread's pinned reorder and held-turn stop to its machine
   * (host_status remoteMoreThreadCommands); null before a host status. */
  remoteMoreThreadCommands(): boolean | null {
    return this.remoteMoreThreadCommandsSupported;
  }

  /** Whether this host forwards Approve & Run of a remote thread's setup script or Git hook to its machine
   * (host_status remoteWorktreeScripts); null before a host status. */
  remoteWorktreeScripts(): boolean | null {
    return this.remoteWorktreeScriptsSupported;
  }

  /** Whether this host forwards delete_thread / archive_thread of a remote thread to its machine
   * (host_status remoteDeleteArchive); null before a host status. */
  remoteDeleteArchive(): boolean | null {
    return this.remoteDeleteArchiveSupported;
  }

  /** Whether this host marks checkpoint-reverted turns in vcs_diff (host_status checkpointRevertMarkers); null before a status. */
  checkpointRevertMarkers(): boolean | null {
    return this.checkpointRevertMarkersSupported;
  }

  /**
   * Whether this host takes a typed answer to a durable decision (host_status decisionFreeText): the dock and the inbox
   * then offer "write your own answer" beside the options. null before a host status.
   */
  decisionFreeText(): boolean | null {
    return this.decisionFreeTextSupported;
  }

  /**
   * The connected host's `host_status.softDeleteReceipts`: false when its delete is permanent (the delete dialog says
   * so), true for the 7-day Recently deleted list, null while no status has arrived or from a host before the field.
   */
  softDeleteReceipts(): boolean | null {
    return this.softDeleteReceiptsValue;
  }

  /** host_status.botChatTabs (#4246): whether this host runs bot chat tabs; false before a status. */
  botChatTabs(): boolean {
    return this.botChatTabsValue;
  }

  /**
   * delete_thread / archive_thread on a thread of another machine leave with that machine named, so the host forwards
   * them (GOAT 1 addresses both to the thread's own environment, useThreadActionMenu.ts:346 @ 916b5ccc1b2); a host that
   * does not forward them is refused here with an update message instead of acting on a same-id local thread.
   */
  private scopeRemoteDeleteArchive<T extends CommandBody>(body: T): { readonly body: T } | { readonly error: CommandError } {
    if (body.type !== "delete_thread" && body.type !== "archive_thread") return { body };
    const frame = body as CommandBody<"delete_thread" | "archive_thread">;
    const target = this.resolveThreadTarget(frame.threadId, frame.machine);
    if (!target.machine) return { body };
    if (this.remoteDeleteArchiveSupported !== true) {
      const name = target.machine.name || target.machine.nodeId;
      return {
        error: {
          code: "failed_precondition",
          reason: "remote_outdated",
          message: `Update the GOAT 2 host this app is connected to before deleting or archiving threads on ${name}.`,
          retryable: false,
        },
      };
    }
    return { body: { ...body, threadId: target.threadId, machine: target.machine } };
  }

  /** The host status flags REMOTE_THREAD_OPS reads ("since"): every remote* flag of the latest status, the same set the
   * phone runtime passes. */
  private remoteHostCapabilities(): RemoteHostCapabilities | undefined {
    return this.remoteCaps ?? undefined;
  }

  /** One folder of a workspace (lane P3-F; v1 projects.listEntries with directoryPath).
   * Remote scopes (with `machine`) ALWAYS attach `threadId` + `machine` regardless of `workspaceFilesThreadScope`;
   * local scopes remain gated on `workspaceFilesThreadScope`. */
  private workspaceScope(scope?: WorkspaceFileScope): { threadId?: string; machine?: MachineRef } {
    const resolved = this.resolveOptionalThreadScope(scope);
    if (!resolved) return {};
    if (resolved.machine) {
      return {
        ...(resolved.threadId ? { threadId: resolved.threadId } : {}),
        machine: resolved.machine,
      };
    }
    return this.workspaceFilesThreadScope && resolved.threadId ? { threadId: resolved.threadId } : {};
  }

  workspaceListEntries(cwd: string, directoryPath: string, scope?: WorkspaceFileScope) {
    return this.command({ type: "workspace_list_entries", cwd, directoryPath, ...this.workspaceScope(scope) });
  }

  /** The workspace's changed paths for the Files tree's git colours (lane P3-F). */
  workspaceGitStatus(cwd: string, scope?: WorkspaceFileScope) {
    return this.command({ type: "workspace_git_status", cwd, ...this.workspaceScope(scope) }, undefined, {
      readOnly: true,
      timeoutMs: this.vcsTimeoutMs,
    });
  }

  /** File and folder names matching a query, best first (lane P3-F; v1 projects.searchEntries). A read: never replayed. */
  workspaceSearchEntries(input: ProjectSearchEntriesInput, scope?: WorkspaceFileScope) {
    return this.command({ type: "workspace_search_entries", input, ...this.workspaceScope(scope) });
  }

  /** Lines matching a query in the workspace's files (lane P3-F; v1 projects.searchContents). A read: never replayed. */
  workspaceSearchContents(input: ProjectSearchContentsInput, scope?: WorkspaceFileScope) {
    return this.command({ type: "workspace_search_contents", input, ...this.workspaceScope(scope) });
  }

  /** A workspace file, whole or one page (lane P3-F file viewer; v1 projects.readFile). A read: never replayed. */
  workspaceReadFile(input: Omit<CommandBody<"workspace_read_file">, "type" | "threadId" | "machine"> & WorkspaceFileScope) {
    const { threadId, machine, ...rest } = input;
    return this.command({ type: "workspace_read_file", ...rest, ...this.workspaceScope({ ...(threadId ? { threadId } : {}), ...(machine ? { machine } : {}) }) });
  }

  /** Saves a workspace file (lane P3-F; v1 projects.writeFile): with `expectedVersion` only over that version. */
  workspaceWriteFile(input: Omit<CommandBody<"workspace_write_file">, "type"> & { threadId: string; machine?: { nodeId: string; name: string } }) {
    const parts = threadKeyParts(input.threadId);
    const matchedCard = parts
      ? (this.snapshot.state.cards[input.threadId] ?? null)
      : findThreadCard(this.snapshot.state.cards, input.threadId);
    const machine = input.machine ?? matchedCard?.machine;
    const legacyBlocked = matchedCard
      ? isLegacyWorktreeCard(matchedCard)
      : !machine && (() => {
          const cards = Object.values(this.snapshot.state.cards).filter((c) => !c.machine);
          const target = input.cwd.trim();
          const matchedLegacy = cards.some(
            (c) =>
              isLegacyWorktreeCard(c) &&
              (c.workspace?.worktreePath?.trim() === target ||
                c.workspace?.root?.trim() === target ||
                c.engine.cwd.trim() === target),
          );
          const matchedCurrent = cards.some(
            (c) => !isLegacyWorktreeCard(c) && effectiveThreadCwd(c) === target,
          );
          return matchedLegacy && !matchedCurrent;
        })();
    if (legacyBlocked) {
      return Promise.resolve<CommandResult>({
        type: "command_result",
        reqId: newId(),
        ok: false,
        error: {
          code: "failed_precondition",
          reason: "worktree_host_update_required",
          message: LEGACY_WORKTREE_UPDATE_REASON,
          retryable: false,
        },
      });
    }
    if (parts && !machine) throw new Error("Remote machine is unavailable.");
    const body = { type: "workspace_write_file" as const, ...input, threadId: parts?.threadId ?? input.threadId, ...(machine ? { machine } : {}) };
    return this.command(body);
  }

  /** A short-lived URL for a workspace file (images, PDF, media; lane P3-F, v1 assetEnvironment.createUrl). */
  workspaceAssetUrl(cwd: string, relativePath: string, scope?: WorkspaceFileScope) {
    return this.command({ type: "workspace_asset_url", cwd, relativePath, ...this.workspaceScope(scope) });
  }

  /** Watches exactly `directories` of `cwd` (subscribe_workspace): `receive` gets workspace_watching once the host
   * watches new folders (read them again), workspace_changed when listings may differ, and refusals. `update` replaces
   * the set; `close` drops every watch. After a reconnect the latest set is watched again. */
  watchWorkspace(cwd: string, directories: readonly string[], receive: WorkspaceWatch["receive"], scope?: WorkspaceFileScope) {
    const watch: WorkspaceWatch = { cwd, directories: capWatch(directories), receive, subId: null, ...(scope ? { scope } : {}) };
    this.workspaceWatches.add(watch);
    if (this.snapshot.connection === "open") this.subscribeWorkspace(watch);
    return {
      update: (next: readonly string[]) => {
        watch.directories = capWatch(next);
        if (watch.subId !== null && this.snapshot.connection === "open") {
          this.send({ type: "subscribe_workspace", subId: watch.subId, cwd: watch.cwd, directories: watch.directories, ...this.workspaceScope(watch.scope) });
        }
      },
      close: () => {
        if (!this.workspaceWatches.delete(watch) || watch.subId === null) return;
        if (this.workspaceSubs.delete(watch.subId) && this.snapshot.connection === "open") this.send({ type: "unsubscribe", subId: watch.subId });
      },
    };
  }

  /** Notifies listeners whenever any active workspace watch receives a `workspace_changed` frame for a folder. */
  onWorkspaceChanged(cb: (cwd: string, scope?: WorkspaceFileScope | null) => void): () => void {
    this.workspaceChangeListeners.add(cb);
    return () => { this.workspaceChangeListeners.delete(cb); };
  }

  private subscribeWorkspace(watch: WorkspaceWatch) {
    const scope = this.workspaceScope(watch.scope);
    if (scope.machine && !this.remotePanels) {
      if (this.remotePanelsSupported === false) {
        const err = this.remotePanelsOutdatedError(scope.machine);
        watch.receive({ type: "error", code: err.reason, message: err.message });
      }
      return;
    }
    const subId = `workspace-${++this.subCounter}`;
    watch.subId = subId;
    this.workspaceSubs.set(subId, watch);
    this.send({ type: "subscribe_workspace", subId, cwd: watch.cwd, directories: watch.directories, ...scope });
  }

  async terminalList(threadId: string, scope?: WorkspaceFileScope) {
    const target = this.resolveThreadTarget(threadId, scope?.machine);
    const result = await this.command({
      type: "terminal_list",
      threadId: target.threadId,
      ...(target.machine ? { machine: target.machine } : {}),
    });
    if (result.ok && result.value?.terminals) {
      for (const summary of result.value.terminals) {
        this.recordTerminalScope(summary.terminalId, target);
      }
    }
    return result;
  }

  /** A folder's git branches and remote-tracking refs (list_refs, lane R-REF): v1 VcsListRefsInput fields in
   * (cwd, query, cursor, limit, refKind, includeMatchingRemoteRefs, refresh), v1 VcsListRefsResult out. A folder outside
   * any repository answers isRepo: false. Every call reads the repository again. */
  async listRefs(
    input: Omit<CommandBody<"list_refs">, "type">,
    options?: Pick<CommandOptions, "timeoutMs" | "retainWhileConnected">,
  ): Promise<ListRefsAnswer> {
    const { threadId, machine, ...rest } = input;
    const result = await this.command(
      { type: "list_refs", ...rest, ...this.panelThreadFields(threadId, machine) },
      undefined,
      {
        readOnly: true,
        timeoutMs: options?.timeoutMs ?? this.vcsTimeoutMs,
        ...(options?.retainWhileConnected !== undefined ? { retainWhileConnected: options.retainWhileConnected } : {}),
      },
    );
    if (result.ok && result.value?.listRefs) return { ok: true, value: result.value.listRefs };
    return { ok: false, error: result.error ?? { code: "internal", reason: "internal", message: "The host answered list_refs without refs.", retryable: false } };
  }

  /** search_threads (P5-S, v1 orchestration.searchThreads): titles and finished messages from the host's search index,
   * newest first, one hit per thread. Every call reads the index again. The palette's resolveHostThreadSearcher calls it
   * with an AbortSignal: an aborted search resolves with its result ignored (the host answers every search). */
  async searchThreads(input: Omit<CommandBody<"search_threads">, "type">, _signal?: AbortSignal): Promise<SearchThreadsAnswer> {
    // The frame is built from its named fields only: a caller's other keys (the palette's singular projectId) never
    // ride along to the host, which ignores what it does not know (lane G).
    const { query, projectIds, includeArchived, titlesOnly, kinds, excludeSideChats, limit, offset, hosts } = input;
    const result = await this.command({
      type: "search_threads",
      query,
      ...(projectIds !== undefined ? { projectIds } : {}),
      ...(includeArchived !== undefined ? { includeArchived } : {}),
      ...(titlesOnly !== undefined ? { titlesOnly } : {}),
      ...(kinds !== undefined ? { kinds } : {}),
      ...(excludeSideChats !== undefined ? { excludeSideChats } : {}),
      ...(limit !== undefined ? { limit } : {}),
      ...(offset !== undefined ? { offset } : {}),
      ...(hosts !== undefined ? { hosts } : {}),
    });
    if (result.ok && result.value?.searchThreads) return { ok: true, value: result.value.searchThreads };
    return { ok: false, error: result.error ?? { code: "internal", reason: "internal", message: "The host answered search_threads without results.", retryable: false } };
  }

  /**
   * Which machine holds a thread id this app has no card for (`locate_thread`): the host answers from its own store and
   * the cards it relays, else asks its linked machines (bounded, cached; only machines that let this one read their
   * threads answer). An older host refuses the frame; callers treat any failure as "cannot look it up".
   */
  async locateThread(threadId: string): Promise<{ ok: true; value: ThreadLocation } | { ok: false; error: CommandError }> {
    const result = await this.command({ type: "locate_thread", threadId });
    if (result.ok && result.value?.threadLocation) return { ok: true, value: result.value.threadLocation };
    return { ok: false, error: result.error ?? { code: "internal", reason: "internal", message: "The host answered locate_thread without a location.", retryable: false } };
  }

  async terminalClose(terminalId: string, scope?: WorkspaceFileScope) {
    const resolved = this.resolveTerminalScope(terminalId, scope);
    const result = await this.command({ type: "terminal_close", terminalId, ...resolved });
    if (result.ok) {
      this.terminalInput.delete(terminalId);
      this.terminalScopes.delete(terminalId);
    }
    return result;
  }

  /** terminal_clear (v1 terminal.clear): the host drops the terminal's buffered output and every view of it resets to
   * empty; nothing is typed into the program. */
  terminalClear(terminalId: string, scope?: WorkspaceFileScope) {
    const resolved = this.resolveTerminalScope(terminalId, scope);
    return this.command({ type: "terminal_clear", terminalId, ...resolved });
  }

  /** terminal_restart (v1 terminal.restart): the host ends the program and starts it again in the same folder at this
   * grid. The answer's `terminal` has a new id (the core never reuses one); views of the old id end with `killed`. */
  async terminalRestart(terminalId: string, grid: TerminalGrid, scope?: WorkspaceFileScope) {
    const resolved = this.resolveTerminalScope(terminalId, scope);
    const result = await this.command({ type: "terminal_restart", terminalId, ...grid, ...resolved });
    if (result.ok && result.value?.terminal && resolved.machine) {
      this.recordTerminalScope(result.value.terminal.terminalId, {
        threadId: resolved.threadId ?? result.value.terminal.threadId,
        machine: resolved.machine,
      });
    }
    return result;
  }

  watchTerminal(terminalId: string, grid: TerminalGrid, receive: TerminalWatch["receive"], scope?: WorkspaceFileScope): () => void {
    const watch: TerminalWatch = { terminalId, grid, receive, subId: null, ...(scope ? { scope } : {}) };
    this.terminalWatches.add(watch);
    if (this.snapshot.connection === "open") this.subscribeTerminal(watch);
    return () => {
      if (!this.terminalWatches.delete(watch) || watch.subId === null) return;
      if (this.terminalSubs.delete(watch.subId)) this.send({ type: "unsubscribe", subId: watch.subId });
    };
  }

  private subscribeTerminal(watch: TerminalWatch) {
    if (watch.subId !== null) {
      if (this.terminalSubs.delete(watch.subId)) {
        this.send({ type: "unsubscribe", subId: watch.subId });
      }
      watch.subId = null;
    }
    const { terminalId, after, grid, scope } = watch;
    const resolved = this.resolveTerminalScope(terminalId, scope);
    if (resolved.machine && !this.remotePanels) {
      if (this.remotePanelsSupported === false) {
        const err = this.remotePanelsOutdatedError(resolved.machine);
        watch.receive({ type: "error", code: err.reason, message: err.message });
      }
      return;
    }
    const subId = `terminal-${++this.subCounter}`;
    watch.subId = subId;
    this.terminalSubs.set(subId, watch);
    // resizeNotifications: the host says the shared grid (others' resizes too); an older host ignores it.
    this.send({ type: "subscribe_terminal", subId, terminalId, ...(after ? { after } : {}), ...grid, ...resolved, resizeNotifications: true });
  }

  resizeTerminal(terminalId: string, grid: TerminalGrid, scope?: WorkspaceFileScope) {
    for (const watch of this.terminalWatches) {
      if (watch.terminalId === terminalId) watch.grid = grid;
    }
    this.requireTerminalConnection();
    const resolved = this.resolveTerminalScope(terminalId, scope);
    if (resolved.machine && !this.remotePanels) {
      throw new Error(this.remotePanelsOutdatedError(resolved.machine).message);
    }
    this.send({ type: "terminal_resize", terminalId, ...grid, ...resolved });
  }

  private requireTerminalConnection() {
    if (this.snapshot.connection !== "open") throw new Error("Not connected to the host.");
  }

  async writeTerminal(terminalId: string, data: string, scope?: WorkspaceFileScope) {
    if (data.length === 0) return;
    this.requireTerminalConnection();
    const resolved = this.resolveTerminalScope(terminalId, scope);
    if (resolved.machine && !this.remotePanels) {
      throw new Error(this.remotePanelsOutdatedError(resolved.machine).message);
    }
    const queued = this.terminalInput.get(terminalId);
    const chunkUnits = 32 * 1024;
    if (!queued && data.length <= chunkUnits) {
      this.send({ type: "terminal_input", terminalId, data, ...resolved });
      return;
    }
    const queue = queued ?? { tail: Promise.resolve(), pendingUnits: 0 };
    if (queue.pendingUnits + data.length > 16 * 1024 * 1024) {
      throw new Error("Too much terminal input is queued.");
    }
    this.terminalInput.set(terminalId, queue);
    queue.pendingUnits += data.length;
    const sent = queue.tail.then(async () => {
      let chunks = 0;
      for (let start = 0; start < data.length;) {
        if (this.terminalInput.get(terminalId) !== queue) {
          if (queue.overflowed) return;
          throw new Error("Terminal input was interrupted.");
        }
        let end = Math.min(start + chunkUnits, data.length);
        // Carry a high surrogate into the next frame so UTF-8 encoding preserves the character.
        if (end < data.length && data.charCodeAt(end - 1) >= 0xd800 && data.charCodeAt(end - 1) <= 0xdbff) end--;
        this.send({ type: "terminal_input", terminalId, data: data.slice(start, end), ...resolved });
        start = end;
        if (++chunks % 8 === 0 && start < data.length) {
          await new Promise<void>((resolve) => setTimeout(resolve, 0));
        }
      }
    });
    queue.tail = sent.catch(() => { /* Each caller receives its own error. Later writes stay ordered. */ });
    try {
      await sent;
    } finally {
      queue.pendingUnits -= data.length;
      if (queue.pendingUnits === 0 && this.terminalInput.get(terminalId) === queue) this.terminalInput.delete(terminalId);
    }
  }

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

  private providerSubscribers() { return this.providerWatchers.size + this.providerFeedWatchers.size; }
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
  private publishProviderFeed(patch: Partial<ProviderFeedState>) {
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
  private subscribeProviders() {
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

  private startAttempt: { fingerprint: string; id: string; pending: Promise<CommandResult> | null } | null = null;
  private uncertainStarts = new Map<string, string>();
  private startListeners = new Set<() => void>();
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
  private mutationAttempts = new Map<string, { id: string; pending: Promise<CommandResult> | null; uncertain: boolean }>();

  private trackedMutation(body: CommandBody, requestedId?: string, options?: CommandOptions): Promise<CommandResult> {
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
  private subscribeStorageCleanup() {
    this.cleanupSubId = "storage-cleanup-" + (++this.subCounter);
    this.send({ type: "subscribe_storage_cleanup", subId: this.cleanupSubId });
  }
  /** A closed or refused feed (or a host that restarted) numbers its runs afresh: forget what this one saw. */
  private resetCleanupRuns() {
    this.cleanupRunEnds.clear();
    this.cleanupRunHighest = 0;
  }
  private setCleanupFeed(feed: StorageCleanupFeed) {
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
  private subscribeProjectClones() {
    this.projectClonesSubId = `project-clones-${++this.subCounter}`;
    this.send({ type: "subscribe_project_clones", subId: this.projectClonesSubId });
  }
  private publishProjectClones(feed: ProjectClonesFeed) {
    this.lastProjectClones = feed;
    for (const cb of this.projectCloneWatchers) cb(feed);
  }
  cloneProject(input: { remoteUrl: string; destinationPath: string; title?: string; protocol?: SourceControlCloneProtocol }, clientRequestId?: string): Promise<CommandResult> {
    return this.command({ type: "clone_project", ...input }, clientRequestId);
  }
  cancelProjectClone(cloneId: string, clientRequestId?: string): Promise<CommandResult> {
    return this.command({ type: "cancel_project_clone", cloneId }, clientRequestId);
  }

  /** The host's projects; the latest feed is replayed to a new watcher. */
  watchProjects(cb: (feed: ProjectsFeed) => void): () => void {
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
  private subscribeProjects() {
    this.projectsSubId = `projects-${++this.subCounter}`;
    this.send({ type: "subscribe_projects", subId: this.projectsSubId });
  }
  private publishProjects(feed: ProjectsFeed) {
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
  private subscribeFleet() {
    this.fleetSubId = `fleet-${++this.subCounter}`;
    this.send({ type: "subscribe_fleet", subId: this.fleetSubId });
  }
  private publishFleet(feed: FleetFeed) {
    this.lastFleet = feed;
    for (const cb of this.fleetWatchers) cb(feed);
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
  private clearInboxPartial() {
    this.clearInboxPartialStallTimer();
    this.inboxPartial = null;
  }
  private armInboxPartialStallTimer(snapshotId: string, subId: string) {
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
  private clearInboxResyncTimer() {
    if (this.inboxResyncTimer !== null) {
      clearTimeout(this.inboxResyncTimer);
      this.inboxResyncTimer = null;
    }
  }
  private subscribeInbox() {
    this.clearInboxResyncTimer();
    this.clearInboxPartial();
    this.inboxSubId = `inbox-${++this.subCounter}`;
    this.send({ type: "subscribe_inbox", subId: this.inboxSubId, acceptParts: true });
  }
  private scheduleInboxResync(reason: string) {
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
  private publishInbox(feed: InboxFeed) {
    this.lastInbox = feed;
    for (const cb of [...this.inboxWatchers]) {
      if (this.inboxWatchers.has(cb)) cb(feed);
    }
  }

  /** Connect or reuse a remote machine's Pen 2 link and fetch its status. */
  openMachine(machine: MachineRef, clientRequestId = newId()): Promise<CommandResult> {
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

  private clearMachineOpenState(nodeId: string): void {
    const gen = (this.machineOpenGen.get(nodeId) ?? 0) + 1;
    this.machineOpenGen.set(nodeId, gen);
    if (!this.machineOpenStates.delete(nodeId)) return;
    const watchers = this.machineOpenWatchers.get(nodeId);
    if (!watchers) return;
    for (const cb of [...watchers]) cb();
  }

  private resetMachineOpenStates(): void {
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
  setMachineInterest(machine: MachineRef, level: MachineInterest, clientRequestId = newId()): Promise<CommandResult> {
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
  private subscribeUsage() {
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
  private subscribePullRequestWatch(watch: PullRequestWatch) {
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
  private subscribeVcsStatusWatch(watch: VcsStatusWatch) {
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
  private subscribeVcsBranchWatch(watch: VcsBranchWatch) {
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
  private subscribePreviewFrameWatch(watch: PreviewFrameWatch) {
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
  private notifyLiveViewControlListeners(control: import("@goat2/contracts-rs").LiveViewControlState): void {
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
  /** The host's live pressure, disk and run admission (host_status); the latest frame is replayed, null while unknown. */
  watchHostStatus(cb: (status: HostStatus | null) => void): () => void { return this.hostStatusFeed.watch(cb); }

  /** host_status.lanConnections (docs/design/pen-lan-off.md): connections on this network, null on a host without the
   * switch (an older host, or before host_status arrives). */
  watchLanConnections(cb: (lan: LanConnectionsStatus | null) => void): () => void {
    return this.hostStatusFeed.watch((status) => cb((status as { lanConnections?: LanConnectionsStatus } | null)?.lanConnections ?? null));
  }

  /** Paired phones and waiting pairings (phones.ts); the latest feed is replayed to a new watcher. */
  watchPhones(cb: (feed: PhonesFeed) => void): () => void {
    return this.phonesFeed.watch(cb);
  }

  /** Durable artifacts (artifacts.ts): whether the host has them and every machine scope some view uses. */
  watchArtifacts(cb: (feed: ArtifactsFeed) => void): () => void {
    return this.artifactsFeed.watch(cb);
  }
  /** Keeps one machine's artifacts (null: this machine) listed and live until the returned release runs. */
  holdArtifacts(machine: ArtifactsMachineRef | null): () => void {
    return this.artifactsFeed.use(machine);
  }

  /** Live memory and multi-device sync status (subscribe_memory -> memory_status). */
  watchMemoryStatus(cb: (feed: MemoryStatusFeed) => void): () => void {
    return this.memoryFeed.watch(cb);
  }

  /** The host's settings (settings frame): the latest now, if any, then every change; null while unknown or when the host
   * refuses the feed (the caller keeps its own value then). The last value stays while disconnected; resubscribes on
   * reconnect. */
  watchSettings(cb: (settings: HostSettings | null) => void): () => void {
    this.settingsWatchers.add(cb);
    if (this.settingsWatchers.size === 1 && this.snapshot.connection === "open") this.subscribeSettings();
    else cb(this.lastSettings);
    return () => {
      this.settingsWatchers.delete(cb);
      if (this.settingsWatchers.size > 0) return;
      if (this.settingsSubId && this.snapshot.connection === "open") this.send({ type: "unsubscribe", subId: this.settingsSubId });
      this.settingsSubId = null;
      this.lastSettings = null;
      this.lastExternalMcpInjectionEnabled = false;
    };
  }
  /** Subscribes to live host `appearance_updated` frames (emitted when AppearanceStore mutates). */
  watchAppearance(cb: (appearance: ClientAppearanceSettings) => void): () => void {
    this.appearanceWatchers.add(cb);
    if (this.lastAppearance) cb(this.lastAppearance);
    return () => {
      this.appearanceWatchers.delete(cb);
    };
  }
  /** True when the host advertises W4-3 Slice 2 external MCP / agentToolListing engine injection. */
  externalMcpInjectionEnabled(): boolean {
    return this.lastExternalMcpInjectionEnabled;
  }
  private subscribeSettings() {
    this.settingsSubId = `settings-${++this.subCounter}`;
    this.send({ type: "subscribe_settings", subId: this.settingsSubId });
  }

  private notifySettingsWatchers(settings: HostSettings | null) {
    for (const cb of this.settingsWatchers) {
      try { cb(settings); }
      catch (error) { console.error("Host settings watcher failed", error); }
    }
  }

  /** Create or update an external MCP server (W4-3). */
  upsertMcpServer(name: string, server: McpServerInput, clientRequestId = newId(), machine?: MachineRef): Promise<CommandResult> {
    // Another machine (host_status remoteMcpEdit): that machine stores the server and its secrets; nothing is kept here.
    return this.command({ type: "upsert_mcp_server", name, server, ...(machine ? { machine } : {}) }, clientRequestId);
  }

  /** Turn an MCP server on or off and drop stored keys; the one MCP edit for another machine (no command, argument,
   * URL or secret text; host_status remoteSkillsMcp). */
  patchMcpServer(
    name: string,
    patch: { readonly enabled?: boolean; readonly removeKeys?: ReadonlyArray<string> },
    clientRequestId = newId(),
    machine?: MachineRef,
  ): Promise<CommandResult> {
    return this.command(
      {
        type: "patch_mcp_server",
        name,
        ...(patch.enabled !== undefined ? { enabled: patch.enabled } : {}),
        ...(patch.removeKeys && patch.removeKeys.length > 0 ? { removeKeys: [...patch.removeKeys] } : {}),
        ...(machine ? { machine } : {}),
      },
      clientRequestId,
    );
  }

  /** Remove an external MCP server and its stored secrets (W4-3). */
  removeMcpServer(name: string, clientRequestId = newId(), machine?: MachineRef): Promise<CommandResult> {
    return this.command({ type: "remove_mcp_server", name, ...(machine ? { machine } : {}) }, clientRequestId);
  }

  /** Rescan skills across workspace (when `threadId`/`cwd` is given), `<dataDir>/skills`, and user-global roots. */
  rescanGlobalSkills(
    optionsOrClientRequestId?:
      | string
      | {
          readonly clientRequestId?: string;
          readonly threadId?: ThreadId;
          readonly cwd?: string;
          readonly includeBuiltIn?: boolean;
          /** Another machine's own global skills (Settings > Skills & MCP; host_status remoteSkillsMcp). */
          readonly machine?: MachineRef;
        },
  ): Promise<CommandResult> {
    if (typeof optionsOrClientRequestId === "string" || optionsOrClientRequestId === undefined) {
      return this.command({ type: "rescan_global_skills" }, optionsOrClientRequestId ?? newId());
    }
    const { clientRequestId = newId(), threadId, cwd, includeBuiltIn, machine } = optionsOrClientRequestId;
    return this.command(
      {
        type: "rescan_global_skills",
        ...(threadId !== undefined ? { threadId } : {}),
        ...(cwd !== undefined ? { cwd } : {}),
        ...(includeBuiltIn !== undefined ? { includeBuiltIn } : {}),
        ...(machine !== undefined ? { machine } : {}),
      },
      clientRequestId,
    );
  }

  /** Remove one global skill (`goat:<folder>`) and return the updated inventory (W4-3). */
  removeGlobalSkill(name: string, clientRequestId = newId(), machine?: MachineRef): Promise<CommandResult> {
    return this.command({ type: "remove_global_skill", name, ...(machine ? { machine } : {}) }, clientRequestId);
  }

  private forwardReadCommand(
    body:
      | CommandBody<"rescan_global_skills" | "list_desktop_apps">
      | { readonly type: "read_appearance" }
      | ({ readonly type: "update_appearance" } & AppearanceSettingsPatch)
      | { readonly type: "client_settings_get" }
      | { readonly type: "client_settings_update"; readonly patch: import("../onboarding/welcomeSettings.ts").WelcomeSettingsPatch },
    clientRequestId = newId(),
  ): Promise<CommandResult> {
    const reqId = newId();
    if (this.snapshot.connection !== "open") {
      return Promise.resolve({
        type: "command_result",
        reqId,
        ok: false,
        error: { code: "unavailable", reason: "not_connected", message: "Not connected to the host.", retryable: true },
      });
    }
    return new Promise((resolve) => {
      const reqSet =
        body.type === "client_settings_get" || body.type === "client_settings_update"
          ? this.clientSettingsReqIds
          : body.type === "read_appearance" || body.type === "update_appearance"
          ? this.appearanceReqIds
          : this.forwardReadReqIds;
      const timer = setTimeout(() => {
        reqSet.delete(reqId);
        if (!this.pending.delete(reqId)) return;
        resolve({
          type: "command_result",
          reqId,
          ok: false,
          error: {
            code: "unknown_outcome",
            reason: "no_answer",
            message: "No answer from the host yet.",
            retryable: false,
          },
        });
      }, this.commandTimeoutMs);
      if (reqSet instanceof Map) reqSet.set(reqId, body.type as "client_settings_get" | "client_settings_update");
      else reqSet.add(reqId);
      this.pending.set(reqId, (r) => {
        clearTimeout(timer);
        reqSet.delete(reqId);
        resolve(r);
      });
      this.send({ ...body, reqId, clientRequestId } as ClientFrame);
    });
  }

  clientSettingsCommand(body: { readonly type: "client_settings_get" } | { readonly type: "client_settings_update"; readonly patch: import("../onboarding/welcomeSettings.ts").WelcomeSettingsPatch }): Promise<CommandResult> {
    return this.forwardReadCommand(body);
  }

  /** Reads host-persisted client appearance settings (`themeMode`, `themeId`, `customThemes`, `environmentTheme`, `machineColor`).
   * Gracefully reports `{ ok: false, unsupported: true }` when connected to a host without WS appearance commands. */
  async readAppearance(clientRequestId = newId()): Promise<AppearanceReadAnswer> {
    const result = await this.forwardReadCommand({ type: "read_appearance" }, clientRequestId);
    if (!result.ok) {
      return {
        ok: false,
        unsupported: isUnsupportedCommandError(result.error),
        ...(result.error ? { error: result.error } : {}),
      };
    }
    const raw = (result.value as Record<string, unknown> | undefined)?.["appearance"] ?? result.value;
    if (!raw || typeof raw !== "object" || Array.isArray(raw)) {
      return { ok: false, unsupported: true };
    }
    const obj = raw as Record<string, unknown>;
    const themeMode = typeof obj["themeMode"] === "string" ? obj["themeMode"] : "system";
    const themeId = typeof obj["themeId"] === "string" ? obj["themeId"] : typeof obj["activeThemeId"] === "string" ? obj["activeThemeId"] : undefined;
    const customThemes = Array.isArray(obj["customThemes"])
      ? (obj["customThemes"] as EnvironmentThemeRecord[])
      : [];
    const environmentTheme =
      obj["environmentTheme"] && typeof obj["environmentTheme"] === "object"
        ? (obj["environmentTheme"] as EnvironmentThemeRecord)
        : undefined;
    const machineColor =
      obj["machineColor"] && typeof obj["machineColor"] === "object"
        ? (obj["machineColor"] as MachineColorRecord)
        : undefined;
    return {
      ok: true,
      value: {
        themeMode,
        ...(themeId !== undefined ? { themeId } : {}),
        customThemes,
        ...(environmentTheme !== undefined ? { environmentTheme } : {}),
        ...(machineColor !== undefined ? { machineColor } : {}),
      },
    };
  }

  /** Persists client appearance settings (`themeMode`, `themeId`, `customThemes`) on the host when supported. */
  async updateAppearance(
    patch: AppearanceSettingsPatch,
    clientRequestId = newId(),
  ): Promise<AppearanceUpdateAnswer> {
    const result = await this.forwardReadCommand(
      { type: "update_appearance", ...patch },
      clientRequestId,
    );
    if (!result.ok) {
      return {
        ok: false,
        unsupported: isUnsupportedCommandError(result.error),
        ...(result.error ? { error: result.error } : {}),
      };
    }
    const raw = (result.value as Record<string, unknown> | undefined)?.["appearance"];
    return {
      ok: true,
      ...(raw && typeof raw === "object" && !Array.isArray(raw)
        ? { value: raw as ClientAppearanceSettings }
        : {}),
    };
  }

  /**
   * Read the unified composer skill catalog (`workspace`, `goat`, `antigravity`, `codex`, `claude`, `agents`, `builtIn`)
   * via `rescan_global_skills` scoped to the thread/workspace with built-ins included.
   * Gracefully reports `{ ok: false, unsupported: true }` when connected to an older host.
   */
  async listComposerSkills(
    input: { readonly threadId?: string | null; readonly cwd?: string | null; readonly machine?: MachineRef | null } = {},
    clientRequestId = newId(),
  ): Promise<ComposerSkillCatalogAnswer> {
    // A thread on another machine: that machine's skills for the thread (its own workspace; no cwd from here), only
    // through a host that reads them there (REMOTE_THREAD_OPS rescan_global_skills since remoteSkills).
    const target = input.threadId ? this.resolveThreadTarget(input.threadId, input.machine ?? undefined) : null;
    if (target?.machine && this.remoteSkillsSupported !== true) return { ok: false, unsupported: true };
    const result = await this.forwardReadCommand(
      target?.machine
        ? { type: "rescan_global_skills", threadId: target.threadId, machine: target.machine, includeBuiltIn: true }
        : {
            type: "rescan_global_skills",
            ...(input.threadId ? { threadId: input.threadId } : {}),
            ...(input.cwd ? { cwd: input.cwd } : {}),
            includeBuiltIn: true,
          },
      clientRequestId,
    );
    if (!result.ok) {
      return {
        ok: false,
        unsupported: isUnsupportedCommandError(result.error),
        ...(result.error ? { error: result.error } : {}),
      };
    }
    const parsed = parseComposerSkillCatalog(result.value, target?.machine ? undefined : input.cwd);
    if (!parsed) {
      return { ok: false, unsupported: true };
    }
    return { ok: true, value: parsed };
  }

  /**
   * Read running/installed Computer Use apps and windows for unified `@` mentions via zero-prompt `list_desktop_apps`.
   * Gracefully reports `{ ok: false, unsupported: true }` when connected to an older host.
   */
  async listComputerUseTargets(
    input: { readonly threadId?: string | null } = {},
    clientRequestId = newId(),
  ): Promise<ComputerUseTargetsAnswer> {
    const result = await this.forwardReadCommand(
      {
        type: "list_desktop_apps",
        ...(input.threadId ? { threadId: input.threadId } : {}),
      },
      clientRequestId,
    );
    if (!result.ok) {
      return {
        ok: false,
        unsupported: isUnsupportedCommandError(result.error),
        ...(result.error ? { error: result.error } : {}),
      };
    }
    const parsed = parseComputerUseTargets(result.value);
    if (!parsed) {
      return { ok: false, unsupported: true };
    }
    return { ok: true, value: parsed };
  }

  private forwardFleetUpdateCommand(
    body:
      | ({ readonly type: "fleet_update_check" } & FleetUpdateCheckInput)
      | ({ readonly type: "fleet_update_apply" } & FleetUpdateApplyInput)
      | ({ readonly type: "opencodex_sync" } & OpenCodexSyncInput)
      | ({ readonly type: "ssh_host_prepare" } & SshHostPrepareInput),
    timeoutMs: number,
    clientRequestId = newId(),
  ): Promise<CommandResult> {
    const reqId = newId();
    if (this.snapshot.connection !== "open") {
      return Promise.resolve({
        type: "command_result",
        reqId,
        ok: false,
        error: { code: "unavailable", reason: "not_connected", message: "Not connected to the host.", retryable: true },
      });
    }
    const effectiveTimeoutMs =
      this.commandTimeoutMs === HostClient.DEFAULT_COMMAND_TIMEOUT_MS
        ? timeoutMs
        : this.commandTimeoutMs;
    return new Promise((resolve) => {
      const timer = setTimeout(() => {
        this.fleetUpdateReqIds.delete(reqId);
        if (!this.pending.delete(reqId)) return;
        resolve({
          type: "command_result",
          reqId,
          ok: false,
          error: {
            code: "unknown_outcome",
            reason: "no_answer",
            message: "No answer from the host yet.",
            retryable: false,
          },
        });
      }, effectiveTimeoutMs);
      this.fleetUpdateReqIds.set(reqId, body.type);
      this.pending.set(reqId, (r) => {
        clearTimeout(timer);
        this.fleetUpdateReqIds.delete(reqId);
        resolve(r);
      });
      this.send({ ...body, reqId, clientRequestId } as unknown as ClientFrame);
    });
  }

  /** Check for app, server, and runtime updates across the fleet (`fleet_update_check`). */
  async fleetUpdateCheck(
    input: FleetUpdateCheckInput = {},
    clientRequestId = newId(),
  ): Promise<FleetUpdateCheckAnswer> {
    const result = await this.forwardFleetUpdateCommand(
      {
        type: "fleet_update_check",
        ...(input.force !== undefined ? { force: input.force } : {}),
        ...(input.hosts !== undefined ? { hosts: input.hosts } : {}),
      },
      30_000,
      clientRequestId,
    );
    if (!result.ok) {
      return {
        ok: false,
        unsupported: isUnsupportedCommandError(result.error),
        ...(result.error ? { error: result.error } : {}),
      };
    }
    const parsed = parseFleetUpdateCheckResult(result.value);
    if (!parsed) {
      return {
        ok: false,
        unsupported: false,
        error: {
          code: "internal",
          reason: "parse_error",
          message: "Host returned an unexpected fleet_update_check response.",
          retryable: false,
        },
      };
    }
    return { ok: true, value: parsed };
  }

  /** Apply selected app, server, and runtime updates across the fleet (`fleet_update_apply`). */
  async fleetUpdateApply(
    input: FleetUpdateApplyInput,
    clientRequestId = newId(),
  ): Promise<FleetUpdateApplyAnswer> {
    const body = {
      type: "fleet_update_apply",
      serverIds: [...input.serverIds],
      runtimeIds: [...input.runtimeIds],
    } satisfies Omit<Extract<ClientFrame, { type: "fleet_update_apply" }>, "reqId" | "clientRequestId">;
    const result = await this.forwardFleetUpdateCommand(
      body,
      120_000,
      clientRequestId,
    );
    if (!result.ok) {
      return {
        ok: false,
        unsupported: isUnsupportedCommandError(result.error),
        ...(result.error ? { error: result.error } : {}),
      };
    }
    const parsed = parseFleetUpdateApplyResult(result.value);
    if (!parsed) {
      return {
        ok: false,
        unsupported: false,
        error: {
          code: "internal",
          reason: "parse_error",
          message: "Host returned an unexpected fleet_update_apply response.",
          retryable: false,
        },
      };
    }
    return { ok: true, value: parsed };
  }

  /** Sync OpenCodex models and credentials from Home to child hosts (`opencodex_sync`). */
  async openCodexSync(
    input: OpenCodexSyncInput = {},
    clientRequestId = newId(),
  ): Promise<OpenCodexSyncAnswer> {
    const result = await this.forwardFleetUpdateCommand(
      {
        type: "opencodex_sync",
        ...(input.dryRun !== undefined ? { dryRun: input.dryRun } : {}),
        ...(input.hostIds !== undefined ? { hostIds: input.hostIds } : {}),
      },
      // The host may wait up to 5.5 minutes on one OpenCodex Child (P1-03.1): wait longer than it.
      480_000,
      clientRequestId,
    );
    if (!result.ok) {
      return {
        ok: false,
        unsupported: isUnsupportedCommandError(result.error),
        ...(result.error ? { error: result.error } : {}),
      };
    }
    const parsed = parseOpenCodexSyncResult(result.value);
    if (!parsed) {
      return {
        ok: false,
        unsupported: false,
        error: {
          code: "internal",
          reason: "parse_error",
          message: "Host returned an unexpected opencodex_sync response.",
          retryable: false,
        },
      };
    }
    return { ok: true, value: parsed };
  }

  /** The SSH hosts a person can pick in Add a machine (ssh_hosts_list; never replayed by the host). */
  async sshHostsList(): Promise<{ readonly ok: true; readonly value: SshHostList } | { readonly ok: false; readonly message: string }> {
    const result = await this.command({ type: "ssh_hosts_list" } as CommandBody, newId(), { readOnly: true });
    const value = (result.value as { sshHosts?: SshHostList } | undefined)?.sshHosts;
    if (!result.ok || value === undefined) return { ok: false, message: result.error?.message ?? "The host did not list SSH hosts." };
    return { ok: true, value };
  }

  /** Connect a machine over SSH (ssh_connect): checks, installs GOAT and joins it; can take minutes. */
  async sshConnect(input: {
    readonly target: string;
    readonly user?: string;
    readonly port?: number;
    readonly trustToken?: string;
  }): Promise<{ readonly ok: true; readonly value: SshConnectResult } | { readonly ok: false; readonly message: string }> {
    const result = await this.command({ type: "ssh_connect", ...input } as CommandBody, newId(), { timeoutMs: 6 * 60_000, retainWhileConnected: true });
    const value = (result.value as { sshConnect?: SshConnectResult } | undefined)?.sshConnect;
    if (!result.ok || value === undefined) return { ok: false, message: result.error?.message ?? "The host did not answer." };
    return { ok: true, value };
  }

  /** Forget GOAT's alias and pinned key for an SSH host (ssh_forget). */
  async sshForget(alias: string): Promise<{ readonly ok: true; readonly value: SshForgetResult } | { readonly ok: false; readonly message: string }> {
    const result = await this.command({ type: "ssh_forget", alias } as CommandBody);
    const value = (result.value as { sshForget?: SshForgetResult } | undefined)?.sshForget;
    if (!result.ok || value === undefined) return { ok: false, message: result.error?.message ?? "The host did not answer." };
    return { ok: true, value };
  }

  /** This tailnet's online machines that are not in this fleet yet, GOAT ones first (tailnet_peers_list; never replayed
   * by the host, which reads Tailscale and asks each device again). */
  async tailnetPeersList(): Promise<{ readonly ok: true; readonly value: TailnetPeerList } | { readonly ok: false; readonly message: string }> {
    const result = await this.command({ type: "tailnet_peers_list" } as CommandBody, newId(), { readOnly: true });
    const value = (result.value as { tailnetPeers?: TailnetPeerList } | undefined)?.tailnetPeers;
    if (!result.ok || value === undefined) return { ok: false, message: result.error?.message ?? "The host did not list tailnet machines." };
    return { ok: true, value };
  }

  /** Take or renew (release false) or end (release true) an Add a machine lease (lan_lease, pen-lan-off rule 4 B):
   * connections on this network stay open while the dialog is open, so a new machine can join it with a code. */
  async lanLease(leaseId: string, release: boolean): Promise<{ readonly ok: true; readonly value: LanConnectionsStatus } | { readonly ok: false; readonly message: string }> {
    const result = await this.command({ type: "lan_lease", leaseId, release } as CommandBody, newId());
    const value = (result.value as { lanConnections?: LanConnectionsStatus } | undefined)?.lanConnections;
    if (!result.ok || value === undefined) return { ok: false, message: result.error?.message ?? "The host did not answer." };
    return { ok: true, value };
  }

  /** Join the fleet of the GOAT machine at a tailnet address with a six-digit code (code_join_start): the code both
   * screens show. The join waits on the host until codeJoinFinish. */
  async codeJoinStart(input: { readonly address: string; readonly name?: string }): Promise<{ readonly ok: true; readonly value: CodeJoinStarted } | { readonly ok: false; readonly message: string }> {
    // The host reads the other machine's key, dials it and runs the handshake before it answers.
    const result = await this.command({ type: "code_join_start", ...input } as CommandBody, newId(), { timeoutMs: 60_000 });
    const value = (result.value as { codeJoinStarted?: CodeJoinStarted } | undefined)?.codeJoinStarted;
    if (!result.ok || value === undefined) return { ok: false, message: result.error?.message ?? "The host did not answer." };
    return { ok: true, value };
  }

  /** End a started code join (code_join_finish): confirm when the codes match (then wait, up to 10 minutes, for the
   * other machine's person), or not when they differ. */
  async codeJoinFinish(joinId: string, confirm: boolean): Promise<{ readonly ok: true; readonly value: CodeJoinResult } | { readonly ok: false; readonly message: string }> {
    const result = await this.command({ type: "code_join_finish", joinId, confirm } as CommandBody, newId(), { timeoutMs: 12 * 60_000, retainWhileConnected: true });
    const value = (result.value as { codeJoinResult?: CodeJoinResult } | undefined)?.codeJoinResult;
    if (!result.ok || value === undefined) return { ok: false, message: result.error?.message ?? "The host did not answer." };
    return { ok: true, value };
  }

  /** Accept or decline a machine waiting in host_status.codeJoins (code_join_answer). */
  async codeJoinAnswer(id: string, accept: boolean): Promise<{ readonly ok: true; readonly value: CodeJoinAnswer } | { readonly ok: false; readonly message: string }> {
    const result = await this.command({ type: "code_join_answer", id, accept } as CommandBody);
    const value = (result.value as { codeJoinAnswer?: CodeJoinAnswer } | undefined)?.codeJoinAnswer;
    if (!result.ok || value === undefined) return { ok: false, message: result.error?.message ?? "The host did not answer." };
    return { ok: true, value };
  }

  /** This machine's owner name, machine name and Tailscale-only state (identity_read; never replayed by the host). */
  async identityRead(): Promise<{ readonly ok: true; readonly value: MachineIdentity } | { readonly ok: false; readonly message: string; readonly retryable: boolean }> {
    const result = await this.command({ type: "identity_read" } as CommandBody, newId(), { readOnly: true });
    const value = (result.value as { identity?: MachineIdentity } | undefined)?.identity;
    if (!result.ok || value === undefined) return { ok: false, message: result.error?.message ?? "The host did not answer.", retryable: result.error?.retryable === true };
    return { ok: true, value };
  }

  /** Confirm or change the owner name and this machine's name (identity_set); an absent field keeps its value. */
  async identitySet(input: { readonly ownerName?: string; readonly machineName?: string }): Promise<{ readonly ok: true; readonly value: MachineIdentity } | { readonly ok: false; readonly message: string }> {
    // Two Pen writes (up to 30 s each on the host) and a read: wait longer than the default command timeout.
    const result = await this.command({ type: "identity_set", ...input } as CommandBody, newId(), { timeoutMs: 90_000 });
    const value = (result.value as { identity?: MachineIdentity } | undefined)?.identity;
    if (!result.ok || value === undefined) return { ok: false, message: result.error?.message ?? "The host did not answer." };
    return { ok: true, value };
  }

  /** Install and verify the GOAT server on an SSH host (`ssh_host_prepare`). */
  async sshHostPrepare(
    input: SshHostPrepareInput,
    clientRequestId = newId(),
  ): Promise<SshHostPrepareAnswer> {
    const result = await this.forwardFleetUpdateCommand(
      {
        type: "ssh_host_prepare",
        host: input.host,
        ...(input.hostId !== undefined ? { hostId: input.hostId } : {}),
      },
      120_000,
      clientRequestId,
    );
    if (!result.ok) {
      return {
        ok: false,
        unsupported: isUnsupportedCommandError(result.error),
        ...(result.error ? { error: result.error } : {}),
      };
    }
    const parsed = parseSshHostPrepareResult(result.value);
    if (!parsed) {
      return {
        ok: false,
        unsupported: false,
        error: {
          code: "internal",
          reason: "parse_error",
          message: "Host returned an unexpected ssh_host_prepare response.",
          retryable: false,
        },
      };
    }
    return { ok: true, value: parsed };
  }

  /** A provider command (docs/part2/provider-wire.md); resolves with its command_result like command(). */
  providerCommand(
    body: ProviderCommandBody | CommandBody<"delete_provider_instance">,
    clientRequestId = newId(),
  ): Promise<CommandResult> {
    return this.command(body as CommandBody, clientRequestId);
  }

  /** Inspect git branch, ahead/behind, working tree, and optional PR status (P3-G / S12).
   * Retains the pending waiter while connected (like fork_thread, c443bf9c673) so a slow cold-start
   * git status on a large repository is never discarded or duplicated while the host is still working.
   * A thread on another machine is read there through this host, which bounds the peer request: its read is bounded
   * here too (remoteGitStatusTimeoutMs), and no answer in time is a final error naming the machine, so the panel shows
   * it with Retry instead of loading forever. */
  gitStatus(
    input: Omit<CommandBody<"git_status">, "type">,
    clientRequestId = newId(),
    options?: Pick<CommandOptions, "timeoutMs" | "retainWhileConnected">,
  ): Promise<CommandResult> {
    const { threadId, machine, ...rest } = input;
    const scope = this.panelThreadFields(threadId, machine);
    if (scope.machine) {
      const remote = scope.machine;
      const timeoutMs = options?.timeoutMs ?? this.remoteGitStatusTimeoutMs;
      return this.command({ type: "git_status", ...rest, ...scope }, clientRequestId, {
        readOnly: true,
        retainWhileConnected: options?.retainWhileConnected ?? false,
        timeoutMs,
      }).then((result) => result.ok || result.error?.reason !== "no_answer" ? result : {
        ...result,
        error: {
          code: "unavailable",
          reason: "remote_unreachable",
          message: `${remote.name.trim() || remote.nodeId} did not answer in ${Math.ceil(timeoutMs / 1000)} s.`,
          retryable: false,
        },
      });
    }
    return this.command({ type: "git_status", ...rest, ...scope }, clientRequestId, {
      readOnly: true,
      retainWhileConnected: options?.retainWhileConnected ?? true,
      ...(options?.timeoutMs !== undefined ? { timeoutMs: options.timeoutMs } : {}),
    });
  }

  /** Run an explicit non-interactive isolated upstream fetch and return fresh `gitStatus`. */
  vcsRefreshUpstream(
    input: Omit<CommandBody<"vcs_refresh_upstream">, "type">,
    clientRequestId = newId(),
    options?: Pick<CommandOptions, "timeoutMs" | "retainWhileConnected">,
  ): Promise<CommandResult> {
    const { threadId, machine, ...rest } = input;
    return this.command({ type: "vcs_refresh_upstream", ...rest, ...this.panelThreadFields(threadId, machine) }, clientRequestId, {
      readOnly: true,
      retainWhileConnected: options?.retainWhileConnected ?? true,
      ...(options?.timeoutMs !== undefined ? { timeoutMs: options.timeoutMs } : {}),
    });
  }

  /** Run a stacked git commit / push / create-PR action (P3-G / S12), streaming live hook progress. */
  gitRunAction(
    input: Omit<CommandBody<"git_run_action">, "type">,
    clientRequestId?: string,
    options?: { readonly onProgress?: (event: GitActionProgressEvent) => void },
  ): Promise<CommandResult> {
    const { threadId, machine, ...rest } = input;
    return this.trackedMutation(
      { type: "git_run_action", ...rest, ...this.panelThreadFields(threadId, machine) },
      clientRequestId,
      options?.onProgress ? { onGitActionProgress: options.onProgress } : undefined,
    );
  }

  gitPull(input: Omit<CommandBody<"git_pull">, "type">, clientRequestId = newId()): Promise<CommandResult> {
    const { threadId, machine, ...rest } = input;
    return this.command({ type: "git_pull", ...rest, ...this.panelThreadFields(threadId, machine) }, clientRequestId);
  }

  /** Read the pull request linked to a thread (P3-G / S12). */
  threadPullRequest(
    input: Omit<CommandBody<"thread_pull_request">, "type">,
    clientRequestId = newId(),
  ): Promise<CommandResult> {
    const target = this.resolveThreadTarget(input.threadId, input.machine);
    return this.command(
      { type: "thread_pull_request", ...input, threadId: target.threadId, ...(target.machine ? { machine: target.machine } : {}) },
      clientRequestId,
      { readOnly: true },
    );
  }

  /** Link a pull request to a thread (multi-PR link). */
  linkThreadPullRequest(
    input: Omit<CommandBody<"link_thread_pull_request">, "type">,
    clientRequestId = newId(),
  ): Promise<CommandResult> {
    const target = this.resolveThreadTarget(input.threadId, input.machine);
    return this.command(
      { type: "link_thread_pull_request", ...input, threadId: target.threadId, ...(target.machine ? { machine: target.machine } : {}) },
      clientRequestId,
    );
  }

  /** Unlink a pull request from a thread. */
  unlinkThreadPullRequest(
    input: Omit<CommandBody<"unlink_thread_pull_request">, "type">,
    clientRequestId = newId(),
  ): Promise<CommandResult> {
    const target = this.resolveThreadTarget(input.threadId, input.machine);
    return this.command(
      { type: "unlink_thread_pull_request", ...input, threadId: target.threadId, ...(target.machine ? { machine: target.machine } : {}) },
      clientRequestId,
    );
  }

  /** Read a pull request summary and optional detail/checks (P3-G / S12). */
  pullRequestList(input: Omit<CommandBody<"pull_request_list">, "type">, clientRequestId = newId()): Promise<CommandResult> {
    const { threadId, machine, ...rest } = input;
    return this.command({ type: "pull_request_list", ...rest, ...this.panelThreadFields(threadId, machine) }, clientRequestId);
  }

  /** One page of a cross-repository pull request search (lane L5). */
  pullRequestSearch(input: Omit<CommandBody<"pull_request_search">, "type">, clientRequestId = newId()): Promise<CommandResult> {
    const { threadId, machine, ...rest } = input;
    return this.command({ type: "pull_request_search", ...rest, ...this.panelThreadFields(threadId, machine) }, clientRequestId, { readOnly: true });
  }

  pullRequestGet(
    input: Omit<CommandBody<"pull_request_get">, "type">,
    clientRequestId = newId(),
  ): Promise<CommandResult> {
    const { threadId, machine, ...rest } = input;
    return this.command({ type: "pull_request_get", ...rest, ...this.panelThreadFields(threadId, machine) }, clientRequestId, { readOnly: true });
  }

  pullRequestRunAction(input: Omit<CommandBody<"pull_request_run_action">, "type">, clientRequestId = newId()): Promise<CommandResult> {
    const { threadId, machine, ...rest } = input;
    return this.command({ type: "pull_request_run_action", ...rest, ...this.panelThreadFields(threadId, machine) }, clientRequestId);
  }

  pullRequestUpdate(input: Omit<CommandBody<"pull_request_update">, "type">, clientRequestId = newId()): Promise<CommandResult> {
    const { threadId, machine, ...rest } = input;
    return this.command({ type: "pull_request_update", ...rest, ...this.panelThreadFields(threadId, machine) }, clientRequestId);
  }

  pullRequestComment(input: Omit<CommandBody<"pull_request_comment">, "type">, clientRequestId = newId()): Promise<CommandResult> {
    const { threadId, machine, ...rest } = input;
    return this.command({ type: "pull_request_comment", ...rest, ...this.panelThreadFields(threadId, machine) }, clientRequestId);
  }

  pullRequestUpdateComment(input: Omit<CommandBody<"pull_request_update_comment">, "type">, clientRequestId = newId()): Promise<CommandResult> {
    const { threadId, machine, ...rest } = input;
    return this.command({ type: "pull_request_update_comment", ...rest, ...this.panelThreadFields(threadId, machine) }, clientRequestId);
  }

  pullRequestSubmitReview(input: Omit<CommandBody<"pull_request_submit_review">, "type">, clientRequestId = newId()): Promise<CommandResult> {
    const { threadId, machine, ...rest } = input;
    return this.command({ type: "pull_request_submit_review", ...rest, ...this.panelThreadFields(threadId, machine) }, clientRequestId);
  }

  pullRequestReplyThread(input: Omit<CommandBody<"pull_request_reply_thread">, "type">, clientRequestId = newId()): Promise<CommandResult> {
    const { threadId, machine, ...rest } = input;
    return this.command({ type: "pull_request_reply_thread", ...rest, ...this.panelThreadFields(threadId, machine) }, clientRequestId);
  }

  pullRequestSetThreadResolution(input: Omit<CommandBody<"pull_request_set_thread_resolution">, "type">, clientRequestId = newId()): Promise<CommandResult> {
    const { threadId, machine, ...rest } = input;
    return this.command({ type: "pull_request_set_thread_resolution", ...rest, ...this.panelThreadFields(threadId, machine) }, clientRequestId);
  }

  pullRequestSetReaction(input: Omit<CommandBody<"pull_request_set_reaction">, "type">, clientRequestId = newId()): Promise<CommandResult> {
    const { threadId, machine, ...rest } = input;
    return this.command({ type: "pull_request_set_reaction", ...rest, ...this.panelThreadFields(threadId, machine) }, clientRequestId);
  }
  pullRequestSetFileViewed(input: Omit<CommandBody<"pull_request_set_file_viewed">, "type">, clientRequestId = newId()): Promise<CommandResult> {
    const { threadId, machine, ...rest } = input;
    return this.command({ type: "pull_request_set_file_viewed", ...rest, ...this.panelThreadFields(threadId, machine) }, clientRequestId);
  }

  pullRequestRequestReviewers(input: Omit<CommandBody<"pull_request_request_reviewers">, "type">, clientRequestId = newId()): Promise<CommandResult> {
    const { threadId, machine, ...rest } = input;
    return this.command({ type: "pull_request_request_reviewers", ...rest, ...this.panelThreadFields(threadId, machine) }, clientRequestId);
  }

  pullRequestSetLabels(input: Omit<CommandBody<"pull_request_set_labels">, "type">, clientRequestId = newId()): Promise<CommandResult> {
    const { threadId, machine, ...rest } = input;
    return this.command({ type: "pull_request_set_labels", ...rest, ...this.panelThreadFields(threadId, machine) }, clientRequestId);
  }

  pullRequestSetAssignees(input: Omit<CommandBody<"pull_request_set_assignees">, "type">, clientRequestId = newId()): Promise<CommandResult> {
    const { threadId, machine, ...rest } = input;
    return this.command({ type: "pull_request_set_assignees", ...rest, ...this.panelThreadFields(threadId, machine) }, clientRequestId);
  }

  pullRequestAssigneeCandidates(input: Omit<CommandBody<"pull_request_assignee_candidates">, "type">, clientRequestId = newId()): Promise<CommandResult> {
    const { threadId, machine, ...rest } = input;
    return this.command({ type: "pull_request_assignee_candidates", ...rest, ...this.panelThreadFields(threadId, machine) }, clientRequestId, { readOnly: true });
  }

  pullRequestMilestoneCandidates(input: import("../v1/seam/goat2/forge/forgePrActionsPort.ts").PrActionScope & { input: { query?: string } }, clientRequestId = newId()): Promise<CommandResult> {
    const { threadId, machine, ...rest } = input;
    return this.command({ type: "pull_request_milestone_candidates", ...rest, ...this.panelThreadFields(threadId, machine) } as unknown as CommandBody, clientRequestId, { readOnly: true });
  }

  pullRequestSetMilestone(input: import("../v1/seam/goat2/forge/forgePrActionsPort.ts").PrActionScope & { input: { milestone: number | null; expectedAccountId?: string } }, clientRequestId = newId()): Promise<CommandResult> {
    const { threadId, machine, ...rest } = input;
    return this.command({ type: "pull_request_set_milestone", ...rest, ...this.panelThreadFields(threadId, machine) } as unknown as CommandBody, clientRequestId);
  }

  pullRequestCapabilities(input: Omit<CommandBody<"pull_request_capabilities">, "type">, clientRequestId = newId()): Promise<CommandResult> {
    const { threadId, machine, ...rest } = input;
    return this.command({ type: "pull_request_capabilities", ...rest, ...this.panelThreadFields(threadId, machine) }, clientRequestId, { readOnly: true });
  }

  pullRequestReviewerCandidates(input: Omit<CommandBody<"pull_request_reviewer_candidates">, "type">, clientRequestId = newId()): Promise<CommandResult> {
    const { threadId, machine, ...rest } = input;
    return this.command({ type: "pull_request_reviewer_candidates", ...rest, ...this.panelThreadFields(threadId, machine) }, clientRequestId, { readOnly: true });
  }

  pullRequestLabelCandidates(input: Omit<CommandBody<"pull_request_label_candidates">, "type">, clientRequestId = newId()): Promise<CommandResult> {
    const { threadId, machine, ...rest } = input;
    return this.command({ type: "pull_request_label_candidates", ...rest, ...this.panelThreadFields(threadId, machine) }, clientRequestId, { readOnly: true });
  }
  pullRequestBaseCandidates(input: Omit<CommandBody<"pull_request_base_candidates">, "type">, clientRequestId = newId()): Promise<CommandResult> {
    const { threadId, machine, ...rest } = input;
    return this.command({ type: "pull_request_base_candidates", ...rest, ...this.panelThreadFields(threadId, machine) }, clientRequestId, { readOnly: true });
  }

  issueGet(input: Omit<CommandBody<"issue_get">, "type">, clientRequestId = newId()): Promise<CommandResult> {
    const { threadId, machine, ...rest } = input;
    return this.command({ type: "issue_get", ...rest, ...this.panelThreadFields(threadId, machine) }, clientRequestId, { readOnly: true });
  }
  issueComments(input: Omit<CommandBody<"issue_comments">, "type">, clientRequestId = newId()): Promise<CommandResult> {
    const { threadId, machine, ...rest } = input;
    return this.command({ type: "issue_comments", ...rest, ...this.panelThreadFields(threadId, machine) }, clientRequestId, { readOnly: true });
  }
  issueSearch(input: Omit<CommandBody<"issue_search">, "type">, clientRequestId = newId()): Promise<CommandResult> {
    const { threadId, machine, ...rest } = input;
    return this.command({ type: "issue_search", ...rest, ...this.panelThreadFields(threadId, machine) }, clientRequestId, { readOnly: true });
  }
  issueWrite(input: Omit<CommandBody<"issue_write">, "type">, clientRequestId = newId()): Promise<CommandResult> {
    const { threadId, machine, ...rest } = input;
    const readOnly = input.input.kind === "capabilities" || input.input.kind === "candidates";
    return this.command({ type: "issue_write", ...rest, ...this.panelThreadFields(threadId, machine) }, clientRequestId, { readOnly });
  }
  pullRequestWorkflowRuns(input: Omit<CommandBody<"pull_request_workflow_runs">, "type">, clientRequestId = newId()): Promise<CommandResult> {
    const { threadId, machine, ...rest } = input;
    return this.command({ type: "pull_request_workflow_runs", ...rest, ...this.panelThreadFields(threadId, machine) }, clientRequestId, { readOnly: true });
  }
  pullRequestDeployments(input: Omit<CommandBody<"pull_request_deployments">, "type">, clientRequestId = newId()): Promise<CommandResult> {
    const { threadId, machine, ...rest } = input;
    return this.command({ type: "pull_request_deployments", ...rest, ...this.panelThreadFields(threadId, machine) }, clientRequestId, { readOnly: true });
  }
  pullRequestCheckLog(input: Omit<CommandBody<"pull_request_check_log">, "type">, clientRequestId = newId()): Promise<CommandResult> {
    const { threadId, machine, ...rest } = input;
    return this.command({ type: "pull_request_check_log", ...rest, ...this.panelThreadFields(threadId, machine) }, clientRequestId, { readOnly: true });
  }

  pullRequestViewedFiles(input: Omit<CommandBody<"pull_request_viewed_files">, "type">, clientRequestId = newId()): Promise<CommandResult> {
    const { threadId, machine, ...rest } = input;
    return this.command({ type: "pull_request_viewed_files", ...rest, ...this.panelThreadFields(threadId, machine) }, clientRequestId, { readOnly: true });
  }
  pullRequestTimeline(input: Omit<CommandBody<"pull_request_timeline">, "type">, clientRequestId = newId()): Promise<CommandResult> {
    const { threadId, machine, ...rest } = input;
    return this.command({ type: "pull_request_timeline", ...rest, ...this.panelThreadFields(threadId, machine) }, clientRequestId, { readOnly: true });
  }

  pullRequestDiff(input: Omit<CommandBody<"pull_request_diff">, "type">, clientRequestId = newId()): Promise<CommandResult> {
    const { threadId, machine, ...rest } = input;
    return this.command({ type: "pull_request_diff", ...rest, ...this.panelThreadFields(threadId, machine) }, clientRequestId, { readOnly: true });
  }

  pullRequestDiffFileContents(input: Omit<CommandBody<"pull_request_diff_file_contents">, "type">, clientRequestId = newId()): Promise<CommandResult> {
    const { threadId, machine, ...rest } = input;
    return this.command({ type: "pull_request_diff_file_contents", ...rest, ...this.panelThreadFields(threadId, machine) }, clientRequestId, { readOnly: true });
  }

  pullRequestLinkedThreads(input: Omit<CommandBody<"pull_request_linked_threads">, "type">, clientRequestId = newId()): Promise<CommandResult> {
    const { threadId, machine, ...rest } = input;
    return this.command({ type: "pull_request_linked_threads", ...rest, ...this.panelThreadFields(threadId, machine) }, clientRequestId, { readOnly: true });
  }

  /** Read discovered forge providers and auth status (P3-G / S12). */
  forgeProviders(
    input: Omit<CommandBody<"forge_providers">, "type"> = {},
    clientRequestId = newId(),
  ): Promise<CommandResult> {
    const { threadId, machine, ...rest } = input;
    return this.command({ type: "forge_providers", ...rest, ...this.panelThreadFields(threadId, machine) }, clientRequestId, { readOnly: true });
  }

  /** GitHub App device sign-in on the connected host (forge lane L2); every action answers the status. */
  forgeGithubApp(
    action: ForgeGithubAppAction,
    host?: string,
    clientRequestId = newId(),
    machine?: MachineRef,
  ): Promise<CommandResult> {
    // Another machine (host_status remoteSourceControl): it signs in and keeps the token; the answer carries states,
    // accounts and the user code and verification URL GitHub shows a person.
    return this.command(
      { type: "forge_github_app", action, ...(host === undefined ? {} : { host }), ...(machine ? { machine } : {}) },
      clientRequestId,
      { readOnly: action === "status" },
    );
  }

  /** Subscribes to live agent_cursor frames without causing HostSnapshot re-renders. */
  subscribeAgentCursor(
    listener: (event: AgentCursorFrameEvent) => void,
    onReset?: () => void,
  ): () => void {
    this.agentCursorWatchers.add(listener);
    if (onReset) this.agentCursorResetWatchers.add(onReset);
    for (const event of this.lastAgentCursors.values()) listener(event);
    return () => {
      this.agentCursorWatchers.delete(listener);
      if (onReset) this.agentCursorResetWatchers.delete(onReset);
    };
  }

  subscribeBrowserOwners(listener: (event: BrowserOwnerEvent) => void): () => void {
    this.browserOwnerWatchers.add(listener);
    // A listener can outlive its previous subscription state while detached. Fence it before
    // replaying records whose host epoch is not known until the replay marker arrives.
    listener({ type: "browser_tab_owners_reset", threadId: null });
    for (const [threadId, owners] of this.browserOwners) {
      for (const owner of owners.values()) listener(owner);
      if (this.browserOwnersReady.has(threadId)) {
        const subId = this.snapshot.state.threads[threadId]?.subId;
        const ownerEpoch = this.browserOwnersReady.get(threadId);
        if (subId) listener({ type: "browser_tab_owners_caught_up", subId, threadId, ...(ownerEpoch ? { ownerEpoch } : {}) });
      }
    }
    return () => this.browserOwnerWatchers.delete(listener);
  }

  private clearBrowserOwners(threadId: string | null): void {
    if (threadId === null) { this.browserOwners.clear(); this.browserOwnersReady.clear(); }
    else { this.browserOwners.delete(threadId); this.browserOwnersReady.delete(threadId); }
    for (const listener of [...this.browserOwnerWatchers]) listener({ type: "browser_tab_owners_reset", threadId });
  }

  /** Create a local Git branch, optionally checking it out. */
  gitCreateBranch(
    input: Omit<CommandBody<"git_create_branch">, "type">,
    clientRequestId = newId(),
  ): Promise<CommandResult> {
    const { threadId, machine, ...rest } = input;
    return this.command({ type: "git_create_branch", ...rest, ...this.panelThreadFields(threadId, machine) }, clientRequestId);
  }

  /** Switch to a local or remote Git branch. */
  gitCheckoutBranch(
    input: Omit<CommandBody<"git_checkout_branch">, "type">,
    clientRequestId = newId(),
  ): Promise<CommandResult> {
    const { threadId, machine, ...rest } = input;
    return this.command({ type: "git_checkout_branch", ...rest, ...this.panelThreadFields(threadId, machine) }, clientRequestId);
  }

  /** Prepare a pull request checkout for a thread. */
  gitPreparePullRequestThread(
    input: Omit<CommandBody<"git_prepare_pull_request_thread">, "type">,
    clientRequestId = newId(),
  ): Promise<CommandResult> {
    const { threadId, machine, ...rest } = input;
    return this.command({ type: "git_prepare_pull_request_thread", ...rest, ...this.panelThreadFields(threadId, machine) }, clientRequestId);
  }

  /** Initialize a Git repository in the workspace. */
  gitInit(input: Omit<CommandBody<"git_init">, "type">, clientRequestId = newId()): Promise<CommandResult> {
    const { threadId, machine, ...rest } = input;
    return this.command({ type: "git_init", ...rest, ...this.panelThreadFields(threadId, machine) }, clientRequestId);
  }

  publishRepository(input: Omit<CommandBody<"publish_repository">, "type">, clientRequestId = newId()): Promise<CommandResult> {
    const { threadId, machine, ...rest } = input;
    return this.command({ type: "publish_repository", ...rest, ...this.panelThreadFields(threadId, machine) }, clientRequestId);
  }

  /** Delete a local Git branch (safe delete by default, force when requested). */
  gitDeleteBranch(
    input: Omit<CommandBody<"git_delete_branch">, "type">,
    clientRequestId = newId(),
  ): Promise<CommandResult> {
    const { threadId, machine, ...rest } = input;
    return this.command({ type: "git_delete_branch", ...rest, ...this.panelThreadFields(threadId, machine) }, clientRequestId);
  }

  /** Forward an MCP App iframe request to the host. */
  mcpAppRequest(
    input: Omit<CommandBody<"mcp_app_request">, "type">,
    clientRequestId = newId(),
  ): Promise<CommandResult> {
    return this.command({ type: "mcp_app_request", ...input }, clientRequestId);
  }

  /** Answer an open secret request without logging its value to the transcript. */
  answerSecretRequest(
    input: Omit<CommandBody<"answer_secret_request">, "type">,
    clientRequestId = newId(),
  ): Promise<CommandResult> {
    return this.command({ type: "answer_secret_request", ...input }, clientRequestId);
  }

  /** Take over an active handoff target (browser tab or desktop). */
  handoffTakeOver(
    input: Omit<CommandBody<"handoff_take_over">, "type">,
    clientRequestId = newId(),
  ): Promise<CommandResult> {
    return this.command({ type: "handoff_take_over", ...input }, clientRequestId);
  }

  /** Subscribes to cursor reset events (threadId on thread reset/unwatch, null on disconnect/close). */
  subscribeAgentCursorReset(listener: (threadId: ThreadId | null) => void): () => void {
    this.agentCursorResetWatchers.add(listener);
    return () => {
      this.agentCursorResetWatchers.delete(listener);
    };
  }

  /** All active per-target cursor snapshots for a watched thread (oldest -> most recently updated). */
  getThreadAgentCursors(threadId: string): readonly AgentCursorSnapshot[] {
    const byTarget = this.threadAgentCursors.get(threadId);
    return byTarget ? [...byTarget.values()] : [];
  }

  /** Highest-priority active desktop Computer Use cursor for a watched thread, ignoring browser tab cursors. */
  getThreadDesktopAgentCursor(threadId: string): AgentCursorSnapshot | null {
    const byTarget = this.threadAgentCursors.get(threadId);
    if (!byTarget || byTarget.size === 0) return null;
    return selectPrimaryDesktopAgentCursor(byTarget.values());
  }

  /** Latest active cursor snapshot for a watched thread (outside HostSnapshot). */
  getThreadAgentCursor(threadId: string, targetId?: string): AgentCursorSnapshot | null {
    const byTarget = this.threadAgentCursors.get(threadId);
    if (!byTarget || byTarget.size === 0) return null;
    if (targetId !== undefined) return byTarget.get(targetId) ?? null;
    const desktop = selectPrimaryDesktopAgentCursor(byTarget.values());
    if (desktop !== null) return desktop;
    let latest: AgentCursorSnapshot | null = null;
    for (const snapshot of byTarget.values()) latest = snapshot;
    return latest;
  }

  /** Subscribes to cursor updates for a single thread without waking other threads or HostSnapshot subscribers. */
  subscribeThreadAgentCursor(threadId: string, listener: () => void): () => void {
    let listeners = this.threadAgentCursorWatchers.get(threadId);
    if (!listeners) {
      listeners = new Set();
      this.threadAgentCursorWatchers.set(threadId, listeners);
    }
    listeners.add(listener);
    return () => {
      const current = this.threadAgentCursorWatchers.get(threadId);
      if (!current) return;
      current.delete(listener);
      if (current.size === 0) this.threadAgentCursorWatchers.delete(threadId);
    };
  }

  /** Clears active cursor state for one thread and notifies dedicated cursor subscribers. */
  clearThreadAgentCursor(threadId: string): void {
    this.clearThreadAgentCursorsInternal(threadId);
  }

  private notifyThreadAgentCursor(threadId: string): void {
    const listeners = this.threadAgentCursorWatchers.get(threadId);
    if (!listeners) return;
    for (const listener of [...listeners]) listener();
  }

  private clearThreadAgentCursorsInternal(threadId: string): void {
    const prefix = `${threadId}\u0000`;
    for (const key of [...this.lastAgentCursors.keys()]) {
      if (key.startsWith(prefix)) this.lastAgentCursors.delete(key);
    }
    for (const listener of [...this.agentCursorResetWatchers]) listener(threadId);
    if (this.threadAgentCursors.delete(threadId)) {
      this.notifyThreadAgentCursor(threadId);
    }
  }

  private clearAllAgentCursorsInternal(): void {
    this.lastAgentCursors.clear();
    for (const listener of [...this.agentCursorResetWatchers]) listener(null);
    if (this.threadAgentCursors.size > 0) {
      const cleared = [...this.threadAgentCursors.keys()];
      this.threadAgentCursors.clear();
      for (const threadId of cleared) this.notifyThreadAgentCursor(threadId);
    }
  }

  close() {
    this.intentionallyClosed = true;
    this.clearInboxResyncTimer();
    this.clearInboxPartial();
    this.inboxSubId = null;
    this.clearAllAgentCursorsInternal();
    this.clearBrowserOwners(null);
    if (this.snapshot.intentionallyClosed !== true) {
      this.set({ intentionallyClosed: true });
    }
    this.transport.close();
  }
}

const USAGE_LEDGER_AGGREGATE_NUMBERS = [
  "eventCount", "inputTokens", "cacheReadTokens", "cacheWriteTokens", "outputTokens", "reasoningTokens", "totalTokens",
  "cacheHitRate", "estimatedCostUsd", "effectiveCostUsd", "pricedEventCount", "unpricedEventCount",
] as const;

function isPlainRecord(value: unknown): value is Record<string, unknown> {
  return !!value && typeof value === "object" && !Array.isArray(value);
}

function isUsageLedgerAggregateLike(value: unknown): boolean {
  if (!isPlainRecord(value)) return false;
  if (!USAGE_LEDGER_AGGREGATE_NUMBERS.every((key) => typeof value[key] === "number" && Number.isFinite(value[key]))) return false;
  return value.reportedCostUsd === undefined || (typeof value.reportedCostUsd === "number" && Number.isFinite(value.reportedCostUsd));
}

function isUsageLedgerRowList(value: unknown, row: (rec: Record<string, unknown>) => boolean): boolean {
  return Array.isArray(value) && value.every((item) => isPlainRecord(item) && typeof item.provider === "string" && isUsageLedgerAggregateLike(item.aggregate) && row(item));
}

/** Every row the Usage page reads is checked, so a malformed frame reads as "could not report usage", never a crash. */
function isUsageLedgerBucketLike(value: unknown): boolean {
  if (!isPlainRecord(value)) return false;
  return (
    typeof value.window === "string" &&
    isUsageLedgerAggregateLike(value.totals) &&
    isUsageLedgerRowList(value.byProvider, () => true) &&
    isUsageLedgerRowList(value.byModel, (rec) => typeof rec.model === "string") &&
    isUsageLedgerRowList(value.byDay, (rec) => typeof rec.day === "string") &&
    isUsageLedgerRowList(
      value.bySession,
      (rec) =>
        typeof rec.sessionId === "string" &&
        Array.isArray(rec.models) &&
        rec.models.every((model) => typeof model === "string") &&
        (rec.firstSeen === undefined || typeof rec.firstSeen === "string") &&
        (rec.lastSeen === undefined || typeof rec.lastSeen === "string"),
    )
  );
}

function extractUsageLedgerSnapshot(value: unknown): UsageLedgerSnapshot | null {
  if (!value || typeof value !== "object" || Array.isArray(value)) return null;
  const rec = value as Record<string, unknown>;
  if (
    typeof rec.generatedAt !== "string" ||
    !isUsageLedgerBucketLike(rec.today) ||
    !isUsageLedgerBucketLike(rec.week7d) ||
    !isUsageLedgerBucketLike(rec.month30d) ||
    (rec.quarter90d !== undefined && !isUsageLedgerBucketLike(rec.quarter90d)) ||
    !isUsageLedgerBucketLike(rec.all)
  ) {
    return null;
  }
  return value as UsageLedgerSnapshot;
}

function extractUsageLedgerFromCommandValue(value: unknown): UsageLedgerSnapshot | null {
  if (!value || typeof value !== "object" || Array.isArray(value)) return null;
  const rec = value as Record<string, unknown>;
  return (
    extractUsageLedgerSnapshot(rec.usageLedger) ??
    extractUsageLedgerSnapshot(rec.snapshot) ??
    extractUsageLedgerSnapshot(rec.usage) ??
    extractUsageLedgerSnapshot(rec)
  );
}

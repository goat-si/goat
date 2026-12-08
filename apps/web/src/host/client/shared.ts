// HostClient shared types, constants and small helpers (split out of client.ts; re-exported there).
import type { StorageCleanupReport, StorageCleanupRun } from "../wire.ts";
import type { ProjectCloneSnapshot } from "@goat2/contracts-rs";
import type { HostState } from "../store.ts";
import { Outbox } from "../outbox.ts";
import type { AccessRefusal, ConnectionState } from "../transport.ts";
import type { FrameOf, HostFrame, LogLine, TerminalCursor, TerminalFrame, ThreadId, UsageLedgerSnapshot } from "../wire.ts";
import type { ServerProviderEntry } from "../../providers/wire.ts";
import type { AgentCursorSnapshot, AttachmentUploadUrl, ClientAppearanceSettings, CommandError, DecisionItem, InboxUnreadable, EnvironmentThemeRecord, FleetSnapshot, GitActionProgressEvent, MachineRef, Project, ThreadSearchResults, VcsListRefsResult } from "@goat2/contracts-rs";
import type { BackoffPolicy } from "@goat2/client";

export type WorkspaceFileScope = { readonly threadId?: string | undefined; readonly machine?: MachineRef | undefined };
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
export const INBOX_MAX_RESYNC_ATTEMPTS = 5;
/** Resync waits 25, 50, 100, 200, then 250 ms. */
export const INBOX_RESYNC_BACKOFF: BackoffPolicy = { baseMs: 25, maxMs: 250 };
export const MAX_INBOX_PARTS = 256;
export const MAX_INBOX_ITEMS = 50_000;
export const INBOX_PARTIAL_STALL_MS = 10_000;
/** Latest `open_machine` dial outcome for a remote machine on the current connection. */
export type MachineOpenState =
  | { readonly status: "idle" }
  | { readonly status: "opening"; readonly machine: MachineRef }
  | { readonly status: "open"; readonly machine: MachineRef }
  | { readonly status: "error"; readonly machine: MachineRef; readonly error: CommandError };
export const IDLE_MACHINE_OPEN_STATE: MachineOpenState = Object.freeze({ status: "idle" });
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
export const NO_STORAGE_CLEANUP: StorageCleanupFeed = { ready: false, report: null, run: null };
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

export type VcsAnswer = FrameOf<HostFrame, "vcs_commits" | "vcs_diff" | "vcs_patch" | "vcs_diff_file_contents" | "error">;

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
export const CACHE_LINES = 60;
/** A remote thread's subscribe waits for its card to name the machine (subscribeThreadView). */
export const REMOTE_MACHINE_UNAVAILABLE = "Remote machine is unavailable.";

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
export const THREAD_STREAM_FRAMES: ReadonlySet<string> = new Set(["thread_event", "thread_event_batch", "text_append", "thread_usage", "agent_cursor"]);
export interface CardWatcher {
  readonly cb: (changes: CardChanges) => void;
  readonly intervalMs: number;
  all: boolean;
  ids: Set<string>;
  scheduled: boolean;
  last: number;
  timer: ReturnType<typeof setTimeout> | null;
}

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

export type TerminalGrid = { cols: number; rows: number };
export type TerminalWatch = {
  terminalId: string;
  grid: TerminalGrid;
  after?: TerminalCursor;
  subId: string | null;
  scope?: WorkspaceFileScope;
  receive: (frame: TerminalFrame) => void;
};

export type WorkspaceWatchFrame = Extract<HostFrame, { type: "workspace_watching" | "workspace_changed" | "error" }>;
export type WorkspaceWatch = {
  cwd: string;
  directories: string[];
  subId: string | null;
  scope?: WorkspaceFileScope;
  receive: (frame: WorkspaceWatchFrame) => void;
};
export type PullRequestWatch = {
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
export type VcsStatusWatch = {
  readonly cwd: string;
  readonly includePr?: boolean;
  readonly includeBranchChanges?: boolean;
  readonly threadId?: import("@goat2/contracts-rs").ThreadId;
  readonly machine?: MachineRef;
  subId: string | null;
  readonly cb: (event: VcsStatusUpdateEvent) => void;
  readonly onError?: (error: { readonly code: string; readonly message: string }) => void;
};
export type VcsBranchWatch = {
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
export type PreviewFrameWatch = PreviewFrameSubscribeInput & {
  subId: string | null;
  /** Set for a thread on another machine: subscribed there only while this host relays (remotePreview). */
  readonly remoteMachine: MachineRef | null;
  readonly cb: (event: import("@goat2/contracts-rs").PreviewFrameEvent) => void;
  readonly onDisconnect?: () => void;
};
/** contracts limits::WORKSPACE_WATCH_DIRS_MAX: folders one subscription may watch (the nearest the root are kept). */
export const WORKSPACE_WATCH_DIRS_MAX = 1024;
export function capWatch(directories: readonly string[]): string[] {
  const unique = [...new Set(directories)];
  if (unique.length <= WORKSPACE_WATCH_DIRS_MAX) return unique.sort();
  const depth = (path: string) => (path === "" ? 0 : path.split("/").length);
  return unique.sort((a, b) => depth(a) - depth(b) || (a < b ? -1 : 1)).slice(0, WORKSPACE_WATCH_DIRS_MAX).sort();
}

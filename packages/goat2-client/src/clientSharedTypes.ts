// The host client's shared feed, answer, watch and snapshot shapes and their small helpers (Part 3 Wave 6A, from the web
// host client's shared.ts) so the Web/Desktop UI and the phone read one set of types. The pull request, VCS and preview
// watch types are watchCommands.ts's.
import type {
  AgentCursorSnapshot,
  ClientAppearanceSettings,
  CommandError,
  DecisionItem,
  AppearanceLayoutSlots,
  AppearanceThemeAction,
  EnvironmentThemeRecord,
  FleetSnapshot,
  FoldedTurnDigest,
  GitActionProgressEvent,
  HostFrame,
  InboxUnreadable,
  LiveViewControlState,
  LogLine,
  MachineRef,
  Project,
  ProjectCloneSnapshot,
  ServerProviderEntry,
  StorageCleanupReport,
  StorageCleanupRun,
  TerminalCursor,
  ThreadId,
  ThreadSearchResults,
  UsageLedgerSnapshot,
  VcsListRefsResult,
} from "@goat2/contracts-rs";
import type { BackoffPolicy } from "./backoff.ts";
import type { ComputerUseStateSnapshot } from "./computerUseState.ts";
import type { HostAccessRefusal, HostConnectionState } from "./connectionLifecycle.ts";
import type { HostState } from "./hostStore.ts";
import type { OutboxEntry } from "./outbox.ts";
import type { FrameOf, TerminalFrame } from "./wire.ts";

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
  /** True when the host advertises cross-provider handoff on the providers feed (HostFrame::Providers.providerHandoff). */
  readonly providerHandoff: boolean;
};
/** The host's storage cleanup feed (C5-37): ready once the host serves it, the latest finished report and, on a host that
 * sends it (lane WC), the latest run with its progress (run.state === "running" while one is going). */
export type StorageCleanupFeed = {
  readonly ready: boolean;
  readonly report: StorageCleanupReport | null;
  readonly run?: StorageCleanupRun | null;
};
export const NO_STORAGE_CLEANUP: StorageCleanupFeed = { ready: false, report: null, run: null };
/** Per-command options for HostClient.command(). */
export interface CommandOptions {
  /** Timeout override honored when commandTimeoutMs is at its default (tests overriding commandTimeoutMs still win). */
  readonly timeoutMs?: number;
  /** Read-only command: a client timeout or disconnect reports a retryable read error instead of write unknown_outcome. */
  readonly readOnly?: boolean;
  /** Retain the pending waiter while connected (as fork_thread does) so slow host answers are never discarded. */
  readonly retainWhileConnected?: boolean;
  /** Optional listener receiving live git_action_progress frames for this command's reqId. */
  readonly onGitActionProgress?: (event: GitActionProgressEvent) => void;
}

/** list_refs's answer: v1 VcsListRefsResult, or the host's command error. */
export type ListRefsAnswer = { readonly ok: true; readonly value: VcsListRefsResult } | { readonly ok: false; readonly error: CommandError };
/** search_threads's answer (P5-S): the host's ThreadSearchResults, or its command error. */
export type SearchThreadsAnswer = { readonly ok: true; readonly value: ThreadSearchResults } | { readonly ok: false; readonly error: CommandError };
/** Forward-compatible host appearance read/update answers (<dataDir>/settings/client.json). */
export type AppearanceSettingsPatch = {
  readonly themeMode?: string;
  readonly themeId?: string | null;
  readonly customThemes?: ReadonlyArray<EnvironmentThemeRecord>;
  /** Keep, undo, restore or reset (host_status.appearanceReview hosts only). */
  readonly themeAction?: AppearanceThemeAction;
  /** The person's own layout slots (host_status.themeStudio hosts only). Slots left out stay as they are. */
  readonly layout?: AppearanceLayoutSlots;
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
export type VcsAnswer = FrameOf<HostFrame, "vcs_commits" | "vcs_diff" | "vcs_patch" | "vcs_diff_file_contents" | "checkpoint_restore" | "checkpoint_redo" | "error">;
export type LiveViewControlListener = (control: LiveViewControlState) => void;

export interface CacheSnapshot extends Pick<HostState, "cards" | "bots"> {
  /** Last lines of recently shown threads, so a cold start draws them at once. */
  lines?: Record<string, LogLine[]>;
  /** The host replay rule each thread's lines were kept under (thread_caught_up replayRule; G28). A thread with lines
   * and no entry was saved before the rule was kept, which reads as rule 0. */
  replayRules?: Record<string, number>;
  /** Folded-turn digests that reach each thread's cached lines (Perf-R6a): a cursor resume never resends their work. */
  foldedTurns?: Record<string, FoldedTurnDigest[]>;
}
export interface CacheStorage {
  load(): CacheSnapshot | null;
  save(snapshot: CacheSnapshot): void;
  /** A save that can wait: the last build asked for runs once per window, or on flush. It answers null while there is
   * nothing whole to keep: the stored copy stays, and the catch-up that makes the state whole asks again. */
  saveLazily?(build: () => CacheSnapshot | null): void;
  /** Writes what is waiting now. */
  flush?(): void;
  /** Drops what is cached (a host that refused this device, P1-01.5). */
  clear?(): void;
  /** The refusal remembered across restarts, offline too, until the host accepts this device again. */
  refusal?(): HostAccessRefusal | null;
  setRefusal?(reason: HostAccessRefusal | null): void;
}
export const CACHE_LINES = 60;
/** How long cache saves wait for the cards of a machine that started over. Its cursor entry stays at 0 when it has none, so
 * the wait ends by itself, before the lazy write (SNAPSHOT_CACHE_LAZY_MS) that its catch-up asked for. */
export const CARDS_REPLAY_HOLD_MS = 20_000;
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
/** Card frames are published together at most this often while visible (coalesces bursts to avoid 60Hz full-map clones). */
export const CARD_PUBLISH_MS = 150;
/** ... and at most this often while the document is hidden (owner 2026-11-30, P5-N: the same 250 ms as the card
 * watchers, so a hidden window streaming next to 10,000 cards stays within PRD perf.md's hidden-window budget). */
export const CARD_PUBLISH_HIDDEN_MS = 250;
/** Frames of one thread's stream: they change only that thread's view, never the cards. */
export const THREAD_STREAM_FRAMES: ReadonlySet<string> = new Set(["thread_event", "thread_event_batch", "text_append", "thread_usage", "agent_cursor", "prompt_suggestion", "thread_live_work"]);

export interface HostSnapshot {
  state: HostState;
  connection: HostConnectionState;
  /** True once the WebSocket/transport has opened at least once in this session (distinguishes cold offline from drop/crash). */
  everConnected?: boolean;
  /** Number of times an open connection dropped unexpectedly (helps surface host restart/crash reconnection banners). */
  disconnectCount?: number;
  /** True when the client was intentionally closed via close(); cleared on reconnect so clean shutdowns don't look like crashes. */
  intentionallyClosed?: boolean;
  /** Cards shown come from the last session's cache until cards_caught_up. */
  fromCache: boolean;
  /** The host refused this device (P1-01.5): nothing it sent or the cache held is shown until it accepts it again. */
  accessRefused?: HostAccessRefusal | null;
  outbox: readonly OutboxEntry[];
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
/** A client-unique id (reqId, clientRequestId, subscription key): time, a counter and a random tail. */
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
  /** The attach that ended on this subscription: its epoch and the number of its end. */
  ended?: { readonly epoch: number; readonly finalSeq: number } | null;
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
/** contracts limits::WORKSPACE_WATCH_DIRS_MAX: folders one subscription may watch (the nearest the root are kept). */
export const WORKSPACE_WATCH_DIRS_MAX = 1024;
export function capWatch(directories: readonly string[]): string[] {
  const unique = [...new Set(directories)];
  if (unique.length <= WORKSPACE_WATCH_DIRS_MAX) return unique.sort();
  const depth = (path: string) => (path === "" ? 0 : path.split("/").length);
  return unique.sort((a, b) => depth(a) - depth(b) || (a < b ? -1 : 1)).slice(0, WORKSPACE_WATCH_DIRS_MAX).sort();
}

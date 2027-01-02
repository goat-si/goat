import type {
  AgentCursorSnapshot,
  CardCursor,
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
} from "@goat2/contracts-rs";
import type { BackoffPolicy } from "./backoff.ts";
import type { ComputerUseStateSnapshot } from "./computerUseState.ts";
import type { HostAccessRefusal, HostConnectionState } from "./connectionLifecycle.ts";
import type { HostState } from "./hostStore.ts";
import type { OutboxEntry } from "./outbox.ts";
import type { FrameOf, TerminalFrame } from "./wire.ts";

export type WorkspaceFileScope = { readonly threadId?: string | undefined; readonly machine?: MachineRef | undefined };
export type ProjectsFeed = { readonly projects: ReadonlyArray<Project>; readonly unavailable: string | null };
export interface ProjectClonesFeed { readonly clones: ReadonlyArray<ProjectCloneSnapshot>; readonly unavailable: string | null }
/** Last whole fleet snapshot; kept across disconnects until replaced, never cleared. */
export type FleetFeed = { readonly snapshot: FleetSnapshot | null; readonly unavailable: string | null };
export interface InboxFeed {
  readonly loaded: boolean;
  readonly items: ReadonlyArray<DecisionItem>;
  readonly unreadable?: InboxUnreadable;
  readonly unavailable: string | null;
}
export const INBOX_MAX_RESYNC_ATTEMPTS = 5;
export const INBOX_RESYNC_BACKOFF: BackoffPolicy = { baseMs: 25, maxMs: 250 };
export const INBOX_PARTIAL_STALL_MS = 10_000;
export type MachineOpenState =
  | { readonly status: "idle" }
  | { readonly status: "opening"; readonly machine: MachineRef }
  | { readonly status: "open"; readonly machine: MachineRef }
  | { readonly status: "error"; readonly machine: MachineRef; readonly error: CommandError };
export const IDLE_MACHINE_OPEN_STATE: MachineOpenState = Object.freeze({ status: "idle" });
export type ProviderFeedState = {
  readonly generation: number;
  readonly status: "idle" | "connecting" | "live" | "disconnected" | "refused";
  readonly providers: ServerProviderEntry[] | null;
  readonly refusal: string | null;
  readonly providerHandoff: boolean;
};
export type StorageCleanupFeed = {
  readonly ready: boolean;
  readonly report: StorageCleanupReport | null;
  readonly run?: StorageCleanupRun | null;
};
export const NO_STORAGE_CLEANUP: StorageCleanupFeed = { ready: false, report: null, run: null };
export interface CommandOptions {
  /** Honored only when commandTimeoutMs is at its default. */
  readonly timeoutMs?: number;
  /** Timeouts/disconnects report a retryable read error instead of unknown_outcome. */
  readonly readOnly?: boolean;
  readonly retainWhileConnected?: boolean;
  readonly onGitActionProgress?: (event: GitActionProgressEvent) => void;
}

export type SearchThreadsAnswer = { readonly ok: true; readonly value: ThreadSearchResults } | { readonly ok: false; readonly error: CommandError };
export type AppearanceSettingsPatch = {
  readonly themeMode?: string;
  readonly themeId?: string | null;
  readonly customThemes?: ReadonlyArray<EnvironmentThemeRecord>;
  readonly themeAction?: AppearanceThemeAction;
  readonly layout?: AppearanceLayoutSlots;
};
export type AppearanceReadAnswer =
  | { readonly ok: true; readonly value: ClientAppearanceSettings }
  | { readonly ok: false; readonly unsupported: boolean; readonly error?: CommandError };
export type AppearanceUpdateAnswer =
  | { readonly ok: true; readonly value?: ClientAppearanceSettings }
  | { readonly ok: false; readonly unsupported: boolean; readonly error?: CommandError };
export interface AgentCursorFrameEvent {
  readonly threadId: ThreadId;
  readonly snapshot: AgentCursorSnapshot;
  readonly subId: string;
  readonly machine?: MachineRef | undefined;
}
export type VcsAnswer = FrameOf<HostFrame, "vcs_commits" | "vcs_diff" | "vcs_patch" | "vcs_diff_file_contents" | "checkpoint_restore" | "checkpoint_redo" | "error">;

export interface CacheSnapshot extends Pick<HostState, "cards" | "bots"> {
  lines?: Record<string, LogLine[]>;
  /** Absent entry for cached lines means replay rule 0. */
  replayRules?: Record<string, number>;
  foldedTurns?: Record<string, FoldedTurnDigest[]>;
  cardCursor?: CardCursor | null;
  cardEventLogId?: string | null;
  threadEventLogIds?: Record<string, string>;
}
export interface CacheStorage {
  load(): CacheSnapshot | null;
  save(snapshot: CacheSnapshot): void;
  /** Throttled save; returning null from build preserves the existing stored snapshot. */
  saveLazily?(build: () => CacheSnapshot | null): void;
  flush?(): void;
  clear?(): void;
  refusal?(): HostAccessRefusal | null;
  setRefusal?(reason: HostAccessRefusal | null): void;
}
export const CACHE_LINES = 60;
export const CARDS_REPLAY_HOLD_MS = 20_000;
export const REMOTE_MACHINE_UNAVAILABLE = "Remote machine is unavailable.";

export interface CardChanges {
  readonly all: boolean;
  readonly ids: ReadonlySet<string>;
}
export const CARD_WATCH_INTERVAL_MS = 250;
export const CARD_PUBLISH_MS = 150;
export const CARD_PUBLISH_HIDDEN_MS = 250;
export const THREAD_STREAM_FRAMES: ReadonlySet<string> = new Set(["thread_event", "thread_event_batch", "text_append", "thread_usage", "agent_cursor", "prompt_suggestion", "thread_live_work"]);

export interface HostSnapshot {
  state: HostState;
  connection: HostConnectionState;
  everConnected?: boolean;
  disconnectCount?: number;
  intentionallyClosed?: boolean;
  fromCache: boolean;
  accessRefused?: HostAccessRefusal | null;
  outbox: readonly OutboxEntry[];
  demo: string | null;
  usageLedger?: UsageLedgerSnapshot | null;
  usageLedgerUnavailable?: boolean;
  computerUseState?: ComputerUseStateSnapshot;
}

let seq = 0;
export const newId = () => `${Date.now().toString(36)}-${(++seq).toString(36)}-${Math.random().toString(36).slice(2, 8)}`;

export const CLOSED_THREADS_KEPT = 5;
export const TOOL_OUTPUT_BATCH_MS = 100;

export type TerminalGrid = { cols: number; rows: number };
export type TerminalWatch = {
  terminalId: string;
  grid: TerminalGrid;
  after?: TerminalCursor;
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
/** Matches host WORKSPACE_WATCH_DIRS_MAX; keeps paths closest to the root. */
export const WORKSPACE_WATCH_DIRS_MAX = 1024;
export function capWatch(directories: readonly string[]): string[] {
  const unique = [...new Set(directories)];
  if (unique.length <= WORKSPACE_WATCH_DIRS_MAX) return unique.sort();
  const depth = (path: string) => (path === "" ? 0 : path.split("/").length);
  return unique.sort((a, b) => depth(a) - depth(b) || (a < b ? -1 : 1)).slice(0, WORKSPACE_WATCH_DIRS_MAX).sort();
}

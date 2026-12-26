// surfaces.ts declarations for whole screens and their parts: inbox, faces, notifications, About updates, review
// comments, Fleet and Machines, Pull Requests, storage cleanup, Computer Use, archived threads, fleet updates and the
// agent cursor (re-exported by surfaces.types.ts).
import type { ComponentType, ReactNode } from "react";
import type { MachineDecommissionRecord, MachineDecommissionOptions } from "@goat2/contracts-rs";
import type { DecommissionAction } from "./fleet/fleetDecommissionClient.ts";

/** The needs-you inbox from v1 (lane F, gap G6; structure/71): v1's DecisionInbox page, its sidebar row, the summary count. */
/** A bot's answer drawn by v1's ChatMarkdown, as the thread timeline draws an assistant message (gap G8); brings its own [data-v1] boundary. */
export declare const V1BotMarkdown: ComponentType<{
  readonly text: string;
  readonly streaming?: boolean;
  readonly streamingId?: string;
  readonly threadId?: string | null | undefined;
  readonly cwd?: string | null | undefined;
}>;
/** Master-detail inbox screen (standalone split: sidebar + interactive detail well). */
export type V1InboxFilter = "all" | "decisions" | "approvals" | "questions";
export declare const V1InboxScreen: ComponentType<{
  readonly onOpenThread: (threadId: string) => void;
  readonly onOpenComputerUseSettings?: () => void;
}>;
export declare const V1InboxSidebar: ComponentType<{
  readonly selectedKey: string | null;
  readonly onSelectKey: (key: string) => void;
  readonly query: string;
  readonly onQueryChange: (query: string) => void;
  readonly filter: V1InboxFilter;
  readonly onFilterChange: (filter: V1InboxFilter) => void;
  readonly skipOrder?: ReadonlyArray<string>;
}>;
export declare const V1InboxDetail: ComponentType<{
  readonly selectedKey: string | null;
  readonly onSelectKey: (key: string | null) => void;
  readonly query: string;
  readonly filter: V1InboxFilter;
  readonly onClearFilters?: () => void;
  readonly skipOrder?: ReadonlyArray<string>;
  readonly onSkipItem?: (id: string, activeIds?: ReadonlyArray<string>) => void;
  readonly onOpenThread: (threadId: string) => void;
  readonly onOpenComputerUseSettings?: () => void;
}>;
export declare function useV1InboxSummary(): { readonly count: number; readonly total: number };
/** What the inbox reads from the host (seam goat2/inbox/source.ts); the workspace's InboxBridge publishes it. */
export declare function setGoat2InboxSource(source: {
  readonly connected: boolean;
  readonly waiting: ReadonlyArray<string>;
  readonly unwatched?: ReadonlyArray<string>;
  readonly outdated?: ReadonlyArray<string>;
  readonly loading?: boolean;
  readonly cards: Readonly<Record<string, import("@goat2/contracts-rs").ThreadCard>>;
  readonly threads: Readonly<Record<string, {
    readonly open: ReadonlyArray<import("@goat2/contracts-rs").RequestOpened & { readonly at?: string }>;
    readonly items: Readonly<Record<string, import("@goat2/contracts-rs").TurnItem>>;
    readonly caughtUp: boolean;
  }>>;
  readonly inbox?: {
    readonly loaded: boolean;
    readonly items: ReadonlyArray<import("@goat2/contracts-rs").DecisionItem>;
    readonly unreadable?: import("@goat2/contracts-rs").InboxUnreadable;
    readonly unavailable?: string | null;
  } | null;
  /** This machine's own node id (the fleet's local machine), null while the fleet is not known. */
  readonly localNodeId?: string | null;
} | null): void;
/** A resolve_request body the inbox sends (the composer dock's bodies). */
export type V1InboxResolve = { readonly threadId: string; readonly requestId: string } & (
  | { readonly outcome: string }
  | { readonly outcome: "answered"; readonly answers: Record<string, string | string[]> }
  | { readonly outcome: "answered"; readonly text: string }
  | { readonly outcome: "decided"; readonly optionId: string }
);
/** Installs how the inbox's answers reach the host (resolve_request); returns the uninstall. */
export declare function installGoat2InboxPort(port: {
  resolve(body: V1InboxResolve): Promise<{ readonly ok: true } | { readonly ok: false; readonly message: string }>;
} | null): () => void;

/**
 * A bot's face from v1's face engine (lane F; owner FACE FINAL): v1's states, hold and eye motion for every bot; the GOAT bot
 * (main) draws v1's GOAT head, a member its bot-face shape with the same eyes. place ranks the page's one moving face.
 */
export declare const V1BotFace: ComponentType<{
  readonly face: {
    readonly shape: string;
    readonly color: string;
    readonly imageUrl?: string | null | undefined;
    readonly imageCrop?: string | null | undefined;
  };
  readonly main: boolean;
  readonly size: number;
  readonly place: "rail" | "list" | "header";
  readonly card: import("@goat2/contracts-rs").ThreadCard | null;
  readonly workers: ReadonlyArray<import("@goat2/contracts-rs").ThreadCard>;
  readonly waitingCount: number;
  readonly reading?: boolean;
  readonly title?: string;
  readonly seed?: string | null | undefined;
  readonly machineId?: string | null | undefined;
}>;
/** A face in a given state with v1's drawing and motion (face gallery, new-bot preview). */
export declare const V1BotFaceAt: ComponentType<{
  readonly shape: string;
  readonly color: string;
  readonly imageUrl?: string | null | undefined;
  readonly imageCrop?: string | null | undefined;
  readonly main: boolean;
  readonly size: number;
  readonly place: "rail" | "list" | "header" | "guide";
  readonly state: "idle" | "reading" | "working" | "connecting" | "waiting" | "failed" | "finished" | "sleeping";
  readonly title?: string | undefined;
  readonly seed?: string | null | undefined;
  readonly machineId?: string | null | undefined;
}>;

/** v1's thread notification mode (packages/contracts/src/settings.ts NotificationMode; default "off"). */
export type V1NotificationMode = "off" | "notifications" | "sound" | "notifications-and-sound";
/** The v1 gate's observation of one thread (components/ThreadNotificationCoordinator.logic.ts:15-26). */
export interface V1NotificationObservation {
  readonly attention: string | null;
  readonly requestId?: string | null;
  readonly settled: boolean;
  readonly completedAt: number | null;
  readonly backgroundWake: boolean;
}
/** v1 createThreadNotificationGate (logic.ts:42-129): first sightings, archived, quiet and snoozed threads stay silent. */
export interface V1NotificationGate<Key> {
  observe(
    key: Key,
    prior: V1NotificationObservation | undefined,
    next: V1NotificationObservation,
    options: { readonly archived: boolean; readonly quiet: boolean; readonly snoozed?: boolean },
  ): void;
  pause(): void;
  retain(keys: ReadonlySet<Key>): void;
  clear(): void;
}
/** v1 BackgroundThreadSnapshot (components/backgroundThreadAnnouncement.ts:13-25); runStatus is a v1 run status. */
export interface V1BackgroundThreadSnapshot {
  readonly key: string;
  readonly title: string;
  readonly request: "approval" | "input" | null;
  readonly requestId: string | null;
  readonly runId: string | null;
  readonly runStatus: "queued" | "running" | "completed" | "failed" | "interrupted" | "cancelled" | null;
  readonly activeRunId: string | null;
  readonly snoozed: boolean;
}
export type V1BackgroundThreadMemory = ReadonlyMap<string, unknown>;
/** The lifted v1 notification pieces (seam goat2/notifications.ts): mode setting, sounds, tag, gate, announcements. */
export declare const v1Notifications: {
  mode(): V1NotificationMode;
  setMode(mode: V1NotificationMode): Promise<boolean>;
  /** Called on every v1 client settings change. */
  subscribe(listener: () => void): () => void;
  readonly modeLabels: Readonly<Record<V1NotificationMode, string>>;
  hasDesktopNotifications(mode: V1NotificationMode): boolean;
  hasNotificationSound(mode: V1NotificationMode): boolean;
  playSound(kind: "completion" | "input", shouldPlay: () => boolean): Promise<void>;
  unlockAudio(): void;
  /** v1 threadNotificationTag for GOAT 2's one environment (short hash, Windows drops long tags). */
  tag(threadId: string): string;
  createGate<Key>(notify: (key: Key, kind: "input" | "completion") => void): V1NotificationGate<Key>;
  nextBackgroundAnnouncement(
    memory: V1BackgroundThreadMemory,
    threads: ReadonlyArray<V1BackgroundThreadSnapshot>,
    openThreadKey: string | null,
  ): { readonly memory: V1BackgroundThreadMemory; readonly announcement: string | null };
  /** v1 createLiveRegion (hooks/useLiveRegion.ts): a polite live region written straight to the DOM. */
  createLiveRegion(): { attach(node: HTMLElement | null): void; announce(text: string): void; clear(): void };
};
export type AboutUpdateInstallPolicy = "restart-when-idle" | "install-on-quit" | "paused";
export interface AboutUpdateStatusProps {
  readonly description: string;
  readonly actionLabel: string | null;
  readonly busy: boolean;
  readonly onAction?: () => void;
  readonly versionDelta?: string;
  readonly downloadPercent?: number;
  readonly onLater?: () => void;
  readonly installPolicy?: AboutUpdateInstallPolicy;
  readonly installPolicyDisabled?: boolean;
  readonly onInstallPolicyChange?: (policy: AboutUpdateInstallPolicy) => void;
  /** Notes of the offered update, newest first (desktop releaseNotes.ts). Empty or absent: nothing is shown. */
  readonly releaseNotes?: ReadonlyArray<AboutUpdateReleaseNote>;
  /** Releases between the running and the offered version whose notes were cut off. */
  readonly omittedReleaseCount?: number;
  /** After a failed install or download: the version's release page, to install it by hand (GOAT 1 #3993). */
  readonly manualDownload?: { readonly version: string; readonly url: string };
  /** Why the last update did not install (the Windows installer's message and folder, #4262). */
  readonly failureNotice?: string;
  /** Opens the update helper log for troubleshooting. */
  readonly onOpenUpdateLog?: () => void;
}
/** One release's notes as the desktop updater normalizes them (v1 DesktopUpdateReleaseNote, ipc.ts). */
export interface AboutUpdateReleaseNote {
  readonly version: string;
  readonly items: ReadonlyArray<string>;
  readonly totalItems: number;
  readonly intro?: string;
  readonly stats?: string;
}
export declare const AboutSettingsScreen: ComponentType<{
  readonly updateStatus?: AboutUpdateStatusProps;
}>;
/** Settings › Notifications (P5-N): v1's Notifications section (SettingsPanels.tsx:818-835: the Thread notifications
 * row, NotificationSettings.tsx) with GOAT 2's results choice, and v1's Bot alerts section (GoatBotAlertSettings.tsx)
 * for this computer. */
export declare const NotificationSettingsScreen: ComponentType<{
  readonly threadAlerts: "needs_you" | "needs_you_and_results";
  readonly onThreadAlertsChange: (value: "needs_you" | "needs_you_and_results") => void;
  readonly botAlerts: "needs_you" | "needs_you_and_results" | "off";
  readonly onBotAlertsChange: (value: "needs_you" | "needs_you_and_results" | "off") => void;
  /** A status line under the bot alerts row (a save that failed). */
  readonly botAlertsStatus: string | null;
  readonly botAlertsSaving: boolean;
  /** Host-owned cross-surface notification settings (quiet hours, turn completion, phone-away/hold). */
  readonly hostNotifications?: import("@goat2/contracts-rs").HostNotificationSettings;
  readonly onHostNotificationsChange?: (value: import("@goat2/contracts-rs").HostNotificationSettings) => void;
  readonly hostNotificationsSaving?: boolean;
  readonly hostNotificationsStatus?: string | null;
}>;
/** P3-D: one diff line comment from the Changes tab, waiting for its thread's next message (opaque to GOAT 2 code). */
export interface V1ReviewComment {
  readonly id: string;
}
/** P3-D (PRD part3/diff.md section 4): a main thread's line comments go above its composer's input and out with the
 * next message, after the typed text (v1's legacy send: one <review_comment> block per comment). */
export declare const reviewComments: {
  /** The thread's comments, the same array until they change; none for null. */
  readonly useThreadComments: (threadId: string | null) => ReadonlyArray<V1ReviewComment>;
  /** The message text with the comments after it (the text alone without comments). */
  readonly messageWith: (text: string, comments: ReadonlyArray<V1ReviewComment>) => string;
  /** Drops comments that went out (one saved meanwhile stays). */
  readonly remove: (threadId: string, commentIds: ReadonlyArray<string>) => void;
  /** The comments as chips above the input, each removable. */
  readonly Chips: ComponentType<{ readonly threadId: string; readonly comments: ReadonlyArray<V1ReviewComment> }>;
  /** A sent message's typed text and its trailing comment blocks (none: the message, "" and 0). */
  readonly split: (message: string) => { readonly text: string; readonly blocks: string; readonly count: number };
  /** The typed text with its blocks after it again. */
  readonly join: (text: string, blocks: string) => string;
  /** A queue row's or outbox line's text: the typed text and "N line comments". */
  readonly summary: (message: string) => string;
};
/** S2-15: one browser element/page annotation waiting for its thread's next message (opaque to GOAT 2 code). */
export interface V1PreviewAnnotation {
  readonly id: string;
}
/** S2-15: a main thread's browser element/page annotations go above its composer's input and out with the next message. */
export declare const previewAnnotations: {
  readonly useThreadAnnotations: (threadId: string | null) => ReadonlyArray<V1PreviewAnnotation>;
  readonly messageWith: (text: string, annotations: ReadonlyArray<V1PreviewAnnotation>) => string;
  readonly remove: (threadId: string, annotationIds: ReadonlyArray<string>) => void;
  readonly Chips: ComponentType<{ readonly threadId: string; readonly annotations: ReadonlyArray<V1PreviewAnnotation> }>;
  readonly split: (message: string) => { readonly text: string; readonly blocks: string; readonly count: number };
  readonly join: (text: string, blocks: string) => string;
  readonly summary: (message: string) => string;
};

/** Fleet: the header, Table | Devices | Routing | Analysis tabs, FleetGraph and the Machines table, over the host's fleet feed. */
export type V1FleetTab = "table" | "devices" | "routing" | "analysis";
export declare const V1FleetScreen: ComponentType<{
  readonly snapshot: import("@goat2/contracts-rs").FleetSnapshot | null;
  readonly unavailable: string | null;
  readonly live: boolean;
  readonly tab: V1FleetTab;
  readonly onTab: (tab: V1FleetTab) => void;
  readonly selectedMachineId: string | null;
  readonly onSelectMachine: (machineId: string | null) => void;
  /** A machine row's "Settings…": Settings › Machines on that machine. */
  readonly onOpenSettings: (machineId: string) => void;
  /** Opens a live session thread from the selected machine's sessions panel. */
  readonly onOpenThread?: ((threadKey: string) => void) | undefined;
  /** Live thread cards from the host store. */
  readonly cards?: Readonly<Record<string, import("@goat2/contracts-rs").ThreadCard>> | undefined;
  readonly onNewThread?: ((machineId: string) => void) | undefined;
  /** Optional host cordon toggle callback. */
  readonly onCordonMachine?: ((machineId: string, cordoned: boolean) => void | Promise<void>) | undefined;
  /** Optional host drain toggle callback. */
  readonly onDrainMachine?: ((machineId: string, draining: boolean) => void | Promise<void>) | undefined;
  readonly onHideMachine?: ((machineId: string, hidden: boolean) => void | Promise<void>) | undefined;
  readonly fallbackNotices?: Readonly<Record<string, string | undefined>> | undefined;
  /** The host's machine decommissions by device id (#4437). */
  readonly decommissions?: Readonly<Record<string, MachineDecommissionRecord>> | undefined;
  /** Previews, runs or aborts a machine's decommission (#4437). */
  readonly onDecommission?:
    | ((
        machineId: string,
        options: MachineDecommissionOptions,
        action: DecommissionAction,
      ) => Promise<MachineDecommissionRecord>)
    | undefined;
  /** Optional host finish-drain callback (draining -> drained); rejects with the host's reason while runs remain. */
  readonly onCompleteDrainMachine?: ((machineId: string) => void | Promise<void>) | undefined;
  /** Optional override for host-reported Raft/control-plane health metadata. */
  readonly controlPlane?: import("./fleet/fleetControlMeta.ts").HostControlPlaneMetadata | null | undefined;
  /** Optional retry/refresh action for the Raft control-plane recovery banner. */
  readonly onRetryControlPlane?: (() => void) | undefined;
  /** Optional details/settings action for the Raft control-plane recovery banner. */
  readonly onOpenControlPlaneDetails?: (() => void) | undefined;
  /** The host's security alerts (identity alerts), drawn above the graph and under the Analysis header. */
  readonly alerts?: ReactNode;
  /** Drawn beside the tabs (Add a machine). */
  readonly headerAction?: ReactNode;
  /** Compact full-width hairline Control Band beneath the Fleet header. */
  readonly controlBand?: ReactNode;
  /** Devices tab panel content (Physical iOS/Android + Paired Mobile Devices). */
  readonly devicesPanel?: ReactNode;
  /** Routing tab panel content (Tailscale Proxy Routing + Runtime Tiers). */
  readonly routingPanel?: ReactNode;
  /** Compact non-table bottom strip beneath FleetMachinesTable. */
  readonly tableFooter?: ReactNode;
}>;
/** The Machines sidebar beside Fleet: search, Overview, This machine, Your machines, Machine settings…. */
/** v1's QR renderer (components/ui/qr-code.tsx, vendored Nayuki encoder): Settings › Machines' Pair a device. */
export declare const V1QRCodeSvg: ComponentType<{ readonly value: string; readonly size?: number; readonly level?: "L" | "M" | "Q" | "H"; readonly marginSize?: number; readonly title?: string }>;
export declare const V1FleetSidebar: ComponentType<{
  readonly snapshot: import("@goat2/contracts-rs").FleetSnapshot | null;
  readonly live: boolean;
  readonly unavailable?: string | null;
  readonly selectedMachineId: string | null;
  readonly onSelectMachine: (machineId: string | null) => void;
  readonly onOpenSettings: () => void;
  readonly onOpenDevices?: (() => void) | undefined;
  readonly devicesActive?: boolean | undefined;
}>;

/** P6-U (#6E) + Wave A-3: Live Usage Dashboard over GOAT 2 W4-1 ProviderUsage + the local CLI usage ledger (the only source of token/cost totals; cards only name the GOAT threads behind CLI sessions). */
export declare const V1UsageScreen: ComponentType<{
  readonly entries: ReadonlyArray<import("@goat2/contracts-rs").ServerProviderEntry> | null;
  readonly providersRefused: string | null;
  readonly cards: Readonly<Record<string, import("@goat2/contracts-rs").ThreadCard>>;
  readonly onRefreshProviders: () => Promise<void>;
  readonly onOpenThread: (threadId: string) => void;
  readonly onOpenProviderSettings?: (instanceId?: string, machineId?: string) => void;
  readonly usageLedger?: import("@goat2/usage-model").UsageLedgerSnapshot | null;
  readonly usageLedgerUnavailable?: boolean;
  readonly onRefreshUsage?: () => Promise<void>;
  readonly now?: number;
}>;
/** Full-screen Pull Requests route (`mode: "pulls"`, `/pull-requests`) adapted from GOAT 1 PullRequestsPage. */
export declare const V1PullRequestsScreen: ComponentType<{
  readonly projects: ReadonlyArray<
    Pick<import("@goat2/contracts-rs").Project, "id" | "title" | "workspaceRoot" | "archivedAt" | "deletedAt">
  >;
  readonly projectsUnavailable: string | null;
  readonly projectsLoaded?: boolean | undefined;
  readonly onRetryProjects?: (() => void) | undefined;
  readonly externalFilters?: {
    readonly query?: string | undefined;
    readonly projectId?: string | undefined;
    readonly state?: import("@goat2/contracts-rs").PullRequestListState | undefined;
    readonly involvement?: import("@goat2/contracts-rs").PullRequestInvolvement | undefined;
    readonly draft?: "all" | "only" | "hide" | undefined;
    readonly review?: "all" | "approved" | "changes-requested" | "review-required" | "none" | undefined;
    readonly checks?: "all" | "passing" | "failing" | "pending" | undefined;
  } | undefined;
  readonly externalFiltersVersion?: number | undefined;
  readonly externalSubmitVersion?: number | undefined;
  readonly onFiltersChange?: ((filters: {
    readonly state: import("@goat2/contracts-rs").PullRequestListState;
    readonly involvement: import("@goat2/contracts-rs").PullRequestInvolvement;
    readonly query: string;
    readonly projectId: string;
    readonly draft: "all" | "only" | "hide";
    readonly review: "all" | "approved" | "changes-requested" | "review-required" | "none";
    readonly checks: "all" | "passing" | "failing" | "pending";
  }) => void) | undefined;
  readonly hideToolbarSearch?: boolean | undefined;
  readonly externalSearchInputRef?: import("react").RefObject<HTMLInputElement | null> | undefined;
  readonly issues?: {
    readonly shown: boolean;
    readonly onShownChange: (shown: boolean) => void;
    readonly filters: import("./forge/V1IssuesScreen.tsx").IssueListFilters;
    readonly onFiltersChange: (filters: import("./forge/V1IssuesScreen.tsx").IssueListFilters) => void;
  } | undefined;
}>;
/** Settings › Storage (Neon W8): v1 storage sections + mounted P5-U2 disk usage, worktree rules, and cleanup preview. */
export declare const StorageSettingsScreen: ComponentType<{
  readonly diskUsageSection?: ReactNode;
  readonly renderWorktreeSection?: (leadingRow: ReactNode) => ReactNode;
  readonly previewPanel?: ReactNode;
}>;
/** Worktree cleanup adapter for the lifted v1 notice and storage panel. */
export interface CleanupPortShape {
  readonly watch: (cb: (feed: { readonly ready: boolean; readonly report: import("./host/wire.ts").StorageCleanupReport | null }) => void) => () => void;
  readonly respond: (input: { previewId: string; response: "seen" | "confirm" }) => Promise<void>;
}
export declare function installCleanupPort(port: CleanupPortShape | null): void;
/** P5-U: feeds the snooze menu and Settings > General snooze rows from the host's settings (C5-32); returns the disconnect. */
export declare function connectSnoozeSettings(client: import("./host/client.ts").HostClient): () => void;
export declare function installStorageCleanupSettingsWrite(write: ((patch: import("./host/wire.ts").StorageCleanupSettingsPatch) => Promise<void>) | null): void;
export declare function installWorkspaceRestorePort(port: {
  status(threadId: string): Promise<import("./host/wire.ts").CommandResult>;
  restore(threadId: string, mode: import("@goat2/contracts-rs").WorkspaceRestoreMode): Promise<import("./host/wire.ts").CommandResult>;
  isOpen?: () => boolean;
  subscribeOpen?: (listener: () => void) => () => void;
} | null): void;
export declare const WorkspaceRestoreBanner: ComponentType<{ threadId: string; worktreePath: string; runKey: string }>;
export declare const V1WorktreeCleanupNotice: ComponentType;
export declare const V1WorktreeCleanupPreviewPanel: ComponentType;
export declare const V1WorktreeSettingsSection: ComponentType<{ readonly leadingRow?: ReactNode }>;

export declare function installDiskUsagePort(port: { watch: (cb: (status: import("./host/hostStatus").HostStatus | null) => void) => () => void } | null): void;
export declare const V1DiskUsageSection: ComponentType;
export declare const V1DiskPressureNotificationCoordinator: ComponentType;
export declare const V1WorktreeTableSection: ComponentType;

// P3-G / S12: Forge GitActionsControl, Thread PR chip, and Pull Requests right-panel tab openers.
export declare function useForgeCapability(client: import("./host/client.ts").HostClient | null): boolean;
export declare function installForgePort(port: import("./forge/forgePort.ts").ForgePort | null): void;
/** GOAT 1's work-row pull request chips for a bot home task row (lane goat2_pr_presentation_parity S3). */
export declare const V1BotTaskPullRequestChips: ComponentType<{
  readonly pullRequests: ReadonlyArray<{ readonly repository: string; readonly number: number; readonly state: string; readonly watching?: boolean | undefined }> | null | undefined;
  readonly compactSingleLine?: boolean | undefined;
}>;
export declare function botTaskPullRequestsSpokenLabel(
  pullRequests: ReadonlyArray<{ readonly repository: string; readonly number: number; readonly state: string; readonly watching?: boolean | undefined }> | null | undefined,
): string | null;
export interface PresentedWorkerToolCall {
  readonly label: string;
  readonly kind: "read" | "edit" | "run";
}
export declare function presentWorkerMcpToolCall(input: {
  readonly toolName: string | null | undefined;
  readonly input?: unknown;
  readonly active: boolean;
}): PresentedWorkerToolCall | null;
export declare function presentWorkerCommand(
  command: string,
  options: { readonly active: boolean; readonly failed?: boolean | undefined },
): PresentedWorkerToolCall;

// Computer Use thread status strip, status pills, Esc emergency stop notice/hook, and concise timeline receipts.
export type CuaLocale = import("./i18n/index.ts").WebLocale;
export type ComputerUseSessionStatus =
  | "agent_controlling"
  | "user_controlling"
  | "waiting_for_you"
  | "private_paused"
  | "screen_locked"
  | "permission_needed"
  | "stopped";
export type ComputerUseReceiptDecision =
  | "allowed_once"
  | "always_allowed"
  | "denied"
  | "cancelled";
export type ThreadComputerUseDockState =
  | "idle"
  | "approval"
  | "permission_needed"
  | "human_paused";
export type EmergencyStopSource = "keyboard";

export interface ThreadComputerUseStripProps {
  readonly emergencyStopped: boolean;
  readonly emergencyReason?: string | null;
  readonly stoppedAt?: number | null;
  readonly cursorPhase?: import("@goat2/contracts-rs").AgentCursorPhase | null;
  readonly cursorTargetId?: string | null;
  readonly cursorNeedsYou?: boolean;
  readonly dockState?: ThreadComputerUseDockState;
  readonly hasActiveDockDrawer?: boolean;
  readonly botName?: string | null;
  readonly onStopComputerUse: (reason?: string) => void | Promise<unknown>;
  readonly onResumeComputerUse: () => void | Promise<unknown>;
  readonly onReturnToBot?: () => void;
  readonly onResumePause?: () => void;
  readonly onOpenSettings?: () => void;
  readonly locale?: CuaLocale;
  readonly className?: string;
}

export declare const ThreadComputerUseStrip: ComponentType<ThreadComputerUseStripProps>;
export declare function hasActiveComputerUseStrip(input: {
  readonly emergencyStopped: boolean;
  readonly cursorPhase?: import("@goat2/contracts-rs").AgentCursorPhase | null;
  readonly cursorTargetId?: string | null;
  readonly cursorNeedsYou?: boolean;
  readonly dockState?: ThreadComputerUseDockState;
}): boolean;
export declare const DeviceSystemCoordinator: ComponentType;
export declare const ComputerUseEmergencyStopCoordinator: ComponentType;
/** "Remote viewer active": a phone or another machine controls a browser tab here (Pause / Cut). */
export declare const RemoteViewerIndicator: ComponentType;

/** Collapsible 7-day soft-deleted threads restore list (Settings › Archived threads). */
export interface V1SoftDeletedThreadReceipt {
  readonly receiptId: string;
  readonly threadId: string;
  readonly title?: string | null | undefined;
  readonly projectName?: string | null | undefined;
  readonly projectId?: string | null | undefined;
  readonly branch?: string | null | undefined;
  readonly deletedAt: string;
  readonly expiresAt: string;
  readonly restoredAt?: string | null | undefined;
}
export interface V1SoftDeletedThreadsShelfProps {
  readonly receipts: ReadonlyArray<V1SoftDeletedThreadReceipt>;
  readonly nowMs?: number | undefined;
  readonly defaultExpanded?: boolean | undefined;
  readonly loading?: boolean | undefined;
  readonly pendingReceiptId?: string | null | undefined;
  readonly pendingAction?: "restore" | "delete" | null | undefined;
  readonly error?: string | null | undefined;
  readonly onRetry?: (() => void) | undefined;
  readonly onDismissError?: (() => void) | undefined;
  readonly onRestore: (receiptId: string) => void;
  readonly onDeletePermanently: (receiptId: string) => void;
}
export declare const V1SoftDeletedThreadsShelf: ComponentType<V1SoftDeletedThreadsShelfProps>;
export interface ShowThreadDeletedUndoToastInput {
  readonly client: Pick<import("./host/client.ts").HostClient, "command">;
  readonly receipt: import("./host/wire.ts").ThreadDeleteReceipt;
  readonly title?: string | null | undefined;
  readonly onRestored?: ((threadId: string) => void) | undefined;
}
export declare function showThreadDeletedUndoToast(input: ShowThreadDeletedUndoToastInput): string;
export declare function notifyDeleteReceiptsChanged(): void;
export declare function subscribeDeleteReceiptsChanged(listener: () => void): () => void;

/** GOAT 1 parity Fleet Update modal trigger and dialog (`App & servers` | `Runtimes`). */
export type FleetUpdateTab = "app_and_servers" | "runtimes";
export interface ProviderUpdatesActionProps {
  readonly variant?: "button" | "sidebar" | "machines" | "settingsRow";
  readonly autoCheck?: boolean;
  readonly initialTab?: FleetUpdateTab;
  readonly defaultOpen?: boolean;
  readonly onOpenChange?: (open: boolean) => void;
  readonly className?: string;
}
export declare const ProviderUpdatesAction: ComponentType<ProviderUpdatesActionProps>;
export declare const ProviderUpdatesSidebarAction: ComponentType<ProviderUpdatesActionProps>;
/** The rail's warning when a machine's memory, disk or CPU is critical (upstream t3code #44713); renders nothing otherwise. */
export declare const RailHostPressureWarning: ComponentType<Record<string, never>>;

export type SidebarRowLayout = "auto" | "two-line" | "one-line";
export declare const DEFAULT_SIDEBAR_ROW_LAYOUT: SidebarRowLayout;
export declare function getSidebarRowLayout(): SidebarRowLayout;
export declare function setSidebarRowLayout(layout: SidebarRowLayout): void;
export declare function useSidebarRowLayout(): SidebarRowLayout;

export declare function startWorkspaceFocus(): () => void;
export declare function moveWorkspaceFocus(direction: 1 | -1, fromArea?: string): boolean;
export declare function workspaceAreaProps(name: string, order: number, label?: string): { "data-workspace-area": string; "data-workspace-order": number; "aria-label"?: string; role?: "region"; tabIndex: -1 };
export declare function toggleThreadRightPanelMaximized(threadId: string | null): boolean;
export declare function requestThreadRename(initialTitle: string): Promise<string | null>;

// PART_HOT W4 §6 W3-W6: what single GOAT 2 callers and their tests took from seam files by path.
/** The forge port the Pull Requests screens install (installForgePort). */
export type ForgePort = import("./forge/forgePort.ts").ForgePort;
/** Opens a folder as a project for the command palette, creating it when asked (palette/openPaletteProject.ts). */
export declare function openPaletteProject(
  client: Pick<import("./host/client.ts").HostClient, "command">,
  workspaceRoot: string,
  options?: { readonly createIfMissing: boolean; readonly title: string },
  machine?: import("@goat2/contracts-rs").MachineRef,
): Promise<{ readonly project: import("@goat2/contracts-rs").Project; readonly created: boolean } | { readonly error: string }>;
/** The fleet feed (subscribe_fleet) the load surfaces read; enabled=false holds no watch (hostLoad.ts). */
export declare function useFleetLoad(enabled?: boolean): { readonly snapshot: import("@goat2/contracts-rs").FleetSnapshot | null; readonly connected: boolean };
/** One machine's live load sample (the local machine for nodeId null), or null while disconnected or unknown. */
export declare function machineSample(snapshot: import("@goat2/contracts-rs").FleetSnapshot | null, connected: boolean, nodeId: string | null): import("@goat2/contracts-rs").HostSample | null;
export type SidebarUndoActionKind = "archive" | "delete" | "hide" | "unpin" | "snooze" | "settle";
export interface PushSidebarUndoInput {
  readonly id?: string;
  readonly kind: SidebarUndoActionKind;
  readonly summary: string;
  readonly onUndo: () => void | Promise<void>;
  /** Auto-dismiss timeout in milliseconds. Pass 0 to disable auto-dismiss. Defaults to 8000ms. */
  readonly ttlMs?: number;
}
/** Shows the sidebar's undo bar for an archive, delete, hide, unpin, snooze or settle; returns the entry id. */
export declare function pushSidebarUndo(input: PushSidebarUndoInput): string;
/** The inline padding of a thread's chat column outside the scrolling list (timeline/chatLanePadding.ts). */
export declare const CHAT_LANE_PADDING: { readonly boxSizing: "border-box"; readonly paddingInlineStart: string; readonly paddingInlineEnd: string };
/** "/plan" or "/default" typed alone in the composer, else null. */
export declare function parseStandaloneComposerSlashCommand(text: string): "plan" | "default" | null;
/** The project clone failure line: the reason's label, plus the detail when it says more. */
export declare function formatCloneFailureMessage(reason?: string | null, detail?: string | null): string;
export interface AgentCursorSettings {
  readonly showAgentCursor: boolean;
  readonly nameLabel: "minimal" | "always";
  readonly windowBorder: boolean;
  readonly reduceMotion: "system" | "on" | "off";
}
/** Feeds the host's settings into the agent cursor overlay preferences of that client and returns them. */
export declare function syncHostAgentCursorSettings(client: import("./host/client.ts").HostClient | null | undefined, settings: Partial<import("@goat2/contracts-rs").HostSettings> | null): AgentCursorSettings;
export declare function getHostAgentCursorSettings(client: import("./host/client.ts").HostClient): AgentCursorSettings;
/** The local (no host) agent cursor preferences. */
export declare function getAgentCursorSettings(): AgentCursorSettings;
/** Test reset of the local agent cursor preferences. */
export declare function resetAgentCursorSettingsForTests(): void;
export type CuaCopyCatalog = import("./cua/cuaCopy.ts").CuaCopyCatalog;
/** The Computer Use copy for the locale (the app's locale when omitted), re-rendering on locale change. */
export declare function useCuaCopy(locale?: CuaLocale | string | null): CuaCopyCatalog;
export interface UseEscEmergencyStopOptions {
  /** Only active while agent screen automation is controlling a surface. */
  readonly active: boolean;
  /** Called once when active-session Escape or the panic chord triggers stop. */
  readonly onEmergencyStop: (source: EmergencyStopSource) => void;
  /** Optional custom event target for tests; defaults to window. */
  readonly target?: EventTarget | null;
  /** Listen during capture phase so host-wide emergency stop runs before bubble shortcuts (e.g. stop_turn). */
  readonly capture?: boolean;
}
/** Active-session Escape and the Cmd/Ctrl+. panic chord stop Computer Use; inert while inactive. */
export declare function useEscEmergencyStop(options: UseEscEmergencyStopOptions): void;
export interface ThreadComputerUseStatusInput {
  readonly emergencyStopped: boolean;
  readonly cursor?: import("@goat2/contracts-rs").AgentCursorSnapshot | null;
  readonly cursorPhase?: import("@goat2/contracts-rs").AgentCursorPhase | null;
  readonly cursorTargetId?: string | null;
  readonly cursorNeedsYou?: boolean;
  readonly dockState?: ThreadComputerUseDockState;
}
export declare function deriveThreadComputerUseStatus(input: ThreadComputerUseStatusInput): { readonly status: ComputerUseSessionStatus | null; readonly pausedByHumanInput: boolean };
/** Browser tabs a person holds: ordered owners, local typing holds and explicit takeovers (browser/personHold.ts). */
export declare const usePersonHeldBrowserTabs: typeof import("./browser/personHold.ts").usePersonHeldBrowserTabs;
export declare function noteBrowserOwner(event: import("./host/client.ts").BrowserOwnerEvent): void;
export declare function notePersonInput(threadId: string, runtimeTabId: string, controller: string): void;
/** Test reset of the person holds. */
export declare function reloadPersonHoldsForTests(): void;
/** Machines with an update still to apply, or null before the first confirmed answer (updates/updateEverything.logic.ts). */
export declare function countFleetUpdateMachines(
  check: import("./host/fleetUpdateRpc.ts").FleetUpdateCheckResult | null,
  rowProgress: import("./updates/updateEverything.logic.ts").RowProgressMap,
): number | null;
/** v1's useNavigate for GOAT 2 components that open a v1 route; the GOAT 2 frame receives it through setV1Navigator. */
export declare function useV1Navigate(): (options: { readonly to: string }) => Promise<void>;

// The typed contract of the surfaces barrel (surfaces.ts), the lifted v1 surfaces GOAT 2 code mounts: surfaces.ts types
// its exports against these declarations (typeof Api.x) and re-exports the types, so GOAT 2 code imports both from
// surfaces.ts. Declarations only. Until Stage 3 PR-6 this file was what GOAT 2's tsconfig saw in place of the lift.
// The composer and whole-screen declarations live in surfaces.composer.types.ts and surfaces.screens.types.ts.
import type { ReactNode, ComponentType, HTMLAttributes, Ref, KeyboardEvent as ReactKeyboardEvent } from "react";
import type { El } from "./paper/parts";
import type { WebTranslationKey } from "./i18n/index.ts";
import type { ProviderPortShape } from "./providers/providerPortTypes.ts";
import type { CuaLocale } from "./surfaces.screens.types.ts";
export * from "./surfaces.composer.types.ts";
export * from "./surfaces.screens.types.ts";
export * from "./surfaces.mux.types.ts";
export declare const V1Alert: import("react").ComponentType<import("react").PropsWithChildren>;
export declare const Popover: ComponentType<{ children?: ReactNode; open?: boolean; onOpenChange?: (open: boolean) => void }>;
export declare const PopoverTrigger: ComponentType<import("react").ButtonHTMLAttributes<HTMLButtonElement>>;
export declare const PopoverPopup: ComponentType<HTMLAttributes<HTMLDivElement> & { padding?: "none" | "compact" | "default"; align?: "start" | "center" | "end" }>;
export declare const V1AlertDescription: import("react").ComponentType<import("react").PropsWithChildren>;

export declare function projectTitleNeedsUpdate(title: string, custom: boolean, next: string, edited: boolean): boolean;
export declare function projectSettingsToast(type: "error" | "warning", title: string, description?: string): void;
export declare function shortcutActionToast(type: "success" | "error" | "info", title: string, description?: string): void;
/** A remote thread's read mark that its machine could not take now (threads/remoteReadSync.ts). */
export declare function remoteReadToast(message: string): void;
export declare function forkOperation(input: { client: Pick<import("./host/client").HostClient, "command">; threadId: string; open: (id: string) => void }): Promise<boolean>;
/** Copies active thread reference markdown via threadLinkMarkdown + copyThreadReference with v1 toast feedback (W8-4). */
export declare function copyThreadReferenceMarkdown(card: import("@goat2/contracts-rs").ThreadCard): Promise<void>;
/** True when window.goat2Desktop.openInEditor is available (W8-4 editor.openFavorite shortcut). */
export declare function hasFavoriteEditorBridge(): boolean;
/** Opens a workspace folder in the user's preferred editor via shell.openInEditor (W8-4 editor.openFavorite). */
export declare function openPathInFavoriteEditor(cwd: string, projectRoot?: string): Promise<boolean>;
/** Opens an external web URL through GOAT's localApi shell helper (falling back to window.open). */
export declare function openExternalUrl(url: string): Promise<void>;

export interface V1ProviderSubagentRowProps {
  readonly provider: import("@goat2/contracts-rs").ServerProviderEntry | null;
  readonly showInstanceBadge: boolean;
  readonly modelLabel: string;
  readonly effortLabel: string | null;
  readonly status: { readonly status: "idle" | "pending" | "running" | "waiting" | "completed" | "interrupted" | "failed" | "cancelled" | "rolled_back"; readonly startedAt: string | null; readonly completedAt: string | null } | null;
  readonly onOpenParent: (() => void) | null;
  readonly actions?: ReactNode;
}
export declare const V1ProviderSubagentRow: ComponentType<V1ProviderSubagentRowProps>;
export declare const V1AgentProviderIcon: ComponentType<{ readonly provider: V1ProviderSubagentRowProps['provider']; readonly driver?: string | null }>;
export declare const V1AgentTimeLabel: ComponentType<{ readonly startedAt: number | null; readonly endedAt?: number | null; readonly live: boolean }>;

/** The [data-v1] boundary a lifted v1 surface renders inside (v1 CSS is scoped to it). */
export declare const V1Boundary: ComponentType<HTMLAttributes<HTMLDivElement>>;
/** App-root v1 overlay host (ToastProvider + AnchoredToastProvider + ConfirmDialogHost inside a sibling [data-v1]). */
export declare const V1AppRootOverlay: ComponentType<{ readonly children?: ReactNode }>;
/** Slice U1: App-root restart dialog, progress overlay, recovery banner, and post-update toast helper. */
export declare const DesktopRestartCoordinator: ComponentType<{ readonly store?: import("./desktop/desktopUpdates.ts").DesktopUpdatesStore }>;
export declare const RestartActiveWorkDialog: ComponentType<{ readonly store?: import("./desktop/desktopUpdates.ts").DesktopUpdatesStore }>;
export declare const RestartProgressOverlay: ComponentType<{ readonly store?: import("./desktop/desktopUpdates.ts").DesktopUpdatesStore; readonly nowMs?: () => number }>;
export declare const UpdateReadyBanner: ComponentType<{ readonly store?: import("./desktop/desktopUpdates.ts").DesktopUpdatesStore; readonly nowMs?: () => number }>;
export declare const UpdateRecoveryBanner: ComponentType<{ readonly store?: import("./desktop/desktopUpdates.ts").DesktopUpdatesStore; readonly nowMs?: () => number }>;
export declare function showUpdateAppliedToast(applied: import("./env.d.ts").AppliedDesktopUpdateInfo, onWhatsChanged?: () => void): void;
/** Asks through the mounted themed ConfirmDialogHost, falling back to window.confirm when none is mounted. */
export declare function confirmDialog(message: string, options?: { readonly variant?: "default" | "destructive"; readonly initialFocus?: "cancel" | "confirm" }): Promise<boolean>;
/** True while a themed confirm dialog is open, closing, or queued. */
export declare function isConfirmDialogActive(): boolean;
/** Reactive client setting for composer follow-up behavior while a turn is running ("queue" | "steer"). */
export declare function useFollowUpBehavior(): "queue" | "steer";
/** Reads live thread confirmation preferences from local client settings. */
export declare function getThreadConfirmations(): {
  readonly confirmThreadUnpin: boolean;
  readonly confirmThreadArchive: boolean;
  readonly confirmThreadDelete: boolean;
};
/** ?v1fixture: CSS scoping and portal-root check (e2e/v1fixture.spec.ts), loaded on demand (outside the entry chunk). */
export declare function loadV1Fixture(): Promise<ComponentType>;
/** Prepares the thread list's v1 shells for these cards ahead of its next draw (a hidden window does not render). */
export declare function prepareThreadShells(cards: Readonly<Record<string, import("@goat2/contracts-rs").ThreadCard>>, all?: Readonly<Record<string, import("@goat2/contracts-rs").ThreadCard>>, localNodeId?: string | null): void;
/** Optional identity block shown at the top of the compact rail account popover. */
export interface RailAccountIdentity {
  readonly name: string;
  readonly subtitle?: string | undefined;
}
/** The rail's bottom-left account avatar with its compact popover: identity header, Settings, Keyboard shortcuts, Theme picker, and clickable build line (About). */
export declare const RailAccountMenu: ComponentType<{
  readonly active: boolean;
  readonly build: string | null;
  readonly settingsPath?: string | undefined;
  readonly identity?: RailAccountIdentity | null | undefined;
  readonly platform?: string | undefined;
  readonly onOpen: (path: string) => void;
  /** Opens the machine list (rail Machines / Fleet); the menu shows "Machines" only when set. */
  readonly onOpenMachines?: (() => void) | undefined;
  /** Opens the built-in Help & Capabilities dialog; shown only when set. */
  readonly onOpenHelp?: (() => void) | undefined;
  /** Opens the in-app Report a Problem modal; shown only when set. */
  readonly onOpenReportProblem?: (() => void) | undefined;
}>;
export declare const RailDestinationTooltip: ComponentType<{
  readonly label: ReactNode;
  /** The destination's Cmd+Option+N slot (Ctrl+Alt+N off macOS); marks the trigger with data-rail-slot. */
  readonly slot?: { readonly index: number; readonly name: string; readonly shortcut: string | null } | undefined;
  readonly children: (props: El & { ref?: Ref<any>; "data-rail-hover-target"?: string }) => ReactNode;
}>;
/** Gap G11: the open thread's header breadcrumb (v1 ChatHeader.tsx:330-372, :421): the project middle-truncates within
 * half the row, the title takes the rest and ellipsizes before the window controls. */
export declare const ThreadHeaderBreadcrumb: ComponentType<{ project: string; title: string; parent?: { threadId: string; title: string } | null; launchedBy?: { readonly threadId: string; readonly title?: string | null; readonly threadTitle?: string | null } | null; onOpenThread?: (id: string) => void }>;
/** Thread-mode title bar controls from v1 (sidebar toggle, back, forward, right-aligned GOAT logo SVG; seam goat2/ThreadSidebarTopBar.tsx). */
export declare const ThreadTitlebarControls: ComponentType<{
  readonly sidebarOpen: boolean;
  readonly onToggleSidebar: () => void;
  readonly onOpenGoat: () => void;
  /** Open sidebar: the row's width (to the sidebar's right edge). */
  readonly width?: number | undefined;
  /** Retained for caller compatibility; topbar brand renders logo SVG only. */
  readonly wordmark?: boolean | undefined;
  /** Fill available horizontal width inside a flex container (shared TopBar). */
  readonly fill?: boolean | undefined;
  /** Disable the sidebar toggle on screens that have no sidebar (Inbox, Usage). */
  readonly sidebarToggleDisabled?: boolean | undefined;
}>;
/** Thread sidebar Activity vs Projects view toggle (1:1 with GOAT 1 SidebarViewToggles.tsx). */
export declare function useSidebarActivityToggle(): {
  readonly supported: boolean;
  readonly activityActive: boolean;
  readonly toggleActivity: () => Promise<void>;
};
/** Resolved shortcut label for sidebar.toggleActivity (e.g. ⌥⌘U), or null when unbound. */
export declare function useSidebarActivityShortcutLabel(): string | null;
/** Live chords of the far-left rail's nine slots (rail.jump.1..9: ⌥⌘1..9 / Ctrl+Alt+1..9 by default), null when unbound. */
export declare function useRailJumpShortcutLabels(): ReadonlyArray<string | null>;
/** The thread sidebar's list from v1 (structure/72): Pinned, Priority, the Threads fold, launch groups; v1 two-line rows. */
export declare const ThreadSidebarList: ComponentType<{
  readonly cards: Readonly<Record<string, import("@goat2/contracts-rs").ThreadCard>>;
  readonly activeThreadId: string | null;
  readonly openJobId?: string | null;
  readonly onOpenJob?: (jobId: string) => void;
  readonly foldOpen: boolean;
  readonly snoozedOpen: boolean;
  readonly onSnoozedOpenChange: (open: boolean) => void;
  readonly onFoldOpenChange: (open: boolean) => void;
  readonly onOpenThread: (threadId: string) => void;
  readonly onPin: (threadId: string, orderKey: string | null) => void;
  readonly onUnpin: (threadId: string) => void;
  /** A pinned row's new order key (host reorder_pinned_thread); false when the host refused it. */
  readonly onReorderPinned: (threadId: string, orderKey: string) => Promise<boolean>;
  readonly onRename: (threadId: string, title: string) => void;
  /** The row menu's thread actions (host settle_thread, unsettle_thread, snooze_thread, unsnooze_thread,
   * set_auto_settle, archive_thread). */
  readonly onSettle: (threadId: string) => void;
  readonly onUnsettle: (threadId: string) => void;
  readonly onSnooze: (threadId: string, snoozedUntil: string) => void;
  readonly onUnsnooze: (threadId: string) => void;
  readonly onSetAutoSettle: (threadId: string, enabled: boolean) => void;
  readonly onArchive: (threadId: string) => void;
  /** The row menu's Regenerate title (host regenerate_thread_title). */
  readonly onRegenerateTitle: (threadId: string) => void;
  /** The row menu's Delete (asks first, then host delete_thread). */
  readonly onDelete: (threadId: string) => void;
  /** The row menu's Project settings: opens Settings › Projects with this project selected (null for ungrouped). */
  readonly onOpenProjectSettings?: (projectId: string | null) => void;
  /** Projects view "+" action: opens the new-thread composer targeted at a project. */
  readonly onNewThreadInProject?: (projectId: string | null, logicalProjectKey: string) => void;
  /** Projects view empty/footer "Add project" action. */
  readonly onAddProject?: () => void;
  /** A menu action that failed on this screen (copy without a clipboard). */
  readonly onError: (message: string) => void;
  /** Marks threads read in one update; answers with those that could not be marked (their rows return to Priority). */
  readonly onMarkThreadsRead: (threadIds: readonly string[]) => Promise<ReadonlySet<string>>;
  readonly providers: ReadonlyArray<import("./sidebar/ThreadSidebarVirtualList.tsx").Goat2SidebarProvider> | null;
  /** The host's projects (subscribe_projects) for the header's project scope; empty until the host serves them. */
  readonly projects?: ReadonlyArray<import("@goat2/contracts-rs").Project>;
  /** Sidebar view mode: Activity (Priority/Pinned/Snoozed/Threads) or Projects (grouped by project folder). */
  readonly sidebarView?: "activity" | "projects" | undefined;
}>;
/** The new thread's hero: v1's draft hero (DraftHeroHeadline) with its project picker (owner new-thread brief part 1). */
export declare const NewThreadHero: ComponentType;
export interface PaletteBotEntry {
  readonly botId: string;
  readonly name: string;
  readonly purpose: string;
  readonly role: string;
  readonly threadId: string | null;
}
export type HostThreadSearcher = (
  request: {
    readonly query: string;
    readonly projectId?: string;
    readonly includeArchived?: boolean;
    readonly limit?: number;
    readonly offset?: number;
  },
  signal?: AbortSignal,
) => Promise<{
  readonly matches: ReadonlyArray<{
    readonly threadId: string;
    readonly projectId?: string | null;
    readonly title: string;
    readonly status?: string;
    readonly updatedAt: string;
    readonly archived?: boolean;
    readonly source: string;
    readonly snippet?: string;
    readonly messageId?: string | null;
    readonly messageCreatedAt?: string | null;
  }>;
  readonly hasMore?: boolean;
  readonly indexComplete?: boolean;
  readonly indexProgress?: { readonly indexed: number; readonly total: number } | null;
}>;
export declare function resolveHostThreadSearcher(client: unknown): HostThreadSearcher | null;
/** G20: Single app-root mount of GOAT 1's verbatim lifted CommandPalette (@916b5ccc1b2). */
export declare const V1CommandPalette: ComponentType<{
  readonly cloneProject?: import("./palette/palettePort").PaletteHostPort["cloneProject"];
  readonly cancelProjectClone?: import("./palette/palettePort").PaletteHostPort["cancelProjectClone"];
  readonly browse: (partialPath: string, cwd?: string, machine?: import("@goat2/contracts-rs").MachineRef) => Promise<import("@goat2/contracts-rs").DirectoryBrowse | { readonly error: { readonly code?: string; readonly reason?: string; readonly message: string } }>;
  readonly openProjectFolder: (workspaceRoot: string, options?: { readonly createIfMissing: boolean; readonly title: string }, machine?: import("@goat2/contracts-rs").MachineRef) => Promise<{ readonly project: import("@goat2/contracts-rs").Project; readonly created: boolean } | { readonly error: string }>;
  readonly cards: () => Readonly<Record<string, import("@goat2/contracts-rs").ThreadCard>>;
  readonly openThread: (threadId: string) => void;
  readonly openNewThread: (intent?: import("./newThreadDraft.ts").NewThreadIntent) => void;
  readonly openBot: (botId: string) => void;
  readonly stepBot?: (direction: 1 | -1) => void;
  readonly projectsUnavailable: () => string | null;
  readonly searcher: HostThreadSearcher | null;
  readonly connected: boolean;
  readonly bots: ReadonlyArray<PaletteBotEntry>;
  readonly cwd?: string | null;
  readonly activeThreadId?: string | null;
  readonly onToggleRightPanel?: () => void;
  /** New chat is the screen behind the palette: Add project works on its Run on machine (lane RP). */
  readonly isNewChatOpen?: () => boolean;
}>;
export declare function appendArtifactRevisionDraft(threadId: string | null, text: string): void;
export declare const V1ProjectCloneToastCoordinator: ComponentType;
export declare function setHostProjectClones(clones: ReadonlyArray<import("@goat2/contracts-rs").ProjectCloneSnapshot>): void;
export declare function projectCloneProgressSummary(clone: Pick<import("@goat2/contracts-rs").ProjectCloneSnapshot, "stage" | "percent" | "detail" | "stalled">): string;
/** The new thread's v1 BranchToolbar under the composer (workspace mode, ref; owner new-thread brief part 1 slice 2). */
export declare const NewThreadToolbar: ComponentType<{ readonly trailing?: ReactNode; readonly supportsAdditionalFolders?: boolean }>;
/** The new thread's v1 chat canvas with the floating thread details card (workspace, Open in, scripts, Select ref). */
export declare const NewThreadCanvas: ComponentType<{ readonly children: ReactNode }>;
/** The header's thread panel control for the new thread's details card (v1 PanelLayoutControls, thread panel only). */
export declare const NewThreadDetailsToggle: ComponentType;
export declare const V1StartedThreadDetailsProvider: ComponentType<{ readonly children: ReactNode }>;
export declare const V1StartedThreadCanvas: ComponentType<{ threadId: string; card: import("@goat2/contracts-rs").ThreadCard | null; cards: Readonly<Record<string, import("@goat2/contracts-rs").ThreadCard>>; agents?: ReactNode; stamp?: ReactNode; readonly children: ReactNode }>;
export declare const V1ThreadDetailsPopover: ComponentType<{ threadId: string; card?: import("@goat2/contracts-rs").ThreadCard; cards?: Readonly<Record<string, import("@goat2/contracts-rs").ThreadCard>>; agents?: ReactNode }>;
/** After a started thread: the next new thread starts on the project checkout (v1 drops the draft after a send). */
export interface PersistedModelSelection {
  readonly instanceId: string;
  readonly model: string;
  readonly options?: Array<{ id: string; value: string | boolean }> | null;
}
export declare function writePersistedLastUsedModel(selection: PersistedModelSelection | null): void;
export declare function useLastUsedModelSelection(): PersistedModelSelection | null;
export declare function firstHealthyProviderSelection(
  entries: ReadonlyArray<import("@goat2/contracts-rs").ServerProviderEntry> | null | undefined,
  view?: import("./providers/accounts.ts").AccountView,
  remembered?: string | null,
): PersistedModelSelection | null;
export declare function resetNewThreadWorkspace(): void;
export declare function targetNewThreadMachine(machine: import("@goat2/contracts-rs").MachineRef | null): void;
/** The chosen remote machine's catalog (S1b picker; tests stand in for the peer options RPC). */
export declare function setRemoteNewThreadOptions(machine: import("@goat2/contracts-rs").MachineRef, projects: import("@goat2/contracts-rs").Project[], providers: import("@goat2/contracts-rs").ServerProviderEntry[], worktreeProjectIds: string[], addProject?: boolean): void;
/** Thread mode publishes the host's projects for v1's project lists (the hero's picker). */
export declare function usePublishHostProjects(projects: ReadonlyArray<import("@goat2/contracts-rs").Project>, unavailable?: string | null): void;
/** The new thread's start: the chosen project's folder (undefined without a project), its title and its default model. */
export declare function useNewThreadTarget(): {
  readonly blocked: boolean;
  readonly generation: number;
  readonly machine: import("@goat2/contracts-rs").MachineRef | null; readonly selectionMachineKey: string; readonly providers: import("@goat2/contracts-rs").ServerProviderEntry[] | null;
  readonly cwd: string | undefined;
  readonly additionalWorkspaceRoots: ReadonlyArray<string>;
  /** start_thread's projectId (C5-22): the chosen host project; undefined for "No project". */
  readonly projectId: string | undefined;
  readonly projectTitle: string;
  readonly modelSelection: { readonly instanceId: string; readonly model: string; readonly options?: ReadonlyArray<{ readonly id: string; readonly value: string | boolean }> } | null;
  /** The project and its default model by value: changes only when either really changes. */
  readonly modelKey: string;
  /** start_thread's workspaceStrategy for the toolbar's choice (undefined: the host default). */
  readonly workspaceStrategy: import("@goat2/contracts-rs").WorkspaceStrategy | undefined;
};
/** The thread sidebar's top row from v1 (SidebarThreadHeader + SidebarProjectScope): search, project filter, new thread.
 * Its search text and project scope are shared with ThreadSidebarList, which lists the results and applies the scope. */
export declare const ThreadSidebarHeader: ComponentType<{
  readonly projects: ReadonlyArray<import("@goat2/contracts-rs").Project>;
  /** The host's refusal of subscribe_projects; the project filter then shows disabled with it. */
  readonly projectsUnavailable?: string | null;
  readonly onNewThread: () => void;
  readonly onOpenThread: (threadId: string) => void;
  /** Row 2's slot beside + New chat: the [>_] quick terminal (MUX-2). */
  readonly quickTerminal?: ReactNode;
}>;
/** The organize (Sort/Filter) trigger's activity state for the Priority (N) header (MUX-2). */
export declare const SidebarOrganizeProvider: ComponentType<{
  readonly activityActive?: boolean | undefined;
  readonly onToggleActivity?: (() => void) | undefined;
  readonly activityShortcutLabel?: string | null | undefined;
  readonly children: ReactNode;
}>;
/** Persisted, clamped second-sidebar width shared across Threads, Bots, and Settings (G23 Item B). Render `probe` inside a V1Boundary in Thread mode. */
export declare function useThreadSidebarWidth(input: {
  readonly insetLeft: number;
  readonly railWidth: number;
  readonly bellCount?: number | undefined;
  readonly minWidth?: number;
}): {
  readonly width: number;
  readonly minWidth: number;
  readonly maxWidth: number;
  readonly setWidth: (next: number) => void;
  readonly resetWidth: () => void;
  readonly collapsedInset: number;
  readonly probe: ReactNode;
};

/** Vertical resize handle powered by lifted v1 useResizeDrag (G23 Item B). */
export declare const SidebarResizeHandle: ComponentType<{
  readonly width: number;
  readonly minWidth: number;
  readonly maxWidth: number;
  readonly onCommitWidth: (width: number) => void;
  readonly onReset: () => void;
  readonly cssVarTarget?: HTMLElement | null;
}>;

/** Left-rail destination IDs (lifted v1 destinationRail.logic.ts via sidebar/railPrefs.ts, G23 Item D). */
export type Goat2RailDestinationId = "decisions" | "usage" | "pullRequests" | "memory" | "scheduled" | "fleet" | "artifacts" | "media" | "terminals";
export interface Goat2RailPrefs {
  readonly order: string[];
  readonly shown: string[];
  readonly hidden: string[];
}
export interface ResolvedGoat2RailDestination {
  readonly id: Goat2RailDestinationId;
  readonly shown: boolean;
}
export interface Goat2RailContextOverrides {
  readonly pullRequestsSupported?: boolean | undefined;
  readonly memoryAvailable?: boolean | undefined;
  /** GOAT Artifacts P1-D: host_status.artifacts; Artifacts is on the rail only while it is true. */
  readonly artifactsAvailable?: boolean | undefined;
}
export declare function resolveGoat2RailDestinations(prefs?: Goat2RailPrefs, context?: Goat2RailContextOverrides): ResolvedGoat2RailDestination[];
export declare function isGoat2RailCustomized(prefs?: Goat2RailPrefs, context?: Goat2RailContextOverrides): boolean;

/** Unified left-rail `•••` popover: hidden destination quick-jump, bots pin/unpin, and rail customization (G23 Item D). */
export interface RailMoreBotEntry {
  readonly botId: string;
  readonly name: string;
  readonly line: string;
  readonly role: string;
  readonly face: ReactNode;
}
export interface RailMoreDestinationEntry {
  readonly id: Goat2RailDestinationId;
  readonly label: string;
  readonly shown: boolean;
  readonly live: boolean;
  readonly badgeCount?: number;
  readonly icon: ReactNode;
  readonly onOpen: () => void;
}
export declare const RailMorePopover: ComponentType<{
  readonly bots: ReadonlyArray<RailMoreBotEntry>;
  readonly railBots: ReadonlyArray<string>;
  readonly onPinBot: (botId: string) => void;
  readonly onUnpinBot: (botId: string) => void;
  readonly destinations: ReadonlyArray<RailMoreDestinationEntry>;
  readonly onToggleDestination: (id: Goat2RailDestinationId, shown: boolean) => void;
  readonly onMoveDestination: (id: Goat2RailDestinationId, delta: -1 | 1) => void;
  readonly onResetDestinations: () => void;
  readonly isCustomized: boolean;
  readonly anchorRef?: { readonly current: HTMLElement | null } | undefined;
  readonly onClose: () => void;
}>;
// The provider port types live on the GOAT 2 side (providers/providerPortTypes.ts, PART_HOT W4 §6 W3): GOAT 2's
// providers code, which seam files import, types against them without importing the lifted screens.
export type { ProviderPortEntry, ProviderPortMethod, ProviderPortShape, ProviderPortStream } from "./providers/providerPortTypes.ts";

/** Installs (or with null removes) the port the lifted provider screens read through. */
export declare const installProviderPort: (port: ProviderPortShape | null) => void;

/** Settings > Appearance (Wave 6-W3, Part 6): reactive theme mode, contrast, diff colors, typography, and motion. */
export declare const AppearanceSettingsScreen: ComponentType;

/** Settings > Developer (#6D): live client & host diagnostics backed by GOAT 2 host selectors, build info, and provider probes. */
export interface DeveloperDiagnosticsData {
  readonly transportState: "open" | "connecting" | "closed";
  readonly demoMode: boolean;
  readonly desktop: boolean;
  readonly everConnected: boolean;
  readonly disconnectCount: number;
  readonly outboxLength: number;
  readonly fromCache: boolean;
  readonly cardsCaughtUp: boolean;
  readonly build: {
    readonly commit: string;
    readonly branch: string;
    readonly builtAt: string;
    readonly dirty?: boolean | undefined;
  } | null;
  readonly store: {
    readonly threads: number;
    readonly activeRunningThreads: number;
    readonly needsYouThreads: number;
    readonly queuedThreads: number;
    readonly failedThreads: number;
    readonly bots: number;
    readonly projects: number;
    readonly projectsAvailable: boolean;
  };
  readonly providers: ReadonlyArray<{
    readonly driver: string;
    readonly enabled: boolean;
    readonly installed: boolean;
    readonly probeStatus: "ready" | "warning" | "error" | "disabled";
    readonly authStatus: "authenticated" | "unauthenticated" | "unknown" | (string & {});
  }> | null;
  readonly providersUnavailable: boolean;
  /** This machine's Pen, on screen only (its detail can name file paths, so the copied snapshot leaves it out). */
  readonly pen?: { readonly program: string; readonly noteKey: WebTranslationKey | null; readonly detail: string | null } | null | undefined;
  readonly sessionUptimeMs?: number | undefined;
  readonly capturedAt?: string | undefined;
}
export interface DeveloperSettingsScreenProps {
  readonly data: DeveloperDiagnosticsData;
  readonly onSnapshotCopied?: (json: string) => void;
}
export declare const DeveloperSettingsScreen: ComponentType<DeveloperSettingsScreenProps>;

/** Settings > Shortcuts (W6-W4): Verbatim GOAT 1 KeybindingsSettingsPanel backed by local custom overrides. */
export declare const ShortcutsSettingsScreen: ComponentType;
export declare const KeyboardShortcutsDialog: ComponentType<{
  readonly open: boolean;
  readonly onOpenChange?: ((open: boolean) => void) | undefined;
  readonly onOpenSettings: () => void;
  readonly platform?: string | undefined;
}>;
export declare function openShortcutsHelp(): void;
export declare function closeShortcutsHelp(): void;
export declare function toggleShortcutsHelp(): void;
export declare function useShortcutsHelpOpen(): boolean;
/** Resolves a keyboard event against the live merged keybindings (defaults + local custom overrides). */
export declare function resolveKeybindingCommand(
  event: {
    readonly key: string;
    readonly code?: string | undefined;
    readonly metaKey: boolean;
    readonly ctrlKey: boolean;
    readonly altKey: boolean;
    readonly shiftKey: boolean;
    readonly repeat?: boolean | undefined;
    readonly target?: EventTarget | null | undefined;
    /** AltGr off macOS: a character typed with AltGr (Ctrl+Alt on Windows) never matches a Ctrl+Alt binding. */
    readonly getModifierState?: ((key: "AltGraph") => boolean) | undefined;
  },
  context: {
    readonly platform: string;
    readonly terminalFocus: boolean;
    readonly editableFocus?: boolean | undefined;
    readonly modelPickerOpen?: boolean | undefined;
  },
): string | null;
/** True when a command's resolved bindings match its built-in defaults (used for Cmd+\ rightPanel.toggle fallback). */
export declare function isDefaultKeybindingCommand(command: string): boolean;
/** Commands of the live keybindings without Cmd/Ctrl/Alt on this event's key (when clauses not evaluated); no DOM reads,
 * cached until the keybindings change. The window keydown path uses it to skip plain typing (Perf-R4). */
export declare function unmodifiedKeybindingCommands(event: {
  readonly key: string;
  readonly code?: string | undefined;
  readonly metaKey: boolean;
  readonly ctrlKey: boolean;
  readonly altKey: boolean;
  readonly shiftKey: boolean;
}): ReadonlyArray<string>;

/** Reactive theme mode & appearance store (Wave 6-W3 / Wave 6-W2 Command Palette theme switching). */
export type ThemeMode = "system" | "light" | "dark";
export type ResolvedAppearance = "light" | "dark";

/** GOAT 2 view of v1's commandPaletteBus (preserves P5-U AddProjectPalette `open: "add-project"`). */
export interface CommandPaletteBusDetail {
  readonly open?: "add-project" | "new-thread-in";
  readonly query?: string;
}
export declare function openCommandPalette(detail?: CommandPaletteBusDetail): void;

/** Bootstraps the reactive theme store and live appearance CSS variables on document.documentElement. */
export declare function initializeAppearance(): void;
/** P4-C: fetch the deferred surfaces (Settings screens, Fleet, Inbox, the thread right panel) once the page is idle. */
export declare function preloadDeferredSurfaces(): void;
/** P4-C: resolves once every deferred surface renders without suspending (tests that render them synchronously). */
export declare function loadDeferredSurfaces(): Promise<void>;
/** Connects appearance palette and mode state to a live HostClient (with localStorage cache fallback). */
export declare function connectAppearanceHost(client: import("./host/client.ts").HostClient): () => void;
/** Mounts the protected appearance review and safe mode bar (closed shadow root under <html>). */
export declare function mountAppearanceGuard(): () => void;
/** P6-K: Settings > Shortcuts saves to the host's keybindings file while host_status.keybindings is on. */
export declare function connectKeybindingsHost(client: import("./host/client.ts").HostClient): () => void;

/** GOAT 1's i18n provider (v1 I18nProvider + startI18n): the UI language follows Settings > General > Language.
 * Mounted once at the app root; every V1Boundary also carries it. */
export declare const V1I18n: ComponentType<{ readonly children: ReactNode }>;
export declare const V1TooltipProvider: ComponentType<{
  readonly children?: ReactNode;
  readonly delay?: number;
  readonly closeDelay?: number;
  readonly timeout?: number;
}>;

/** Subset of live client-local settings read/written by Settings > General modular sections. */
export interface GeneralClientSettings {
  readonly projectsSidebarEnabled?: boolean;
  readonly mathRenderingEnabled: boolean;
  readonly screenReaderAnnouncements: "status" | "messages" | "everything";
  readonly panelAnimationDurationMs: number;
  readonly diffLayout: "stacked" | "split";
  readonly diffFilesCollapsed: boolean;
  readonly diffIgnoreWhitespace: boolean;
  readonly sidebarProjectGroupingMode: "repository" | "repository_path" | "separate";
  readonly sidebarProjectSortOrder: "updated_at" | "created_at" | "manual";
  readonly sidebarThreadSortOrder: "updated_at" | "created_at";
  readonly browserLinkTarget: "system" | "app";
  readonly browserSearchEngine: "duckduckgo" | "google" | "bing" | "brave" | "kagi" | "ecosia" | "custom";
  readonly browserCustomSearchUrl: string;
  readonly browserDefaultZoomFactor: number;
  readonly browserDefaultAppearance: "system" | "light" | "dark";
  readonly browserRecordingFrameRate: 30 | 60;
  readonly browserRecordingShowKeyPresses: boolean;
  readonly browserRecordingShowMousePresses: boolean;
}

export declare const DEFAULT_GENERAL_CLIENT_SETTINGS: GeneralClientSettings & { readonly projectsSidebarEnabled: boolean };
export declare function useGeneralClientSettings(): GeneralClientSettings & { readonly projectsSidebarEnabled: boolean };
export declare function updateGeneralClientSettings(patch: Partial<GeneralClientSettings>): Promise<boolean>;
export declare function useV1DiffHideTestFiles(): readonly [boolean, (next: boolean) => void];
export declare function isValidBrowserSearchUrlTemplate(template: string): boolean;
export declare function scrollToSettingsTarget(targetId: string, options?: { readonly highlight?: boolean }): boolean;

/** Lifted v1 settings layout & form primitives for GOAT 2 settings sections inside V1Boundary. */
export declare const V1SettingsSection: ComponentType<{
  readonly id?: string;
  readonly title: string;
  readonly className?: string;
  readonly children: ReactNode;
}>;
export declare const V1SettingsRow: ComponentType<{
  readonly id?: string;
  readonly title: ReactNode;
  readonly description?: ReactNode;
  readonly status?: ReactNode;
  readonly resetAction?: ReactNode;
  readonly control?: ReactNode;
  readonly className?: string;
  readonly children?: ReactNode;
}>;
export declare const V1SettingResetButton: ComponentType<{
  readonly label: string;
  readonly tooltip?: string;
  readonly disabled?: boolean;
  readonly onClick: () => void;
}>;
export declare const V1SettingsSwitch: ComponentType<{
  readonly checked: boolean;
  readonly disabled?: boolean;
  readonly ariaLabel: string;
  readonly onCheckedChange: (checked: boolean) => void;
}>;
export declare const V1SettingsSelect: ComponentType<{
  readonly value: string;
  readonly options: ReadonlyArray<{ readonly value: string; readonly label: string }>;
  readonly ariaLabel: string;
  readonly disabled?: boolean;
  readonly className?: string;
  readonly onValueChange: (value: string) => void;
}>;
export declare const V1SettingsInput: ComponentType<{
  readonly value: string;
  readonly placeholder?: string;
  readonly ariaLabel: string;
  readonly disabled?: boolean;
  readonly className?: string;
  readonly onChange: (value: string) => void;
  readonly onBlur?: (value: string) => void;
  readonly onKeyDown?: (event: ReactKeyboardEvent<HTMLInputElement>) => void;
}>;
export declare const V1SettingsButton: ComponentType<{
  readonly variant?: "outline" | "ghost-muted";
  readonly size?: "sm" | "compact";
  readonly disabled?: boolean;
  readonly ariaLabel?: string;
  readonly className?: string;
  readonly onClick: () => void;
  readonly children: ReactNode;
}>;

/** Settings > General: host general settings, client display/composer/snooze preferences, and unified ModelChip text-generation picker. */
export declare const GeneralSettingsScreen: ComponentType<{
  readonly renderModelPicker?: (props: {
    readonly selection: {
      readonly instanceId: string;
      readonly model: string;
      readonly options?: ReadonlyArray<{ readonly id: string; readonly value: string | boolean }> | null;
    };
    readonly disabled: boolean;
    readonly onChange: (next: {
      readonly instanceId: string;
      readonly model: string;
      readonly options?: ReadonlyArray<{ readonly id: string; readonly value: string | boolean }> | null;
    }) => void;
  }) => ReactNode;
  readonly topSlot?: ReactNode;
  readonly afterGeneralSlot?: ReactNode;
  readonly confirmationsExtraRows?: ReactNode;
  readonly afterConfirmationsSlot?: ReactNode;
}>;

/** Settings > Skills & MCP (W4-3): AgentToolsSettings, external McpServersSettings, and GlobalSkillsSettings. */
export declare const SkillsMcpSettingsScreen: ComponentType<{
  readonly onOpenChannel?: ((platform: string) => void) | undefined;
}>;

/** Which machine Settings › Devices edits: the connected host, or a notice for a machine it cannot reach yet. */
export type V1DeviceSettingsTarget =
  | { readonly kind: "local" }
  | {
      readonly kind: "remote";
      readonly label: string;
      /** That machine, when the home host can run Settings > Devices there (host_status remoteDevices). */
      readonly machine?: import("@goat2/contracts-rs").MachineRef | null;
    }
  | { readonly kind: "loading" }
  | { readonly kind: "unavailable"; readonly message: string };
/** Settings > Devices: GOAT 1's Integrations › Devices section (device support, agent device access, project overrides). */
export declare const DeviceSettingsScreen: ComponentType<{
  readonly target: V1DeviceSettingsTarget;
  /** Project titles by id, for the project override rows. */
  readonly projectTitles: Readonly<Record<string, string>>;
  /** Optional content rendered below the device sections inside the same 720px SettingsPageContainer. */
  readonly afterDevicesSlot?: ReactNode;
}>;

/** Where the GOAT 2 frame is, for v1 code that reads its router location (settings paths, ?instanceId=). */
export interface V1Location { readonly pathname: string; readonly hash?: string; readonly search?: Readonly<Record<string, unknown>> }
export declare const setV1Location: (location: V1Location) => void;
/** How v1 code moves: the GOAT 2 frame receives the resolved target (v1 useNavigate / Link). */
export declare const setV1Navigator: (navigate: (to: Required<V1Location> & { readonly hashOnly?: boolean }) => void) => void;

/**
 * A GOAT 2 thread drawn by v1's own MessagesTimeline (lane F, wp7): the thread's log lines and streaming text become v1
 * projected turn items; every row, markdown included, is v1's.
 */
export declare const V1ThreadTerminal: ComponentType<{ threadId: string | null; cwd: string | null; composerArea?: HTMLElement | null }>;
/**
 * v1's ProjectScriptsControl for the thread's project (P3-T project scripts): Run <script> with the script menu, or
 * "Add project script" without scripts; a run opens a new drawer terminal and types the command into it. Draws nothing
 * for a thread outside a project. displayMode "panel" is v1's ≡ details row (P3-W), "toolbar" v1's header actions.
 */
/** The header's "Toggle terminal drawer" (v1 PanelLayoutControls, P3-T): the thread's drawer open state in v1's
 * terminalUiStateStore, the same one the mod+j binding toggles, and v1's shortcut label. Unavailable without a workspace. */
export declare function useThreadTerminalDrawer(threadId: string | null, cwd: string | null): {
  readonly open: boolean;
  readonly available: boolean;
  readonly shortcutLabel: string | null;
  readonly toggle: () => void;
};

/**
 * One side chat tab (P3-T, PRD part3/side-chat.md; v1 components/sideChat/SideChatSurface.tsx without its header): the
 * side chat threadId, the "/side" question asked once it exists, and before the first message one line ("Ask on the
 * side. The main thread keeps going.") with the main thread's status. renderThread draws the side thread (GOAT 2's thread
 * column) with empty in its timeline area until the first message.
 */
export declare const V1SideChatSurface: ComponentType<{
  readonly parent: import("@goat2/contracts-rs").ThreadCard;
  readonly threadId: string;
  readonly cards: Readonly<Record<string, import("@goat2/contracts-rs").ThreadCard>>;
  readonly renderThread: (threadId: string, empty: ReactNode) => ReactNode;
}>;
/** "Close side chat?" with "Don't ask again", shown when a closed side chat tab had a conversation. */
export declare const V1SideChatCloseConfirm: ComponentType<Record<string, never>>;
/** v1 ChatHeader's side chat toggle (MessagesSquare icon, "Toggle side chat"). */
export declare const V1SideChatToggle: ComponentType<{ readonly pressed: boolean; readonly onToggle: () => void; readonly shortcutLabel?: string | null }>;
/** Side chat entry points (seam/goat2/sideChat/sideChatPort.ts) on P3-W's right panel tabs. */
export declare const sideChat: {
  /** "/side" or "/side <question>" (v1 parseSideChatCommand), else null. */
  readonly sideChatCommand: (text: string) => { readonly prompt: string } | null;
  /** v1 composerSideChatIsLocal: "/side ..." in a thread that offers a side chat keeps Send instead of Stop while a turn runs. */
  readonly composerTextIsLocal: (prompt: string, sideChatAvailable: boolean) => boolean;
  /** Whether the thread's right panel shows one of its side chats. */
  readonly useSideChatOpen: (threadId: string | null) => boolean;
  /** The main thread's side chats: keeps one tab per live side chat and binds the actions to the host client. */
  readonly useSideChats: (parentId: string | null, cards: Readonly<Record<string, import("@goat2/contracts-rs").ThreadCard>>) => {
    /** A refused start or close, until dismissed. */
    readonly notice: string | null;
    readonly dismissNotice: () => void;
    /** Starts the next "Side N" in a new tab (prompt asked there with optional contextRecords, focus on its composer); false while one is starting. */
    readonly newSideChat: (options?: {
      readonly prompt?: string;
      readonly contextRecords?: ReadonlyArray<import("@goat2/contracts-rs").ComposerContextRecord>;
      readonly focus?: boolean;
    }) => boolean;
    /** The last viewed side chat tab, or a new Side 1 when there is none. */
    readonly showSideChat: () => void;
    readonly toggleSideChat: () => void;
    /** Archives the side chats and closes their tabs, asking first when one has a conversation. */
    readonly closeSideChats: (threadIds: readonly string[]) => void;
    /** The side chat in the active tab of the main thread's panel, else null. */
    readonly activeSideChat: () => string | null;
  };
  /** mod+/ (toggle), mod+W (close, v1 rightPanel.close), mod+alt+S (new), shift+Esc (focus the main composer). */
  readonly sideChatKey: (event: KeyboardEvent) => "toggle" | "close" | "new" | "focus-main" | null;
  readonly sideChatShortcutLabel: string | null;
  readonly useSideChatShortcutLabel: () => string | null;
  readonly newSideChatShortcutLabel: string;
  /** True once for a side chat whose composer should take focus (mod+alt+S). */
  readonly takeComposerFocus: (threadId: string) => boolean;
  /** A side chat's unsent text by side thread id (null for a main thread), kept while its tab is not shown; empty removes it. */
  readonly useSideChatDraft: (threadId: string | null) => readonly [string, (update: string | ((current: string) => string)) => void];
};
/** P3-W: v1's right panel tab frame for a thread (seam goat2/rightPanel/V1ThreadRightPanel.tsx): Chrome-style tabs,
 * "+" menu, "Open a surface", full view and collapse; inline beside the chat column, a sheet below 980px. Render it
 * inside a V1Boundary as the workspace row's last column. */
export declare const V1ThreadRightPanel: ComponentType<{
  readonly back?: { readonly label: string; readonly onClick: () => void };
  readonly threadId: string | null;
  /** The thread's workspace folder (terminal and files need one, as v1's active project). */
  readonly cwd: string | null;
  /** The row the panel shares with the chat column; caps the panel width (v1 workspaceLayoutElement). */
  readonly container: HTMLElement | null;
  /** The narrowest the chat column beside the panel may become (default 360 px); the bot chat keeps 480 (UX audit R13). */
  readonly siblingMinWidth?: number | undefined;
  /** The panel is the whole page (the Artifacts page, no chat column): it always fills the row, with no width cap, resize
   * handle or Maximize, and stays inline below 980px instead of becoming a sheet. */
  readonly fullPane?: boolean | undefined;
  /** True when an outer host (Bot Chat's overlay sheet) already owns sheet presentation, keeping inline mode and its resize handle below 980px. */
  readonly disableSheet?: boolean | undefined;
  /** False when this panel sits below a shared TopBar (Artifacts, BotHome) rather than at the window's top edge. */
  readonly ownsDesktopTitleBar?: boolean | undefined;
  /** The page of a side chat tab, by side thread id (P3-T's V1SideChatSurface); null when the thread offers no side chat. */
  readonly sideChat?: ((threadId: string) => ReactNode) | null;
  /** P3-T: closing side chat tabs archives their side chats (sideChat.useSideChats closeSideChats). */
  readonly onCloseSideChats?: (threadIds: readonly string[]) => void;
  /** P3-T: opens a side chat as a full thread (the tab menu's "Open as a full thread", P3-W). */
  readonly onOpenSideChatThread?: (threadId: string) => void;
  /** P3-W: the "+" menu's "New side chat" (P3-T's newSideChat); absent when the thread offers no side chat. */
  readonly onNewSideChat?: (() => void) | undefined;
  readonly newSideChatShortcut?: string | undefined;
  /** P3-W: the parent thread's card and the cards its shell reads, for a side chat tab's tooltip "Side N · <title> · <status>". */
  readonly sideChatParent?: {
    readonly card: import("@goat2/contracts-rs").ThreadCard;
    readonly cards: Readonly<Record<string, import("@goat2/contracts-rs").ThreadCard>>;
  } | null | undefined;
  /** P3-B: Ask in a Browser tab hands its page here (the thread's composer). Absent: no composer, Ask is hidden. */
  readonly onAsk?: ((page: { readonly url: string; readonly title: string }) => void) | undefined;
  readonly onOpenThread?: ((threadId: string) => void) | undefined;
  /** Opens a store key a surface already resolved (a space's thread, spaceThreadKey) as it is; onOpenThread when absent. */
  readonly onOpenThreadKey?: ((threadKey: string) => void) | undefined;
  readonly agentsCount?: number | undefined;
  readonly agentsSurface?: ((selectedAgentKey: string | undefined, selectionRevision: number | undefined, sourceThreadId: string | undefined) => ReactNode) | undefined;
  /** Cycle 06: the thread's Board tab page (visible false while the panel is closed or closing); absent: no Board offered. */
  readonly boardSurface?: ((visible: boolean) => ReactNode) | undefined;
  /** Cycle 06: the Board tab's needs-you count; id is the element the tab names in aria-describedby. */
  readonly boardBadge?: ((id: string) => ReactNode) | undefined;
  /** Cycle 06: the board's needs-you chip (opens the Board tab), shown by the panel controls while the strip has no Board tab. */
  readonly boardChip?: ReactNode;
}>;
/** P3-B: the app-root host of built-in browser tabs (v1 ElectronBrowserHost's role; seam goat2/browser/
 * Goat2BrowserHost.tsx). Mount once inside a V1Boundary; renders nothing outside the desktop app. A tab's <webview>
 * starts only once its Browser tab has been shown in this app session. */
export declare const Goat2BrowserHost: ComponentType;
/** The thread's right panel state from v1's rightPanelStore and its toggles (v1 useRightPanelActions.ts). */
export declare function useThreadRightPanel(threadId: string | null): {
  readonly open: boolean;
  readonly maximized: boolean;
  /** Below 980px (v1 rightPanelLayout.ts) the panel is a sheet over the chat. */
  readonly sheet: boolean;
  readonly toggle: () => void;
  readonly toggleMaximized: () => void;
  readonly close: () => void;
  readonly openAgents: (selectedAgentKey?: string, sourceThreadId?: string) => void;
};
/** ART-UX: opens an artifact's tab (that version, else the latest) in a thread's right panel (or the Artifacts page's
 * own panel, by its page key) and shows the panel. */
export declare function openArtifactInThreadPanel(
  threadId: string,
  tab: { readonly artifactId: string; readonly machine: { readonly nodeId: string; readonly name: string } | null; readonly title: string; readonly version?: number | null },
): void;
/** Artifacts page: shows the artifact in place of the active artifact tab (switching to it when already open). */
export declare function replaceArtifactInThreadPanel(
  threadId: string,
  tab: { readonly artifactId: string; readonly machine: { readonly nodeId: string; readonly name: string } | null; readonly title: string; readonly version?: number | null },
): void;
/** ART-UX: the artifact the panel has selected, as "<nodeId or local>\u0000<artifactId>", else null. */
export declare function useThreadPanelArtifact(threadId: string): string | null;
/** Imperative right-panel toggles for app-level keyboard shortcuts (Cmd+Alt+B / Cmd+\, Cmd+D, Cmd+W). */
export declare function toggleThreadRightPanel(threadId: string | null): void;
export declare function toggleThreadDiffPanel(threadId: string | null): void;
export declare function closeThreadRightPanelTab(threadId: string | null): boolean;
/** Cmd+Shift+J: opens or closes the thread's Browser tab (GOAT 1 togglePreviewPanel); false without a built-in browser. */
export declare function toggleThreadBrowser(threadId: string | null): boolean;
/** Cmd+Shift+T: reopens the last closed right-panel tab of a thread known here; returns that thread's id, or null. */
export declare function reopenClosedRightPanelView(
  facts: (threadId: string) => { readonly known: boolean; readonly hasWorkspace: boolean },
): string | null;
/** True when a closed right-panel tab is waiting to be reopened. */
export declare function hasClosedRightPanelViews(): boolean;
export declare const V1AgentsDetailsSection: ComponentType<{
  readonly threadId: string;
  readonly card: import("@goat2/contracts-rs").ThreadCard;
  readonly cards: Readonly<Record<string, import("@goat2/contracts-rs").ThreadCard>>;
  readonly onOpenThread: (threadId: string) => void;
}>;
export declare function openThreadFindForId(threadId: string): void;
export declare function openThreadFindQueryForId(threadId: string, query: string): void;
export declare function closeThreadFindForSurface(): void;
export declare function useThreadFindQueryForId(threadId: string | null): string;
export declare const V1ThreadTimeline: ComponentType<{
  readonly onShowTurnDiff?: (() => void) | undefined;
  /** The provider list of the machine a remote thread runs on (useMachineProviders): drivers for its child rows. */
  readonly threadMachineProviders?: ReadonlyArray<import("@goat2/contracts-rs").ServerProviderEntry> | null | undefined;
  parentThreadLink?: { readonly threadId: string; readonly title: string } | null;
  forkedFromLink?: { readonly threadId: string; readonly title: string } | null;
  enableFind?: boolean;
  threadId: string;
  /** Thread owning the mounted right panel (parent thread for Side Chats). */
  panelThreadId?: string | undefined;
  lines: ReadonlyArray<import("@goat2/contracts-rs").LogLine>;
  streaming: Readonly<Record<string, string>>;
  streamKinds?: Readonly<Record<string, import("@goat2/contracts-rs").ContentStreamKind>>;
  /** Tool items still running (HostFrame item_started), drawn as v1 running items until their item.completed. */
  running?: Readonly<Record<string, import("@goat2/contracts-rs").TurnItem>>;
  /** Visual variant: "thread" (default coding timeline) or "bot" (calm bot prose presentation). */
  variant?: "thread" | "bot" | undefined;
  /** Rows another GOAT 2 surface already shows (P3-A agents section), hidden after v1 derives them (recorded adaptation of v1 MessagesTimeline); keep it a stable reference. */
  rowsFilter?: <R extends { readonly kind: string; readonly id: string }>(rows: R[]) => R[];
  /** Bot variant: assistant message ids that start a new bubble group (the unread divider); keep it a stable reference. */
  botGroupBreakIds?: ReadonlySet<string>;
  onOpenThread: (threadId: string) => void;
  /** Rows after the last entry (GOAT 2's outbox). */
  footer?: import("react").ReactNode;
  /** S5c-C2: a caption under bot replies (what each ran on, confirmed facts only), by assistant message id. */
  replyCaptions?: ReadonlyMap<string, import("react").ReactNode> | undefined;
  /** Bot threads: what the lines a thread_reset dropped showed about delivered results (host/botNotifyDedup.ts). */
  botResultSeed?: import("./host/botNotifyDedup.ts").BotResultWatermarkSeed | undefined;
  firstSeen?: import("./host/firstSeen.ts").FirstSeen | undefined;
  /** A live-html visual's follow-up button (goat-viz `followUp`): the surface sends its prompt as the next message. */
  onVisualFollowUp?: ((request: { readonly prompt: string; readonly title?: string | undefined }) => void) | undefined;
  /** Older log pages (v1 TimelineHistoryControl). */
  history?: { readonly hasOlder: boolean; readonly loading: boolean; readonly error?: string | null; readonly onLoadOlder: () => void; readonly onFindOlder?: (() => void) | undefined } | undefined;
  /** Settled turns the host's replay sent without their work (thread view foldedTurns, Perf-R6a). */
  foldedTurns?: ReadonlyArray<{ readonly runId: string; readonly durationMs?: number | undefined }> | undefined;
  /** The pages loading those turns (thread view foldPages). */
  foldPages?: Readonly<Record<string, { readonly reqId: string | null; readonly error?: string | undefined }>> | undefined;
  /** Loads one folded turn's work (HostClient.expandFoldedTurn). */
  onExpandFoldedTurn?: ((runId: string) => void) | undefined;
  cwd?: string | undefined;
  awaitingUser?: "approval" | "input" | null;
  /** Outbox messages not logged yet, drawn as v1 optimistic user messages with inline delivery status. */
  pending?: ReadonlyArray<{
    readonly id: string;
    readonly isClientRequestId?: boolean | undefined;
    readonly text: string;
    readonly createdAt: string;
    readonly attachments?: ReadonlyArray<import("@goat2/contracts-rs").ChatAttachment | import("@goat2/contracts-rs").ChatAttachmentInput> | undefined;
    readonly quotedMessage?: import("@goat2/contracts-rs").QuotedMessage | undefined;
    /** A steer into the running turn (inline Steer marker, v1 UserMessageIntentMarker). */
    readonly inputIntent?: "steer" | undefined;
    readonly outbox?: {
      readonly status: import("./host/outbox.ts").OutboxStatus;
      readonly error: string | null;
      readonly connected: boolean;
      readonly onRetry?: (() => void) | undefined;
      readonly onCopyToComposer?: (() => void) | undefined;
      readonly onDiscard?: (() => void) | undefined;
    } | undefined;
  }>;
  /** The host admitted an input to start the next run that no run carries yet: show the Working row. */
  starting?: boolean;
  /** The host stopped writing this thread (card.fenced): no live run, no Working row. */
  stopped?: boolean;
  isCompacting?: boolean;
  awaitingRequestId?: string | null;
  onUnsnooze?: (() => void) | undefined;
  onUnsettle?: (() => void) | undefined;
  /** P5-W: Retry on a failed workspace preparation (sends retry_thread). */
  onRetryWorkspacePreparation?: ((runId: string) => void) | undefined;
  onSkipSetup?: ((runId: string) => Promise<void>) | null | undefined;
  /** Approve & Run on a setup script or Git hook refusal (sends approve_worktree_script; a remote thread's names its
   * machine, only on a host with host_status remoteWorktreeScripts); null shows the "open it on its host" guidance. */
  onApproveSetup?: ((runId: string, digest: string) => Promise<void>) | null | undefined;
  onCancelSetup?: ((runId: string) => Promise<void>) | null | undefined;
  setupWorkspace?: { readonly worktreePath: string | null; readonly branch: string | null } | undefined;
  /** Runs a fenced shell code block in the thread's drawer terminal. */
  onRunShellCommand?: ((command: string) => void) | undefined;
  /** Override turn diff opener (defaults to opening the right-panel Diff surface when cwd is present). */
  onOpenTurnDiff?: ((runId: string, filePath?: string) => void) | undefined;
  /** Wave B-2: override "Fork from this response" action; defaults to host-backed TurnForkMenu + fork_thread. */
  onForkFromRun?:
    | ((input: {
        readonly sourceThreadId: string;
        readonly runId: string;
        readonly anchor?: { readonly x: number; readonly y: number };
      }) => Promise<void>)
    | undefined;
  /** Wave B-2: enable host-backed turn fork on completed assistant responses (default: thread variant + connected). */
  enableTurnFork?: boolean | undefined;
  /** Wave B-2: enable checkpoint rollback ("Edit from here" & checkpoint item inspector rollback). */
  enableCheckpointRollback?: boolean | undefined;
  /** Optional explicit git-repository flag (false hides checkpoint rollback and uses "Copy to composer"). */
  isGitRepo?: boolean | undefined;
  /** Wave B-2: sets the thread composer draft (used by "Edit from here" restore/copy actions). */
  onSetComposerDraft?: ((text: string) => void) | undefined;
  /** G25-5: subagent entries projected for this thread so `conversation://<uuid>` links can match & open them. */
  conversationSubagents?: ReadonlyArray<{
    readonly key: string;
    readonly origin?: string | null | undefined;
    readonly parentThreadId?: string | null | undefined;
    readonly driver?: string | null | undefined;
    readonly itemId?: string | null | undefined;
    readonly childThreadId?: string | null | undefined;
    readonly childSessionId?: string | null | undefined;
    readonly subagentId?: string | null | undefined;
    readonly title?: string | null | undefined;
    readonly task?: string | null | undefined;
    readonly summary?: string | null | undefined;
    readonly progress?: string | null | undefined;
    readonly canOpen?: boolean | undefined;
    readonly canOpenDetail?: boolean | undefined;
  }> | undefined;
  /** G25-5: opens this thread's right-panel Agents tab (optionally selecting a specific subagent key). */
  onOpenAgentsPanel?: ((selectedAgentKey?: string) => void) | undefined;
  /** Active bot display name used for Computer Use approval receipt rows. */
  botName?: string | null | undefined;
  /** Optional locale override for Computer Use receipt rows. */
  locale?: CuaLocale | undefined;
  /** The composer area below the timeline (for ScrollToEndButton clearance and centering parity with GOAT 1). */
  composerArea?: HTMLElement | null | undefined;
  /** An in-flow strip between the timeline and its composer: the Scroll to end pill shows there, off the timeline's text
   * (the right panel's agent detail; goat2_ts_agents_panel_render). */
  scrollToEndDock?: HTMLElement | null | undefined;
}>;

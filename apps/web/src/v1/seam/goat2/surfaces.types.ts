export interface V1ComposerDraftChips { readonly pullRequestChips: ReadonlyArray<{ readonly tabId: string; readonly title: string; readonly url: string; readonly source: string; readonly isPullRequest?: boolean }>; readonly skillChips: ReadonlyArray<{ readonly name: string; readonly label: string; readonly source: string }> }
// The typed boundary between GOAT 2 code and the lifted v1 tree (@v1/surfaces). GOAT 2's tsconfig resolves @v1/surfaces
// to this file, so its typecheck never walks v1 internals (v1 needs its own compiler options); vite resolves it to
// surfaces.ts, and tsconfig.v1.json checks that surfaces.ts implements exactly these declarations. Declarations only,
// valid under both compiler setups.
import type { ComponentType, HTMLAttributes, KeyboardEvent as ReactKeyboardEvent, ReactNode, Ref } from "react";
import type { El } from "../../../paper/parts";
import type { MachineDecommissionOptions, MachineDecommissionRecord } from "@goat2/contracts-rs";
import type { DecommissionAction } from "../../../fleet/fleetDecommissionClient.ts";
export type ComposerUploadItem = { id: string; type: "image" | "file"; name: string; mimeType: string; sizeBytes: number; previewUrl?: string; status: "uploading" | "ready" | "failed"; progress?: number; reason?: string; retryable?: boolean; snapShotContext?: import("../../../env.d.ts").DesktopSnapShotContext };
export type ComposerUploads = { available: boolean; add: (files: File[]) => void; addSnapShot?: (result: Extract<import("../../../env.d.ts").DesktopSnapShotCaptureResult, { readonly ok: true }>) => void; remove: (id: string) => void; retry: (id: string) => void; clearSent: (sentAttachmentIds?: ReadonlyArray<string>) => void; items: ComposerUploadItem[]; attachments: import("@goat2/contracts-rs").ChatAttachmentInput[]; pending: boolean; hasFailed: boolean };
export declare function useComposerAttachmentUploads(input: { threadId: string | null; machine?: import("@goat2/contracts-rs").MachineRef | null | undefined; draftKey?: string | null | undefined }): ComposerUploads;
export declare function projectTitleNeedsUpdate(title: string, custom: boolean, next: string, edited: boolean): boolean;
export declare function projectSettingsToast(type: "error" | "warning", title: string, description?: string): void;
export declare function shortcutActionToast(type: "success" | "error", title: string, description?: string): void;
/** A remote thread's read mark that its machine could not take now (threads/remoteReadSync.ts). */
export declare function remoteReadToast(message: string): void;
export declare function forkOperation(input: { client: Pick<import("../../../host/client").HostClient, "command">; threadId: string; open: (id: string) => void }): Promise<boolean>;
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
/** ?v1fixture: CSS scoping and portal-root check (e2e/v1fixture.spec.ts). */
export declare const V1Fixture: ComponentType;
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
}>;
export declare const RailDestinationTooltip: ComponentType<{
  readonly label: ReactNode;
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
/** The thread sidebar's list from v1 (structure/72): Pinned, Priority, the Threads fold, launch groups; v1 two-line rows. */
export declare const ThreadSidebarList: ComponentType<{
  readonly cards: Readonly<Record<string, import("@goat2/contracts-rs").ThreadCard>>;
  readonly activeThreadId: string | null;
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
  /** Marks one thread read; false when it could not be marked (the row returns to Priority). */
  readonly onMarkRead: (threadId: string) => Promise<boolean>;
  readonly providers: ReadonlyArray<import("@goat2/contracts-rs").ServerProviderEntry> | null;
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
  readonly openNewThread: () => void;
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
export declare const V1ProjectCloneToastCoordinator: ComponentType;
export declare function setHostProjectClones(clones: ReadonlyArray<import("@goat2/contracts-rs").ProjectCloneSnapshot>): void;
export declare function projectCloneProgressSummary(clone: Pick<import("@goat2/contracts-rs").ProjectCloneSnapshot, "stage" | "percent" | "detail" | "stalled">): string;
/** The new thread's v1 BranchToolbar under the composer (workspace mode, ref; owner new-thread brief part 1 slice 2). */
export declare const NewThreadToolbar: ComponentType;
/** The new thread's v1 chat canvas with the floating thread details card (workspace, Open in, scripts, Select ref). */
export declare const NewThreadCanvas: ComponentType<{ readonly children: ReactNode }>;
/** The header's thread panel control for the new thread's details card (v1 PanelLayoutControls, thread panel only). */
export declare const NewThreadDetailsToggle: ComponentType;
export declare const V1StartedThreadDetailsProvider: ComponentType<{ readonly children: ReactNode }>;
export declare const V1StartedThreadCanvas: ComponentType<{ threadId: string; card: import("@goat2/contracts-rs").ThreadCard; cards: Readonly<Record<string, import("@goat2/contracts-rs").ThreadCard>>; agents?: ReactNode; stamp?: ReactNode; readonly children: ReactNode }>;
export declare const V1ThreadDetailsPopover: ComponentType<{ threadId: string; card: import("@goat2/contracts-rs").ThreadCard; cards: Readonly<Record<string, import("@goat2/contracts-rs").ThreadCard>>; agents?: ReactNode }>;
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
): PersistedModelSelection | null;
export declare function resetNewThreadWorkspace(): void;
export declare function targetNewThreadMachine(machine: import("@goat2/contracts-rs").MachineRef | null): void;
/** The chosen remote machine's catalog (S1b picker; tests stand in for the peer options RPC). */
export declare function setRemoteNewThreadOptions(machine: import("@goat2/contracts-rs").MachineRef, projects: import("@goat2/contracts-rs").Project[], providers: import("@goat2/contracts-rs").ServerProviderEntry[], worktreeProjectIds: string[], addProject?: boolean): void;
/** Thread mode publishes the host's projects for v1's project lists (the hero's picker). */
export declare function usePublishHostProjects(projects: ReadonlyArray<import("@goat2/contracts-rs").Project>, unavailable?: string | null): void;
/** The new thread's start: the chosen project's folder (undefined without a project), its title and its default model. */
export declare function useNewThreadTarget(): {
  readonly machine: import("@goat2/contracts-rs").MachineRef | null; readonly selectionMachineKey: string; readonly providers: import("@goat2/contracts-rs").ServerProviderEntry[] | null;
  readonly cwd: string | undefined;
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
  readonly activityActive?: boolean | undefined;
  readonly onToggleActivity?: (() => void) | undefined;
  readonly activityShortcutLabel?: string | null | undefined;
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
export type Goat2RailDestinationId = "activity" | "decisions" | "usage" | "pullRequests" | "memory" | "scheduled" | "fleet" | "artifacts";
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
// providers code, which seam files import, types against them without reaching into src/v1.
import type { ProviderPortShape } from "../../../providers/providerPortTypes.ts";
export type { ProviderPortEntry, ProviderPortMethod, ProviderPortShape, ProviderPortStream } from "../../../providers/providerPortTypes.ts";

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
export declare function connectAppearanceHost(client: import("../../../host/client.ts").HostClient): () => void;
/** P6-K: Settings > Shortcuts saves to the host's keybindings file while host_status.keybindings is on. */
export declare function connectKeybindingsHost(client: import("../../../host/client.ts").HostClient): () => void;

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
export declare const SkillsMcpSettingsScreen: ComponentType;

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
  readonly threadId: string | null;
  /** The thread's workspace folder (terminal and files need one, as v1's active project). */
  readonly cwd: string | null;
  /** The row the panel shares with the chat column; caps the panel width (v1 workspaceLayoutElement). */
  readonly container: HTMLElement | null;
  /** The panel is the whole page (the Artifacts page, no chat column): it always fills the row, with no width cap, resize
   * handle or Maximize, and stays inline below 980px instead of becoming a sheet. */
  readonly fullPane?: boolean | undefined;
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
  readonly agentsSurface?: ((selectedAgentKey: string | undefined, selectionRevision: number | undefined) => ReactNode) | undefined;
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
  readonly openAgents: (selectedAgentKey?: string) => void;
};
/** ART-UX: opens an artifact's tab (that version, else the latest) in a thread's right panel (or the Artifacts page's
 * own panel, by its page key) and shows the panel. */
export declare function openArtifactInThreadPanel(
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
  lines: ReadonlyArray<import("@goat2/contracts-rs").LogLine>;
  streaming: Readonly<Record<string, string>>;
  streamKinds?: Readonly<Record<string, import("@goat2/contracts-rs").ContentStreamKind>>;
  /** Tool items still running (HostFrame item_started), drawn as v1 running items until their item.completed. */
  running?: Readonly<Record<string, import("@goat2/contracts-rs").TurnItem>>;
  /** Visual variant: "thread" (default coding timeline) or "bot" (calm bot prose presentation). */
  variant?: "thread" | "bot" | undefined;
  /** Rows another GOAT 2 surface already shows (P3-A agents section), hidden after v1 derives them (recorded adaptation of v1 MessagesTimeline); keep it a stable reference. */
  rowsFilter?: <R extends { readonly kind: string; readonly id: string }>(rows: R[]) => R[];
  onOpenThread: (threadId: string) => void;
  /** Rows after the last entry (GOAT 2's outbox). */
  footer?: import("react").ReactNode;
  /** S5c-C2: a caption under bot replies (what each ran on, confirmed facts only), by assistant message id. */
  replyCaptions?: ReadonlyMap<string, import("react").ReactNode> | undefined;
  /** Bot threads: what the lines a thread_reset dropped showed about delivered results (host/botNotifyDedup.ts). */
  botResultSeed?: import("../../../host/botNotifyDedup.ts").BotResultWatermarkSeed | undefined;
  firstSeen?: import("../../../host/firstSeen.ts").FirstSeen | undefined;
  /** A live-html visual's follow-up button (goat-viz `followUp`): the surface sends its prompt as the next message. */
  onVisualFollowUp?: ((request: { readonly prompt: string; readonly title?: string | undefined }) => void) | undefined;
  /** Older log pages (v1 TimelineHistoryControl). */
  history?: { readonly hasOlder: boolean; readonly loading: boolean; readonly error?: string | null; readonly onLoadOlder: () => void } | undefined;
  cwd?: string | undefined;
  awaitingUser?: "approval" | "input" | null;
  /** Outbox messages not logged yet, drawn as v1 optimistic user messages with inline delivery status. */
  pending?: ReadonlyArray<{
    readonly id: string;
    readonly isClientRequestId?: boolean | undefined;
    readonly text: string;
    readonly createdAt: string;
    readonly attachments?: ReadonlyArray<import("@goat2/contracts-rs").ChatAttachment | import("@goat2/contracts-rs").ChatAttachmentInput> | undefined;
    /** A steer into the running turn (inline Steer marker, v1 UserMessageIntentMarker). */
    readonly inputIntent?: "steer" | undefined;
    readonly outbox?: {
      readonly status: import("../../../host/outbox.ts").OutboxStatus;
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

/** One open request as the dock reads it: a request.opened line (with its time). */
export type V1DockRequest = import("@goat2/contracts-rs").RequestOpened & { readonly at?: string };
/** What the dock sends back: resolve_request's outcome with answers / optionId. */
export type V1DockResolve = { readonly requestId: string } & (
  | { readonly outcome: "answered"; readonly answers: Record<string, string | string[]> }
  | { readonly outcome: "answered"; readonly text: string }
  | { readonly outcome: "decided"; readonly optionId: string }
  | { readonly outcome: "resend" | "dropped" }
  | { readonly outcome: "accept" | "acceptForSession" | "acceptAlways" | "decline" | "cancel" }
);
/**
 * The needs-you dock (lane F, structure/70): GOAT 2's open requests in the composer's top drawer with v1's panels
 * (ComposerPendingApprovalPanel / Actions, ComposerPendingUserInputPanel, ComposerPrimaryActions). Render drawer inside
 * the composer frame and the returned element inside a V1Boundary.
 */
export declare function useV1RequestDock(input: {
  readonly threadId: string | null;
  /** Target machine for remote thread commands (answer_secret_request, handoff_take_over, stop_thread). */
  readonly machine?: import("@goat2/contracts-rs").MachineRef;
  /** Where typed answers are kept across a remount (P1-04.1); the thread id when absent. */
  readonly draftScope?: string | null;
  readonly openRequests: ReadonlyArray<V1DockRequest>;
  readonly requestItems: Readonly<Record<string, import("@goat2/contracts-rs").TurnItem>>;
  readonly resolve: (body: V1DockResolve) => Promise<string | null>;
  readonly draft: string;
  readonly setDraft: (text: string) => void;
  /** No answers can go out (the host is not connected). */
  readonly disabled?: boolean;
  /** The composer holds something else for now (a queued message being edited): the dock leaves the text alone. */
  readonly suspended?: boolean;
  /** The host takes a typed answer to a durable decision (host_status decisionFreeText): decisions take one too. */
  readonly decisionFreeText?: boolean;
  /** Display name of the bot requesting computer use (defaults to "GOAT"). */
  readonly botName?: string;
  /** Opens Settings > Computer use directly from the permission-needed dock card. */
  readonly onOpenComputerUseSettings?: () => void;
  /** Optional locale override for Computer Use dock copy. */
  readonly locale?: CuaLocale;
  /** Optional Code Mode (`goat_run`) approval context panel rendered beneath the active approval row. */
  readonly renderCodeCellApproval?: (meta: import("@goat2/contracts-rs").CodeCellApprovalMeta) => import("react").ReactNode;
}): {
  readonly active: "approval" | "question" | null;
  readonly drawer: import("react").ReactNode;
  readonly placeholder: string | null;
  readonly inputDisabled: boolean;
  readonly primary: import("react").ReactNode;
  /** The composer input changed (while a question is active, its typed answer). */
  readonly onInput: (text: string) => void;
  readonly submit: (text?: string) => Promise<boolean>;
  /** Some open request's item is not loaded (it is in an older page). */
  readonly missingItems: boolean;
  readonly error: string | null;
  /** Active Computer Use dock status derived from open permission / pause / approval requests. */
  readonly cuaState: ThreadComputerUseDockState;
  /** Resolves an active "Paused, you used the screen" prompt with accept (when one is open). */
  readonly resumeComputerUsePause?: () => void;
  readonly activeRequestId: string | null;
};

/** Thread context payload dropped onto V1ThreadComposer via pointer drag or HTML5 drag-and-drop (W5-S3). */
export interface V1DroppedThreadContextRef {
  readonly threadId: string;
  readonly title?: string | undefined;
  readonly environmentId?: string | undefined;
}

/**
 * The unified two-row composer from v1 (docs/DECISIONS.md 3ac19063e90; lane F, gap G5 / G24): v1 ChatComposer's
 * two-row frame, 1-line auto-growing editor body, and footer with v1's attach button (P5-U2 S24) and optional runtime
 * mode control (hidden in variant="bot"); the GOAT 2 model + effort control and the send/dock action are passed in.
 */
export declare const V1ThreadComposer: ComponentType<{
  readonly variant?: "thread" | "bot" | undefined;
  readonly input: ReactNode;
  readonly picker: ReactNode;
  readonly send: ReactNode;
  readonly banner?: ReactNode;
  readonly bannerDock?: ReactNode;
  readonly statusStrip?: ReactNode;
  readonly drawer?: ReactNode;
  readonly stashBadge?: ReactNode;
  readonly stashMenu?: ReactNode;
  readonly triggerMenu?: ReactNode;
  readonly footerExtra?: ReactNode;
  /** Real after-stop microphone dictation, inserted into this composer's editor. */
  readonly voice?: {
    readonly scopeKey: string;
    readonly disabled?: boolean | undefined;
    readonly onTranscript: (text: string) => void;
  } | undefined;
  /** The thread's runtime mode (card.engine.runtimeMode), or the new thread's. Optional/hidden in variant="bot". */
  readonly interactionMode?: "default" | "plan" | undefined;
  readonly showInteractionModeToggle?: boolean | undefined;
  readonly onToggleInteractionMode?: (() => void) | undefined;
  readonly runtimeMode?: string | undefined;
  /** null: the control is shown but disabled. Optional/hidden in variant="bot". */
  readonly onRuntimeModeChange?: ((mode: import("@goat2/contracts-rs").RuntimeModeKnown) => void) | null | undefined;
  readonly supportedRuntimeModes?: ReadonlyArray<import("@goat2/contracts-rs").RuntimeModeKnown> | undefined;
  readonly providerDriver?: string | null | undefined;
  readonly providerInstanceId?: string | null | undefined;
  readonly providerUsage?: {
    readonly state: "unknown" | "unavailable" | "value";
    readonly stale: boolean;
    readonly checkedAt: string | null;
    readonly label: string | null;
    readonly kind: import("@goat2/contracts-rs").UsageWindowKind | null;
    readonly remainingPercent: number | null;
    readonly low: boolean;
    readonly exhausted: boolean | null;
    readonly resetsAt: string | null;
  } | null | undefined;
  readonly onSwitchModel?: (() => void) | undefined;
  readonly attachments?: ComposerUploads | null | undefined;
  readonly showAttach?: boolean | undefined;
  readonly editorRef?: { readonly current: V1ComposerEditorHandle | null } | undefined;
  readonly folderDropRemote?: boolean | undefined;
  /** W5-S3: Target identity key for v1 pointer-based thread context drag-and-drop. */
  readonly dropTargetKey?: string | undefined;
  /** W5-S3: Called when one or more threads are dropped onto the composer surface. */
  readonly onDropThreadContext?: ((refs: ReadonlyArray<V1DroppedThreadContextRef>) => void) | null | undefined;
  /** The new thread's toolbar under the composer (v1 context strip). */
  readonly contextStrip?: ReactNode;
}>;

/** Attached GOAT 1 ComposerBannerStack + ThreadActivityBanners + ComposerTasksBadge for desktop thread composers. */
export interface V1ComposerRunStopBannerInput {
  readonly state: "stopping" | "unresponsive";
  readonly runId: string;
  readonly requestedAt: string;
  readonly background: boolean;
  readonly cloud: boolean;
  readonly forceStopSupported: boolean;
}

export declare const V1ThreadComposerBannerStack: ComponentType<{
  readonly threadId: string;
  readonly card: import("@goat2/contracts-rs").ThreadCard;
  readonly cards: Readonly<Record<string, import("@goat2/contracts-rs").ThreadCard>>;
  readonly lines: ReadonlyArray<import("@goat2/contracts-rs").LogLine>;
  readonly runningItems: Readonly<Record<string, import("@goat2/contracts-rs").TurnItem>>;
  readonly agents: ReadonlyArray<import("../../../agents/model.ts").AgentEntry>;
  readonly isRunning: boolean;
  readonly fenced: boolean;
  readonly parentAwaitingUser: boolean;
  readonly hasBlockingTopDrawer: boolean;
  readonly composerHasContent: boolean;
  readonly runStop?: V1ComposerRunStopBannerInput | null;
  readonly providerDriver?: string | { readonly acpRegistry: { readonly agentId: string } } | null | undefined;
  readonly activeRunId?: string | null | undefined;
  readonly providers?: ReadonlyArray<Pick<import("@goat2/contracts-rs").ServerProviderEntry, "instanceId" | "driver">> | null | undefined;
  readonly forceStopping?: boolean;
  readonly onForceStop?: () => void;
  readonly onStopHeldTurn?: () => void;
  readonly stoppingBackgroundWork: boolean;
  readonly currentCheckoutBranch: string | null;
  readonly restoringBranch: boolean;
  readonly onOpenThread: (threadId: string) => void;
  readonly onStopBackgroundWork: () => Promise<void>;
  readonly goalControlPending?: boolean;
  readonly onGoalControl?: (action: import("@goat2/contracts-rs").GoalControlAction, failureMessage: string) => Promise<void>;
  readonly onSendGoalCommand?: (text: string, failureMessage: string) => Promise<void>;
  readonly onRestoreBranch: (branch: string) => void;
  /** The host gave up on the model (card.providerWait exhausted): send the run's messages again (retry_thread). */
  readonly onRetryProviderWait?: (runId: string) => void;
  /** Opens the composer's model picker. */
  readonly onChangeModel?: () => void;
  readonly attachedAbove?: ReactNode;
}>;

/** Attached GOAT 1 QueuedRunsControl surface docked above the composer seam via ComposerBanner.Attachment/Root. */
export declare const V1QueuedMessagesBanner: ComponentType<{
  readonly queued: readonly import("@goat2/contracts-rs").QueuedInput[];
  readonly threadId: string;
  readonly running: boolean;
  readonly canPromoteToSteer?: boolean | undefined;
  readonly machine?: import("@goat2/contracts-rs").MachineRef | undefined;
  readonly run: (
    command: Parameters<import("../../../host/client.ts").HostClient["command"]>[0],
  ) => Promise<Awaited<ReturnType<import("../../../host/client.ts").HostClient["command"]>>>;
  readonly edit: (item: import("@goat2/contracts-rs").QueuedInput) => void;
  readonly displayText?: ((text: string) => ReactNode) | undefined;
  readonly editingInputId?: string | null | undefined;
  readonly onCancelEdit?: (() => void) | undefined;
  readonly expanded?: boolean | undefined;
  readonly onExpandedChange?: ((expanded: boolean) => void) | undefined;
  readonly remoteLockedReason?: string | null | undefined;
}>;

/** Collects active direct same-machine child thread targets for stopping pending background subagents. */
export declare function deriveStopAgentsTargetsForChildren(
  parentThreadId: string,
  cards: Readonly<Record<string, import("@goat2/contracts-rs").ThreadCard>>,
  parentScope?: import("@goat2/contracts-rs").ThreadCard | { readonly nodeId: string } | null,
): ReadonlyArray<import("@goat2/contracts-rs").StopAgentTarget>;

/** Whether provider work an idle turn left running holds the turn open (GOAT 1 backgroundWorkHoldsCompletion over the
 * background-work banner's tasks). The turn stays parked at idle: the banner shows the work, the timeline no live row. */
export declare function pendingBackgroundWorkHoldsTurn(input: {
  readonly parentThreadId: string;
  readonly cards: Readonly<Record<string, import("@goat2/contracts-rs").ThreadCard>>;
  readonly parentCard?: import("@goat2/contracts-rs").ThreadCard | null | undefined;
  readonly agents?: ReadonlyArray<import("../../../agents/model.ts").AgentEntry>;
  readonly runningItems?: Readonly<Record<string, import("@goat2/contracts-rs").TurnItem>> | null;
  readonly isParentRunning: boolean;
  readonly fenced: boolean;
  /** This machine's node id (a task another machine delegated never holds a same-id thread here). */
  readonly localNodeId?: string | null | undefined;
}): boolean;

/** Stops pending local direct children via `stop_agents` and pending remote children directly via `stop_thread` with `machine`. */
export declare function stopParentBackgroundWork(input: {
  readonly parentCard: import("@goat2/contracts-rs").ThreadCard;
  readonly cards: Readonly<Record<string, import("@goat2/contracts-rs").ThreadCard>>;
  readonly localNodeId?: string | null | undefined;
  readonly run: (
    frame:
      | { readonly type: "stop_agents"; readonly threadId: string; readonly targets: import("@goat2/contracts-rs").StopAgentTarget[]; readonly machine?: import("@goat2/contracts-rs").MachineRef }
      | { readonly type: "stop_thread"; readonly threadId: string; readonly machine?: import("@goat2/contracts-rs").MachineRef },
  ) => Promise<unknown>;
}): Promise<void>;

/** The run a thread's card says is active, when the card has folded at least as far as the newest loaded log line. */
export declare function cardActiveRun(
  card:
    | Pick<import("@goat2/contracts-rs").ThreadCard, "status" | "activeRunId" | "activeRunStartedAt" | "appliedSeq" | "fenced">
    | null
    | undefined,
  lines: ReadonlyArray<{ readonly seq: number }>,
): { readonly runId: string | null; readonly startedAt: string | null } | null;

/** Builds a readable inline `composer-thread` chip insertion (`[Thread: <title>](thread:<id>)` or `thread:<host>:<id>`, W5-S3). */
export declare function createV1ThreadChipInsertion(
  threadId: string,
  title: string,
  machineOrHost?: import("@goat2/contracts-rs").MachineRef | string | null,
): V1ComposerChipInsertion;

/** Expands composer capability markdown chips into GOAT 1 `<goat_context version="1">` payloads. */
export declare function expandV1CapabilityChipsForSend(text: string): string;

/** Collapses projected capability payloads back into editable composer capability markdown chips. */
export declare function collapseV1CapabilityContextForDraft(text: string): string;

/** Collapsed >= 32KB pasted text pill stored alongside a composer draft (W5-S1). */
export interface V1LargePasteChip {
  readonly id: string;
  readonly text: string;
  readonly byteLength: number;
  readonly lineCount: number;
  readonly createdAt: string;
  readonly label: string;
}

/** Persistent stashed prompt entry (W5-S1). */
export interface V1PromptStashEntry {
  readonly id: string;
  readonly createdAt: string;
  readonly prompt: string;
  readonly largePastes: ReadonlyArray<V1LargePasteChip>;
}

/** Trigger kinds detected in the composer (@/#/$//, W5-S2). */
export type V1ComposerTriggerKind = "path" | "pull-request" | "slash-command" | "skill";

/** Trigger match anchored in the TipTap editor document (W5-S2). */
export interface V1ComposerTriggerMatch {
  readonly kind: V1ComposerTriggerKind;
  readonly query: string;
  readonly rangeStart: number;
  readonly rangeEnd: number;
  readonly pmFrom: number;
  readonly pmTo: number;
  readonly hasTrailingSpace: boolean;
}

/** Trigger lifecycle event emitted by V1ComposerEditor (W5-S2). */
export interface V1ComposerTriggerEditorEvent {
  readonly type: "edit" | "caret" | "reset";
  readonly trigger: V1ComposerTriggerMatch | null;
}

/** Inline chip payload accepted by V1ComposerEditorHandle.replaceTriggerWithChip (W5-S2). */
export type V1ComposerChipInsertion =
  | { readonly type: "composer-mention"; readonly attrs: { readonly path: string; readonly pathKind: "file" | "directory"; readonly label: string; readonly source: string } }
  | { readonly type: "composer-skill"; readonly attrs: { readonly name: string; readonly label: string; readonly source: string } }
  | { readonly type: "composer-model"; readonly attrs: { readonly instanceId: string; readonly model: string; readonly label: string; readonly source: string } }
  | { readonly type: "composer-tab"; readonly attrs: { readonly tabId: string; readonly title: string; readonly url: string; readonly source: string; readonly isPullRequest?: boolean; readonly mentionId?: string } }
  | { readonly type: "composer-thread"; readonly attrs: { readonly threadId: string; readonly host?: string | undefined; readonly machineName?: string | undefined; readonly title: string; readonly source: string } }
  | { readonly type: "composer-app"; readonly attrs: { readonly bundleId: string; readonly name: string; readonly bundlePath?: string | undefined; readonly iconUrl?: string | undefined; readonly windowId: string; readonly windowTitle: string; readonly label: string; readonly source: string } }
  | { readonly type: "composer-capability"; readonly attrs: { readonly capability: "browser" | "computer-use"; readonly contextId: "capability_browser" | "capability_computer-use"; readonly label: "Browser" | "Computer"; readonly source: string } };

/** 7-source unified composer skill catalog classification (G37 + D-2026-12-01-Q). */
export type V1ComposerSkillSourceKind =
  | "workspace"
  | "goat"
  | "antigravity"
  | "codex"
  | "claude"
  | "agents"
  | "builtIn";

/** 8-kind provider skill source classification (matches GOAT 1 ProviderSkillSourceKind). */
export type V1ProviderSkillSourceKind =
  | "builtin"
  | "goat"
  | "app"
  | "repo"
  | "project"
  | "personal"
  | "system"
  | "other";

/** Provider-discovered skill entry (structurally matches GOAT 1 ServerProviderSkill). */
export interface V1ProviderSkill {
  readonly name: string;
  readonly description?: string | undefined;
  readonly path: string;
  readonly scope?: string | undefined;
  readonly enabled: boolean;
  readonly displayName?: string | undefined;
  readonly shortDescription?: string | undefined;
  readonly userInvocationOnly?: boolean | undefined;
  readonly userInvocable?: boolean | undefined;
}

/** Provider-discovered slash command entry (structurally matches GOAT 1 ServerProviderSlashCommand). */
export interface V1ProviderSlashCommand {
  readonly name: string;
  readonly description?: string | undefined;
  readonly input?: { readonly hint: string } | undefined;
}

/** Suggestion item rendered by V1ComposerTriggerMenu (W5-S2 + Web-S2/S3 + G37). */
export type V1ComposerTriggerItem =
  | { readonly id: "capability_browser" | "capability_computer-use"; readonly kind: "capability"; readonly category: "Capabilities" | "Recent"; readonly capability: "browser" | "computer-use"; readonly label: "Browser" | "Computer"; readonly description: string }
  | { readonly id: string; readonly kind: "path"; readonly category: "Files & folders" | "Recent"; readonly path: string; readonly pathKind: "file" | "directory"; readonly label: string; readonly description: string }
  | { readonly id: string; readonly kind: "tab"; readonly category: "Open tabs" | "Recent"; readonly tabId: string; readonly title: string; readonly url: string; readonly label: string; readonly description: string }
  | { readonly id: string; readonly kind: "thread"; readonly category: "Threads" | "Recent"; readonly threadId: string; readonly title: string; readonly label: string; readonly description: string }
  | { readonly id: string; readonly kind: "model"; readonly category: "Models" | "Recent"; readonly instanceId: string; readonly model: string; readonly driver: string; readonly label: string; readonly description: string }
  | { readonly id: string; readonly kind: "app"; readonly category: "Apps" | "Recent"; readonly bundleId: string; readonly name: string; readonly bundlePath?: string | undefined; readonly iconUrl?: string | undefined; readonly localizedName?: string | undefined; readonly running: boolean; readonly frontmostBeforeGoat?: boolean | undefined; readonly alwaysAllowed?: boolean | undefined; readonly label: string; readonly description: string }
  | { readonly id: string; readonly kind: "window"; readonly category: "Apps" | "Windows"; readonly bundleId: string; readonly appName: string; readonly bundlePath?: string | undefined; readonly iconUrl?: string | undefined; readonly windowId: string; readonly windowTitle: string; readonly nested: boolean; readonly running: boolean; readonly label: string; readonly description: string }
  | { readonly id: string; readonly kind: "category"; readonly category: "Categories"; readonly prefix: "@skill:" | "@app:" | "@file:" | "@thread:" | "@tab:"; readonly label: string; readonly description: string }
  | { readonly id: string; readonly kind: "cua-notice"; readonly category: "Apps"; readonly reason: string; readonly settingsAction?: string | undefined; readonly label: string; readonly description: string }
  | { readonly id: string; readonly kind: "skill"; readonly category: "Skills" | "Global & Workspace" | "Antigravity" | "Codex" | "Claude" | "Built-in" | "Other harnesses" | "Global skills" | "Provider skills" | "Built-in skills" | "Recent"; readonly name: string; readonly displayName: string; readonly sourceKind: V1ProviderSkillSourceKind; readonly catalogSource?: V1ComposerSkillSourceKind | undefined; readonly shadowed?: ReadonlyArray<V1ComposerSkillSourceKind> | undefined; readonly zone?: "available" | "other" | undefined; readonly pluginName?: string | undefined; readonly label: string; readonly description: string }
  | { readonly id: string; readonly kind: "skill-harness-group"; readonly category: "Other harnesses"; readonly harness: V1ComposerSkillSourceKind; readonly count: number; readonly expanded: boolean; readonly label: string; readonly description: string }
  | { readonly id: string; readonly kind: "slash-command"; readonly category: "Commands"; readonly command: "side" | "model" | "fork" | "status" | "plan" | "default"; readonly label: string; readonly description: string }
  | { readonly id: string; readonly kind: "provider-slash-command"; readonly category: "Commands"; readonly command: V1ProviderSlashCommand; readonly provider: string; readonly label: string; readonly description: string }
  | { readonly id: string; readonly kind: "issue"; readonly category: "Issues"; readonly number: number; readonly title: string; readonly url: string; readonly state: "open" | "closed"; readonly label: string; readonly description: string }
  | { readonly id: string; readonly kind: "pull-request"; readonly category: "Pull requests"; readonly number: number; readonly title: string; readonly url: string; readonly state?: "open" | "draft" | "merged" | "closed"; readonly label: string; readonly description: string };

/** Imperative handle exposed by V1ComposerEditor (TipTap rich composer core, W5-S1/W5-S2/W5-S3). */
export interface V1ComposerEditorHandle {
  readonly focus: () => void;
  readonly focusAtEnd: () => void;
  readonly insertText: (text: string) => void;
  readonly insertTextAtCursor: (text: string) => void;
  readonly insertChips: (chips: ReadonlyArray<V1ComposerChipInsertion>) => void;
  readonly getValue: () => string;
  readonly getContextRecords: () => import("@goat2/contracts-rs").ComposerContextRecord[];
  readonly setValue: (markdown: string, options?: { readonly focus?: "start" | "end" | false }) => void;
  readonly isCaretAtVisualEdge: (edge: "start" | "end") => boolean;
  readonly replaceTriggerWithChip: (trigger: V1ComposerTriggerMatch, chip: V1ComposerChipInsertion) => void;
  readonly replaceTriggerWithText: (trigger: V1ComposerTriggerMatch, text: string, options?: { readonly appendSpace?: boolean; readonly keepTriggerOpen?: boolean }) => void;
  readonly clearTrigger: (trigger: V1ComposerTriggerMatch) => void;
}

export declare function addComposerFolders(input: { readonly folders: ReadonlyArray<File>; readonly editor: V1ComposerEditorHandle | null | undefined; readonly remote?: boolean | undefined }): void;
export declare function notifyFileAttachmentsUnavailable(reason?: string | null): void;

/** TipTap rich composer editor component (W5-S1/W5-S2/W5-S3). */
export declare const V1ComposerEditor: import("react").ForwardRefExoticComponent<
  {
    readonly value: string;
    readonly placeholder: string;
    readonly ariaLabel?: string;
    readonly title?: string | undefined;
    readonly disabled?: boolean;
    readonly isRunning?: boolean;
    readonly enableInlineChips?: boolean;
    readonly largePastes?: ReadonlyArray<V1LargePasteChip>;
    readonly contextRecords?: ReadonlyArray<import("@goat2/contracts-rs").ComposerContextRecord>;
    readonly className?: string;
    readonly onChange: (nextValue: string) => void;
    readonly draftIdentity?: string | null | undefined;
    readonly draftChips?: V1ComposerDraftChips | undefined;
    readonly onDraftChipsChange?: ((chips: V1ComposerDraftChips) => void) | undefined;
    readonly onContextRecordsChange?: (records: ReadonlyArray<import("@goat2/contracts-rs").ComposerContextRecord>) => void;
    readonly onSubmit: (options?: { readonly alternateModifier?: boolean }) => void;
    readonly onHistoryNavigate?: (direction: "backward" | "forward") => boolean;
    readonly onStash?: () => boolean;
    readonly onLargePaste?: (pastedText: string) => void;
    readonly onRemoveLargePaste?: (id: string) => void;
    readonly onExpandLargePaste?: (id: string) => void;
    readonly onPasteFiles?: (files: ReadonlyArray<File>) => void;
    readonly onPasteFolders?: ((folders: ReadonlyArray<File>) => void) | undefined;
    readonly onTriggerEvent?: (event: V1ComposerTriggerEditorEvent) => void;
    readonly onEditorKeyDown?: (event: KeyboardEvent) => boolean;
  } & import("react").RefAttributes<V1ComposerEditorHandle>
>;

/** Floating composer trigger popover (@ / # / $ / /, W5-S2). */
export declare const V1ComposerTriggerMenu: ComponentType<{
  readonly open: boolean;
  readonly triggerKind: V1ComposerTriggerKind | null;
  readonly issueSearchAvailable?: boolean;
  readonly items: ReadonlyArray<V1ComposerTriggerItem>;
  readonly highlightedIndex: number;
  readonly isLoading: boolean;
  readonly emptyMessage: string;
  readonly errorText?: string | undefined;
  readonly onRetrySearch?: (() => void) | undefined;
  readonly onHighlightIndex: (index: number) => void;
  readonly onSelect: (item: V1ComposerTriggerItem) => void;
  readonly onDismiss: () => void;
  readonly anchorElement?: HTMLElement | null;
}>;

/** Unified composer trigger orchestration hook (@ / # / $ / /, W5-S2 + Web-S2/S3). */
export declare function useV1ComposerTriggers(input: {
  readonly cwd: string | null;
  readonly pullRequestCwd?: string | null;
  readonly remoteThread?: boolean;
  readonly pullRequestScope?:
    | { readonly kind: "local"; readonly cwd: string }
    | {
        readonly kind: "remote";
        readonly machine: string;
        readonly cwd: string | null;
        readonly machineRef?: import("@goat2/contracts-rs").MachineRef;
      }
    | { readonly kind: "none" };
  readonly threadId: string | null;
  readonly providers?: ReadonlyArray<import("@goat2/contracts-rs").ServerProviderEntry> | null;
  readonly sideChatAvailable: boolean;
  readonly canFork: boolean;
  readonly interactionModeEnabled?: boolean | undefined;
  readonly onInteractionModeChange?: ((mode: "default" | "plan") => void) | undefined;
  readonly suspended?: boolean;
  readonly editorRef: { readonly current: V1ComposerEditorHandle | null };
  readonly onOpenModelPicker?: () => void;
  readonly onForkThread?: () => void;
  readonly onOpenComputerUseSettings?: (settingsAction?: string) => void;
  readonly onOpenStatusSheet?: (snapshot: {
    readonly providerModel: string;
    readonly machine: string;
    readonly workspace: string;
    readonly contextUsage: string;
  }) => void;
  readonly providerDriver?: string | null;
  readonly providerSkills?: ReadonlyArray<V1ProviderSkill> | null;
  readonly providerSlashCommands?: ReadonlyArray<V1ProviderSlashCommand> | null;
  readonly compactSlashCommandAvailable?: boolean;
  readonly deliveredBuiltInSkills?: ReadonlyArray<string> | null;
}): {
  readonly open: boolean;
  readonly issueSearchAvailable: boolean;
  readonly trigger: V1ComposerTriggerMatch | null;
  readonly items: ReadonlyArray<V1ComposerTriggerItem>;
  readonly highlightedIndex: number;
  readonly setHighlightedIndex: (index: number) => void;
  readonly isLoading: boolean;
  readonly emptyMessage: string;
  readonly errorText?: string | undefined;
  readonly onRetrySearch?: (() => void) | undefined;
  readonly onTriggerEvent: (event: V1ComposerTriggerEditorEvent) => void;
  readonly onEditorKeyDown: (event: KeyboardEvent) => boolean;
  readonly selectItem: (item: V1ComposerTriggerItem) => void;
  readonly dismiss: () => void;
};

export declare function useV1ProviderCommands(entry: import("@goat2/contracts-rs").ServerProviderEntry | undefined, cwd: string | null): {
  readonly commands: ReadonlyArray<V1ProviderSlashCommand>;
  readonly skills: ReadonlyArray<V1ProviderSkill>;
  readonly refresh: () => void;
};

/** Prompt Stash badge, drawer menu, and footer stash button (W5-S1). */
export declare const V1ComposerStashBadge: ComponentType<{
  readonly count: number;
  readonly menuOpen: boolean;
  readonly onToggleMenu: () => void;
}>;
export declare const V1ComposerStashMenu: ComponentType<{
  readonly entries: ReadonlyArray<V1PromptStashEntry>;
  readonly shortcutLabel: string;
  readonly onRestore: (entry: V1PromptStashEntry) => void;
  readonly onDelete: (entry: V1PromptStashEntry) => void;
  readonly onClose: () => void;
}>;

/** Unified thread composer state hook (draft persistence, large pastes, ArrowUp/Down history, Prompt Stash; W5-S1). */
export declare function useV1ThreadComposerState(input: {
  readonly threadId: string | null;
  readonly draftKey?: string | null;
  readonly sideChatDraft?: {
    readonly draft: string;
    readonly setDraft: (update: string | ((current: string) => string)) => void;
  } | null;
  readonly timelinePrompts?: ReadonlyArray<string>;
  readonly editorRef: { readonly current: V1ComposerEditorHandle | null };
  readonly suspended?: boolean;
}): {
  readonly draft: string;
  readonly setDraft: (update: string | ((current: string) => string)) => void;
  readonly largePastes: ReadonlyArray<V1LargePasteChip>;
  readonly setLargePastes: (next: ReadonlyArray<V1LargePasteChip>) => void;
  readonly contextRecords: ReadonlyArray<import("@goat2/contracts-rs").ComposerContextRecord>;
  readonly draftChips?: V1ComposerDraftChips | undefined;
  readonly setDraftChips: (chips: V1ComposerDraftChips) => void;
  readonly setContextRecords: (next: ReadonlyArray<import("@goat2/contracts-rs").ComposerContextRecord>) => void;
  readonly hasContent: boolean;
  readonly handleLargePaste: (pastedText: string) => void;
  readonly removeLargePaste: (chipId: string) => void;
  readonly expandLargePaste: (chipId: string) => void;
  readonly buildSubmitPayload: (textOverride?: string) => string;
  readonly snapshotForSend: () => {
    readonly text: string;
    readonly largePastes: ReadonlyArray<V1LargePasteChip>;
    readonly contextRecords: ReadonlyArray<import("@goat2/contracts-rs").ComposerContextRecord>;
  };
  readonly restoreAfterFailedSend: (snapshot: {
    readonly text: string;
    readonly largePastes: ReadonlyArray<V1LargePasteChip>;
    readonly contextRecords?: ReadonlyArray<import("@goat2/contracts-rs").ComposerContextRecord>;
  }) => void;
  readonly clearAfterSend: (sentText: string, sentPastes?: ReadonlyArray<V1LargePasteChip>) => void;
  readonly recordSent: (prompt: string) => void;
  readonly navigateHistory: (direction: "backward" | "forward") => boolean;
  readonly stashEntries: ReadonlyArray<V1PromptStashEntry>;
  readonly stashMenuOpen: boolean;
  readonly setStashMenuOpen: (open: boolean | ((prev: boolean) => boolean)) => void;
  readonly stashShortcutLabel: string;
  readonly stashCurrentDraft: () => boolean;
  readonly restoreStashEntry: (entry: V1PromptStashEntry) => void;
  readonly deleteStashEntry: (entry: V1PromptStashEntry) => void;
};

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
  readonly face: { readonly shape: string; readonly color: string };
  readonly main: boolean;
  readonly size: number;
  readonly place: "rail" | "list" | "header";
  readonly card: import("@goat2/contracts-rs").ThreadCard | null;
  readonly workers: ReadonlyArray<import("@goat2/contracts-rs").ThreadCard>;
  readonly waitingCount: number;
  readonly reading?: boolean;
  readonly title?: string;
}>;
/** A face in a given state with v1's drawing and motion (face gallery, new-bot preview). */
export declare const V1BotFaceAt: ComponentType<{
  readonly shape: string;
  readonly color: string;
  readonly main: boolean;
  readonly size: number;
  readonly place: "rail" | "list" | "header";
  readonly state: "idle" | "reading" | "working" | "waiting" | "failed" | "finished" | "sleeping";
  readonly title?: string | undefined;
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
  readonly controlPlane?: import("../../../fleet/fleetControlMeta.ts").HostControlPlaneMetadata | null | undefined;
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
}>;
/** Settings › Storage (Neon W8): v1 storage sections + mounted P5-U2 disk usage, worktree rules, and cleanup preview. */
export declare const StorageSettingsScreen: ComponentType<{
  readonly diskUsageSection?: ReactNode;
  readonly renderWorktreeSection?: (leadingRow: ReactNode) => ReactNode;
  readonly previewPanel?: ReactNode;
}>;
/** Worktree cleanup adapter for the lifted v1 notice and storage panel. */
export interface CleanupPortShape {
  readonly watch: (cb: (feed: { readonly ready: boolean; readonly report: import("../../../host/wire.ts").StorageCleanupReport | null }) => void) => () => void;
  readonly respond: (input: { previewId: string; response: "seen" | "confirm" }) => Promise<void>;
}
export declare function installCleanupPort(port: CleanupPortShape | null): void;
/** P5-U: feeds the snooze menu and Settings > General snooze rows from the host's settings (C5-32); returns the disconnect. */
export declare function connectSnoozeSettings(client: import("../../../host/client.ts").HostClient): () => void;
export declare function installStorageCleanupSettingsWrite(write: ((patch: import("../../../host/wire.ts").StorageCleanupSettingsPatch) => Promise<void>) | null): void;
export declare function installWorkspaceRestorePort(port: {
  status(threadId: string): Promise<import("../../../host/wire.ts").CommandResult>;
  restore(threadId: string, mode: import("@goat2/contracts-rs").WorkspaceRestoreMode): Promise<import("../../../host/wire.ts").CommandResult>;
  isOpen?: () => boolean;
  subscribeOpen?: (listener: () => void) => () => void;
} | null): void;
export declare const WorkspaceRestoreBanner: ComponentType<{ threadId: string; worktreePath: string; runKey: string }>;
export declare const V1WorktreeCleanupNotice: ComponentType;
export declare const V1WorktreeCleanupPreviewPanel: ComponentType;
export declare const V1WorktreeSettingsSection: ComponentType<{ readonly leadingRow?: ReactNode }>;

export declare function installDiskUsagePort(port: { watch: (cb: (status: import("../../../host/hostStatus").HostStatus | null) => void) => () => void } | null): void;
export declare const V1DiskUsageSection: ComponentType;
export declare const V1DiskPressureNotificationCoordinator: ComponentType;
export declare const V1WorktreeTableSection: ComponentType;

// P3-G / S12: Forge GitActionsControl, Thread PR chip, and Pull Requests right-panel tab openers.
export declare function useForgeCapability(client: import("../../../host/client.ts").HostClient | null): boolean;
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
export type CuaLocale = import("../../../i18n/index.ts").WebLocale;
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
  readonly client: Pick<import("../../../host/client.ts").HostClient, "command">;
  readonly receipt: import("../../../host/wire.ts").ThreadDeleteReceipt;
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
  client: Pick<import("../../../host/client.ts").HostClient, "command">,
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
export declare function syncHostAgentCursorSettings(client: import("../../../host/client.ts").HostClient | null | undefined, settings: Partial<import("@goat2/contracts-rs").HostSettings> | null): AgentCursorSettings;
export declare function getHostAgentCursorSettings(client: import("../../../host/client.ts").HostClient): AgentCursorSettings;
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
export declare function noteBrowserOwner(event: import("../../../host/client.ts").BrowserOwnerEvent): void;
export declare function notePersonInput(threadId: string, runtimeTabId: string, controller: string): void;
/** Test reset of the person holds. */
export declare function reloadPersonHoldsForTests(): void;
/** Machines with an update still to apply, or null before the first confirmed answer (updates/updateEverything.logic.ts). */
export declare function countFleetUpdateMachines(
  check: import("../../../host/fleetUpdateRpc.ts").FleetUpdateCheckResult | null,
  rowProgress: import("./updates/updateEverything.logic.ts").RowProgressMap,
): number | null;
/** v1's useNavigate for GOAT 2 components that open a v1 route; the GOAT 2 frame receives it through setV1Navigator. */
export declare function useV1Navigate(): (options: { readonly to: string }) => Promise<void>;

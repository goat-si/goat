/// <reference types="vite/client" />

export type DesktopFileManagerRevealKind = "finder" | "file-explorer" | "files";
export type DesktopPowerSaveBlockMode = "prevent-app-suspension" | "prevent-display-sleep";

export interface DesktopOpenInEditorInput {
  readonly path: string;
  readonly editor: string;
  readonly line?: number;
  readonly col?: number;
  readonly projectRoot?: string;
  readonly reveal?: boolean;
}

export interface DesktopAvailableEditorsSnapshot {
  readonly editors: readonly string[];
  readonly revealKind: DesktopFileManagerRevealKind | null;
}

export interface DesktopThreadDeepLink {
  readonly kind: "thread";
  readonly threadId: string;
  /** The machine (mesh node id) the linked thread lives on; absent for this machine's thread (#5665). */
  readonly machineId?: string;
  /** A right panel tab a popout handed over with its thread (rightPanel/panelHandoff.ts). */
  readonly panelTab?: string;
  readonly url: string;
}

/** #5621: `goat2://settings[/<page>]` (the app's own scheme): Settings at `path` ("/settings" or "/settings/<page>..."). */
export interface DesktopSettingsDeepLink {
  readonly kind: "settings";
  readonly path: string;
  readonly url: string;
}

export type DesktopDeepLink = DesktopThreadDeepLink | DesktopSettingsDeepLink;

/** P15: a thread the desktop app can show in its own window (apps/desktop/src/window/threadPopoutWindow.ts). */
export interface DesktopThreadPopoutRef {
  readonly threadId: string;
  /** The machine (mesh node id) of a remote thread; null for a thread on this machine. */
  readonly machineId: string | null;
}
export type DesktopThreadPopoutOpenResult =
  | { readonly ok: true; readonly focused: boolean }
  | { readonly ok: false; readonly reason: "limit"; readonly limit: number }
  | { readonly ok: false; readonly reason: "unavailable" };
export interface DesktopThreadPopoutsBridge {
  /** Opens the thread in its own window, or focuses the window it already has. */
  open(request: DesktopThreadPopoutRef & { readonly bounds?: { readonly x?: number; readonly y?: number; readonly width: number; readonly height: number } }): Promise<DesktopThreadPopoutOpenResult>;
  close(ref: DesktopThreadPopoutRef): Promise<{ readonly closed: boolean }>;
  /** Closes the thread's popout, if any, and shows the thread in the main window. keepOpen leaves the popout as it is, and
   * panelTab is the right panel tab the main window opens with the thread. */
  dock(ref: DesktopThreadPopoutRef & { readonly keepOpen?: true; readonly panelTab?: string }): Promise<{ readonly closed: boolean }>;
  list(): Promise<DesktopThreadPopoutRef[]>;
  /** A popout closed (docked back, closed, or gone with its window); the main window takes over its outbox. */
  onClosed?(listener: (ref: DesktopThreadPopoutRef) => void): () => void;
}

export interface DesktopPermissionGuideTarget {
  readonly bundlePath?: string;
  readonly name?: string;
  /** The running GOAT 2 app itself, for permissions GOAT 2 uses directly (SnapShot's screencapture). */
  readonly self?: true;
}

export type DesktopUpdateChannel = "latest" | "nightly" | "dev";
export type DesktopUpdateInstallPolicy = "restart-when-idle" | "install-on-quit" | "paused";

export interface DesktopUpdateReleaseNote {
  readonly version: string;
  readonly items: readonly string[];
  readonly totalItems: number;
  readonly intro?: string;
  readonly stats?: string;
  readonly releasedAt?: string;
}

export interface DesktopPendingUpdate {
  readonly version: string;
  readonly channel: DesktopUpdateChannel;
  readonly downloadedAt: string;
}

export type DesktopUpdateStatus =
  | "disabled"
  | "idle"
  | "checking"
  | "up-to-date"
  | "up_to_date"
  | "available"
  | "downloading"
  | "staging"
  | "ready"
  | "downloaded"
  | "restarting_confirm_active"
  | "restarting_stopping_work"
  | "restarting_swapping"
  | "relaunching"
  | "error"
  | "error_retryable"
  | "error_permission"
  | "error_disk_space"
  | "error_translocated_or_readonly"
  | "timeout_stalled"
  | "unlinked_bundle_restart_required";

export type DesktopUpdateStagingSubPhase =
  | "mounting"
  | "extracting"
  | "verifying_signature"
  | "preplacing"
  | "cleaning";

export interface DesktopUpdateProgress {
  readonly percent: number | null;
  readonly transferredBytes?: number;
  readonly totalBytes?: number;
  readonly bytesPerSecond?: number;
}

export interface DesktopUpdateRestartPhase {
  readonly attemptId: string;
  readonly startedAtMs: number;
  readonly deadlineMs: number;
  readonly activeWorkCount: number | null;
  readonly activeWorkLabel?: string;
  readonly stoppingStep?: "pausing_runs" | "flushing_threads" | "closing_helpers" | "swapping";
  readonly preStaged: boolean;
  readonly stalled?: boolean;
  /** Confirmation only: the running host is proven to work with the new app, so "app only" may be chosen. */
  readonly uiOnlyAvailable?: boolean;
}

/** The attached goat2-host is older than the one this app ships and must restart to catch up. */
export interface DesktopHostCoreState {
  readonly runningVersion: string;
  readonly shippedVersion: string;
  readonly replaceQueued: boolean;
  readonly busyThreads: number | null;
}

export type RestartHostResult =
  | { readonly kind: "replaced" }
  | { readonly kind: "busy"; readonly busyThreads: number }
  | { readonly kind: "refused"; readonly reason: string };

export interface DesktopUpdateErrorDetail {
  readonly context: "check" | "download" | "stage" | "restart" | "environment";
  readonly code: string | null;
  readonly message: string;
  readonly requiredBytes?: number;
  readonly availableBytes?: number;
  readonly logPath?: string;
  readonly manualDownloadVersion?: string;
}

export interface AppliedDesktopUpdateInfo {
  readonly fromVersion: string;
  readonly targetVersion: string;
  readonly releaseNotes: readonly DesktopUpdateReleaseNote[];
}

export interface ConfirmUpdateWorkspaceResult {
  readonly confirmed: boolean;
  readonly appliedUpdate?: AppliedDesktopUpdateInfo;
}

export interface ReadyUpdateTarget {
  readonly epoch: string;
  readonly seq: number;
  readonly version: string;
}

export interface DesktopUpdateInstallRequest {
  readonly expectedReady?: ReadyUpdateTarget;
  readonly mode?: "interactive" | "force" | "when-work-finishes" | "ui-only" | "cancel";
  readonly attemptId?: string;
}

export interface UpdateMenuResult {
  readonly deadline: number;
  readonly title: string;
  readonly message: string;
  readonly detail?: string;
  readonly warning: boolean;
  readonly ready?: ReadyUpdateTarget;
  readonly download?: { epoch: string; seq: number };
  acknowledge(stage: "claim" | "shown"): Promise<boolean>;
}

export interface DesktopUpdateState {
  readonly epoch?: string;
  readonly seq?: number;
  readonly installPolicy: DesktopUpdateInstallPolicy;
  readonly pendingUpdate: DesktopPendingUpdate | null;
  readonly recoveryStatus: "restoring" | "needs-network" | null;
  readonly hostArch: string;
  readonly appArch: string;
  readonly runningUnderArm64Translation: boolean;
  readonly notAppliedVersion?: string;
  /**
   * The last update that did not install on Windows (#4262): the installer's exit code and the folder its message
   * names, or (installerExitCode null) the update helper's exit code and reason, with the process that kept the
   * install folder busy or its error.
   */
  readonly lastInstallFailure?: {
    readonly version: string;
    readonly installerExitCode: number | null;
    readonly folder: string | null;
    readonly helperExitCode?: number;
    readonly reason?: string;
    readonly blocker?: string;
    readonly detail?: string;
  };
  readonly installationNotice?: string;
  readonly enabled: boolean;
  readonly status: DesktopUpdateStatus;
  readonly channel: DesktopUpdateChannel;
  readonly currentVersion: string;
  readonly availableVersion: string | null;
  readonly downloadedVersion: string | null;
  readonly stagedVersion?: string | null;
  readonly stagingPhase?: DesktopUpdateStagingSubPhase | null;
  readonly preStaged?: boolean;
  readonly progress?: DesktopUpdateProgress | null;
  readonly restart?: DesktopUpdateRestartPhase | null;
  readonly errorDetail?: DesktopUpdateErrorDetail | null;
  readonly lastAppliedUpdate?: AppliedDesktopUpdateInfo;
  readonly hostCore?: DesktopHostCoreState | null;
  readonly releaseNotes: readonly DesktopUpdateReleaseNote[];
  readonly omittedReleaseCount: number;
  readonly downloadPercent: number | null;
  readonly checkedAt: string | null;
  readonly message: string | null;
  readonly errorContext: "check" | "download" | "install" | null;
  readonly canRetry: boolean;
  readonly pendingRestartWorkCount?: number | null;
  readonly pendingRestartReason: "running-work" | "busy" | "unknown" | "paused" | null;
}

export interface UpdateActionResult {
  readonly accepted: boolean;
  readonly completed: boolean;
  readonly state: DesktopUpdateState;
}

export interface DesktopTrayThread {
  readonly threadId: string;
  readonly title: string;
  readonly project: string | null;
  readonly status?: "needs_you" | "running" | "idle";
  readonly machine?: string;
}

export interface DesktopTrayComputerUse {
  readonly threadCount: number;
  readonly appCount?: number;
}

export interface DesktopTrayBot {
  readonly botId: string;
  readonly threadId: string;
  readonly name: string;
  readonly role: "main" | "member";
  readonly pinned?: boolean;
  /** The machine the bot runs on when it is not this one (the Pool's main bot on another desktop). */
  readonly machine?: string;
}

export interface DesktopTrayMenuPayload {
  readonly needsYou: number;
  readonly running: number;
  readonly recentThreads: DesktopTrayThread[];
  readonly computerUse?: DesktopTrayComputerUse | null;
  readonly bots?: DesktopTrayBot[];
  /** The Pool's failover line (W2-Pool Step 3), worded in the UI language. */
  readonly poolNotice?: string;
}

export type DesktopSnapShotMode = "interactive" | "window" | "display" | "rect";

export type DesktopSnapShotCaptureMode = "interactive" | "window";

export type DesktopScreenRecordingAccessStatus =
  | "granted"
  | "denied"
  | "restricted"
  | "not-determined"
  | "unknown";

export type DesktopSnapShotErrorCode =
  | "UNSUPPORTED_PLATFORM"
  | "SCREEN_RECORDING_PERMISSION_DENIED"
  | "CAPTURE_CANCELLED"
  | "CAPTURE_TIMEOUT"
  | "CAPTURE_FAILED"
  | "CAPTURE_EMPTY"
  | "CAPTURE_INVALID_PNG"
  | "INVALID_OPTIONS"
  | "MODE_NOT_ALLOWED"
  | "CAPTURE_BUSY";

export interface DesktopSnapShotRect {
  readonly x: number;
  readonly y: number;
  readonly width: number;
  readonly height: number;
}

export interface DesktopSnapShotOptions {
  readonly mode: DesktopSnapShotMode;
  readonly displayIndex?: number;
  readonly windowId?: number;
  readonly rect?: DesktopSnapShotRect;
  readonly includeShadow?: boolean;
  readonly timeoutMs?: number;
  readonly includeContext?: boolean;
}

export interface DesktopSnapShotContext {
  readonly appName?: string;
  readonly windowTitle?: string;
  readonly bundleId?: string;
  readonly accessibilitySummary?: string;
  readonly capturedAt: string;
}

export type DesktopSnapShotCaptureResult =
  | {
      readonly ok: true;
      readonly mimeType: "image/png";
      readonly mode: DesktopSnapShotMode;
      readonly byteLength: number;
      readonly base64: string;
      readonly context?: DesktopSnapShotContext;
    }
  | {
      readonly ok: false;
      readonly code: DesktopSnapShotErrorCode;
      readonly message: string;
      readonly accessStatus?: DesktopScreenRecordingAccessStatus;
    };

export interface DesktopSnapShotSettings {
  readonly enabled: boolean;
  readonly shortcut: string;
  readonly includeAccessibility: boolean;
  readonly defaultMode: DesktopSnapShotCaptureMode;
  readonly playSound: boolean;
}

export interface DesktopSnapShotSettingsPatch {
  readonly enabled?: boolean;
  readonly shortcut?: string;
  readonly includeAccessibility?: boolean;
  readonly defaultMode?: DesktopSnapShotCaptureMode;
  readonly playSound?: boolean;
}

export interface DesktopSnapShotState {
  readonly supported: boolean;
  readonly platform: string;
  readonly unsupportedReason: string | null;
  readonly screenRecordingStatus: DesktopScreenRecordingAccessStatus;
  readonly accessibilityGranted: boolean;
  readonly shortcutRegistered: boolean;
  readonly shortcutError: string | null;
  readonly capturing: boolean;
  readonly settings: DesktopSnapShotSettings;
}

export type DesktopSnapShotTriggerSource = "shortcut" | "composer";

export type DesktopSnapShotEvent =
  | {
      readonly type: "capturing";
      readonly source: DesktopSnapShotTriggerSource;
      readonly mode: DesktopSnapShotMode;
    }
  | {
      readonly type: "captured";
      readonly source: DesktopSnapShotTriggerSource;
      readonly result: Extract<DesktopSnapShotCaptureResult, { readonly ok: true }>;
    }
  | {
      readonly type: "cancelled";
      readonly source: DesktopSnapShotTriggerSource;
    }
  | {
      readonly type: "error";
      readonly source: DesktopSnapShotTriggerSource;
      readonly code: DesktopSnapShotErrorCode;
      readonly message: string;
      readonly accessStatus?: DesktopScreenRecordingAccessStatus;
    }
  | {
      readonly type: "state";
      readonly state: DesktopSnapShotState;
    };

export type DesktopTrayAction =
  | { readonly kind: "inbox" | "new-thread" | "stop-all-computer-use" }
  | { readonly kind: "open-thread"; readonly threadId: string }
  | { readonly kind: "open-bot"; readonly botId: string; readonly threadId: string };

/** Perf-R1: view changes reported to the desktop app's idle memory reclaim (apps/desktop/src/window/idleMemoryReclaim.ts). */
export type DesktopRendererActivity = "thread-switch" | "panel-close" | "stream-busy" | "stream-idle";

/** A desktop document viewer report: `message` is the viewer's own report, read with readDocViewerReport. */
export interface DesktopDocViewerEvent {
  readonly url: string;
  readonly message: unknown;
}

/**
 * The Files panel document viewer on the memory-only isolated session (apps/desktop/src/security/docViewerIsolation.ts).
 * open() registers a prepared viewer document for this window and answers its goat2-doc-viewer:// URL, or null when this
 * window cannot host the isolated <webview> (thread popouts); given only to a page main trusts.
 */
export interface DesktopDocViewerBridge {
  open(document: string): Promise<string | null>;
  close(url: string): Promise<void>;
  onEvent(listener: (event: DesktopDocViewerEvent) => void): () => void;
}

export interface Goat2DesktopBridge {
  /** Perf-R1: tells main this page released a view or a stream changed state; given only to a page main trusts. */
  noteRendererActivity?(kind: DesktopRendererActivity): void;
  /**
   * Calls `listener` right before main collects this page's garbage; main waits briefly for the returned promise. Given
   * only to a page main trusts. Returns the unsubscribe function.
   */
  onMemoryFlushRequest?(listener: () => void | Promise<void>): () => void;
  setSecretCapture?: (active: boolean, token: string) => Promise<{ applied: boolean }>;
  /** Copies dictated text to the macOS clipboard with the nspasteboard Transient/Concealed/AutoGenerated markers. */
  voiceStealthClipboardWrite?: (request: {
    readonly text: string;
  }) => Promise<{
    readonly written: boolean;
    readonly markersApplied: readonly string[];
    readonly stealthSupported: boolean;
  }>;
  /** P15: thread popout windows; given only to a page main trusts. */
  readonly threadPopouts?: DesktopThreadPopoutsBridge;
  /** The isolated Files panel document viewer; given only to a page main trusts. */
  readonly docViewer?: DesktopDocViewerBridge;
  /** The pages of GOAT Apps in views of their own (apps/desktop/src/appPages); given only to a page main trusts. */
  readonly appPages?: {
    readonly open: (request: { readonly page: string; readonly app: string; readonly name: string; readonly thread: string | null; readonly url: string; readonly allowForms: boolean; readonly dark: boolean }) => Promise<boolean>;
    readonly close: (page: string) => void;
    readonly place: (place: { readonly page: string; readonly rect: { readonly x: number; readonly y: number; readonly width: number; readonly height: number }; readonly free: boolean; readonly keyboard: boolean; readonly back?: boolean }) => void;
    readonly finish: (page: string, finishing: boolean) => void;
    readonly scheme: (page: string, dark: boolean) => void;
    readonly tabIn: (page: string, backward: boolean) => void;
    readonly tabOn: (page: string, backward: boolean) => void;
    readonly onEvent: (listener: (event: { readonly page: string; readonly type: "load" | "gone" | "focus" | "stepStarts" | "stepEnds" | "personActs" } | { readonly page: string; readonly type: "tabOut"; readonly backward: boolean } | { readonly page: string; readonly type: "picture"; readonly picture: string | null }) => void) => () => void;
  };
  readonly platform: string;
  openPermissionGuide?(pane: "screen-recording" | "accessibility", target?: DesktopPermissionGuideTarget): Promise<boolean>;
  openSystemSettings?(pane: "screen-recording" | "accessibility" | "input-monitoring" | "full-disk-access" | "microphone" | "notifications" | "automation", target?: DesktopPermissionGuideTarget): Promise<boolean>;
  /** Settings Allow (macOS): the computer use helper raises macOS's own prompt, adding its switch to System Settings. */
  requestComputerUsePermission?(): Promise<unknown>;
  closePermissionGuide?(): Promise<boolean>;
  revealWindow(): Promise<void>;
  setNotificationBadge(badge: { count: number; image: string | null }): Promise<void>;
  /** N-2: main-process OS notifications (desktop builds with the notification service). */
  showNotification?(request: {
    id: string;
    title: string;
    body?: string | undefined;
    silent?: boolean | undefined;
    requireInteraction?: boolean | undefined;
    threadId: string;
    ask?: boolean | undefined;
  }): Promise<boolean>;
  closeNotification?(id: string): Promise<void>;
  dismissNotifications?(threadId: string, kind: "ask" | "other"): Promise<number>;
  onNotificationClick?(listener: (click: { id: string; threadId: string }) => void): () => void;
  /** N-3: what the OS allows for GOAT's notifications (parse with notifications/osNotificationStatus.ts). */
  getNotificationStatus?(): Promise<unknown>;
  /** N-3: opens the OS notification settings; false when none could be opened. */
  openNotificationSettings?(): Promise<boolean>;
  /** Discussion #2667: read/write packaged desktop "Open at login" OS registration. */
  getLoginItemState?(): Promise<unknown>;
  setLoginItemEnabled?(enabled: boolean): Promise<unknown>;
  /** Linux: whether this run has Chromium's sandbox (parse with settings/chromiumSandboxStatus.ts); null elsewhere. */
  getChromiumSandboxStatus?(): Promise<unknown>;
  openExternal?(url: string): Promise<boolean>;
  getPrimaryPasteEnabled?(): boolean;
  getSystemLocale?(): string | null;
  setTrayMenu?(payload: DesktopTrayMenuPayload): void;
  setUiStrings?(payload: { locale: string; strings: Record<string, string> }): void;
  onTrayAction?(listener: (action: DesktopTrayAction) => void): () => void;
  /** A menu action, or a chord the desktop forwarded out of a focused web page (preload.cts onMenuAction). */
  onMenuAction?(listener: (action: string) => void): () => void;
  /** View > Zoom In, Zoom Out or Actual Size: true when the page zoomed its own panel tab, else the window zooms. */
  onZoomRequest?(listener: (direction: "in" | "out" | "reset") => boolean): () => void;
  readonly preview?: import("../../desktop/src/preview/previewContracts.ts").DesktopPreviewBridge;
  /** Unified point-to-point MessagePort RPC bridge exposed only to trusted desktop windows. */
  readonly rpc?: {
    call<T = unknown>(method: string, params?: unknown): Promise<T>;
    subscribe(topic: string, listener: (payload: unknown) => void): () => void;
    isConnected(): boolean;
  };
  getAvailableEditors?(): Promise<DesktopAvailableEditorsSnapshot>;
  openInEditor?(input: DesktopOpenInEditorInput): Promise<void>;
  revealInFinder?(path: string): Promise<void>;
  /** Called when the app wrote a download the person saved; returns the unsubscribe. */
  onDownloadSaved?(listener: (saved: { readonly url: string; readonly path: string }) => void): () => void;
  pickFolder?(options?: { readonly initialPath?: string }): Promise<string | null>;
  pickFolders?(options?: { readonly initialPath?: string }): Promise<string[]>;
  cloneRepository?(input: {
    readonly url: string;
    readonly destination: string;
    readonly protocol: "https" | "ssh";
  }): Promise<{ readonly ok: true; readonly cwd: string } | { readonly ok: false; readonly error: string }>;
  getPathForFile?(file: File): string;
  startFileDrag?(path: string): Promise<boolean>;
  setPowerSaveBlock?(key: string, mode: DesktopPowerSaveBlockMode | null): Promise<void>;
  onDeepLink?(listener: (event: DesktopDeepLink) => void): () => void;
  onSystemWake?(listener: (event: { reason: "suspend" | "resume" | "unlock-screen"; asleepMs: number | null }) => void): () => void;
  onTrackpadScrollEnd?(listener: () => void): () => void;
  /** macOS native full screen (it hides the traffic lights); main pushes each change. Trusted pages only. */
  getWindowFullscreenState?(): boolean;
  onWindowFullscreenStateChange?(listener: (fullscreen: boolean) => void): () => void;
  /** Where the macOS traffic lights end, in window points, for this macOS generation; null off macOS. */
  getMacosTitlebarMetrics?(): {
    readonly generation: "sequoia" | "tahoe";
    readonly buttonsRightEdge: number;
  } | null;
  onOpenFile?(listener: (filePath: string) => void): () => void;
  onUpdateMenu?(listener: (result: UpdateMenuResult) => void): () => void;
  getUpdateState?(): Promise<DesktopUpdateState>;
  /** GOAT beside the app an agent holds in front (macOS). */
  getAutoStage?(): Promise<{ readonly supported: boolean; readonly enabled: boolean }>;
  setAutoStage?(enabled: boolean): Promise<{ readonly supported: boolean; readonly enabled: boolean }>;
  getUpdateReadySnooze?(): Promise<{ readonly version: string; readonly untilMs: number } | null>;
  snoozeUpdateReady?(version: string): Promise<{ readonly version: string; readonly untilMs: number } | null>;
  onUpdateReadySnooze?(listener: (state: { readonly version: string; readonly untilMs: number } | null) => void): () => void;
  setUpdateChannel?(channel: DesktopUpdateChannel): Promise<DesktopUpdateState>;
  setInstallPolicy?(policy: DesktopUpdateInstallPolicy): Promise<DesktopUpdateState>;
  checkForUpdate?(): Promise<{ readonly checked: boolean; readonly state: DesktopUpdateState }>;
  downloadUpdate?(): Promise<UpdateActionResult>;
  installUpdate?(request?: DesktopUpdateInstallRequest): Promise<UpdateActionResult>;
  forceQuitAndRelaunchUpdate?(): Promise<UpdateActionResult>;
  openUpdateLog?(): Promise<boolean>;
  /** "Restart host now". Without force a host with running work is only reported as busy. */
  restartHostCore?(force: boolean): Promise<RestartHostResult>;
  dismissPostUpdateNotice?(): Promise<DesktopUpdateState>;
  /** The workspace mounted after an update applied (GOAT 1 #3992). Clears the install record and returns applied metadata. */
  confirmUpdateWorkspace?(): Promise<ConfirmUpdateWorkspaceResult | boolean>;
  onUpdateState?(listener: (state: DesktopUpdateState) => void): () => void;
  captureMacSnapShot?(options: DesktopSnapShotOptions): Promise<DesktopSnapShotCaptureResult>;
  setStageModeTiling?(preset: "split-left" | "split-right" | "focus-stage" | "restore"): Promise<{
    readonly active: boolean;
    readonly preset: "split-left" | "split-right" | "focus-stage" | "restore" | null;
    readonly applied: boolean;
    readonly reason?: "fullscreen" | "no_window" | "invalid_preset";
  }>;
  getStageModeTilingState?(): Promise<{
    readonly active: boolean;
    readonly preset: "split-left" | "split-right" | "focus-stage" | "restore" | null;
    readonly applied: boolean;
    readonly reason?: "fullscreen" | "no_window" | "invalid_preset";
  }>;
  getSnapShotState?(): Promise<DesktopSnapShotState>;
  updateSnapShotSettings?(patch: DesktopSnapShotSettingsPatch): Promise<DesktopSnapShotState>;
  onSnapShotEvent?(listener: (event: DesktopSnapShotEvent) => void): () => void;
}

declare global {
  interface Window {
    goat2Desktop?: Goat2DesktopBridge;
  }
  interface ImportMetaEnv {
    readonly VITE_GOAT2_MODE?: string;
    readonly VITE_GOAT2_COMMIT?: string;
    readonly VITE_GOAT2_HOSTED?: string;
    readonly VITE_GOAT2_CHANNEL?: string;
    readonly VITE_GOAT2_BUILT_AT?: string;
    readonly VITE_GOAT2_RELEASE_TAG?: string;
  }
}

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
  readonly url: string;
}

export interface DesktopPermissionGuideTarget {
  readonly bundlePath?: string;
  readonly name?: string;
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

export interface DesktopUpdateState {
  readonly installPolicy: DesktopUpdateInstallPolicy;
  readonly pendingUpdate: DesktopPendingUpdate | null;
  readonly recoveryStatus: "restoring" | "needs-network" | null;
  readonly hostArch: string;
  readonly appArch: string;
  readonly runningUnderArm64Translation: boolean;
  readonly notAppliedVersion?: string;
  readonly installationNotice?: string;
  readonly enabled: boolean;
  readonly status:
    | "disabled"
    | "idle"
    | "checking"
    | "up-to-date"
    | "available"
    | "downloading"
    | "downloaded"
    | "error";
  readonly channel: DesktopUpdateChannel;
  readonly currentVersion: string;
  readonly availableVersion: string | null;
  readonly downloadedVersion: string | null;
  readonly releaseNotes: readonly DesktopUpdateReleaseNote[];
  readonly omittedReleaseCount: number;
  readonly downloadPercent: number | null;
  readonly checkedAt: string | null;
  readonly message: string | null;
  readonly errorContext: "check" | "download" | "install" | null;
  readonly canRetry: boolean;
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
}

export interface DesktopTrayMenuPayload {
  readonly needsYou: number;
  readonly running: number;
  readonly recentThreads: DesktopTrayThread[];
  readonly computerUse?: DesktopTrayComputerUse | null;
  readonly bots?: DesktopTrayBot[];
}

export type DesktopTrayAction =
  | { readonly kind: "inbox" | "new-thread" | "stop-all-computer-use" }
  | { readonly kind: "open-thread"; readonly threadId: string }
  | { readonly kind: "open-bot"; readonly botId: string; readonly threadId: string };

export interface Goat2DesktopBridge {
  readonly platform: string;
  openPermissionGuide?(pane: "screen-recording" | "accessibility", target?: DesktopPermissionGuideTarget): Promise<boolean>;
  openSystemSettings?(pane: "screen-recording" | "accessibility" | "input-monitoring" | "full-disk-access" | "microphone" | "notifications" | "automation", target?: DesktopPermissionGuideTarget): Promise<boolean>;
  closePermissionGuide?(): Promise<boolean>;
  revealWindow(): Promise<void>;
  setNotificationBadge(badge: { count: number; image: string | null }): Promise<void>;
  setTrayMenu?(payload: DesktopTrayMenuPayload): void;
  onTrayAction?(listener: (action: DesktopTrayAction) => void): () => void;
  readonly preview?: import("../../desktop/src/preview/previewContracts.ts").DesktopPreviewBridge;
  getAvailableEditors?(): Promise<DesktopAvailableEditorsSnapshot>;
  openInEditor?(input: DesktopOpenInEditorInput): Promise<void>;
  revealInFinder?(path: string): Promise<void>;
  pickFolder?(options?: { readonly initialPath?: string }): Promise<string | null>;
  cloneRepository?(input: {
    readonly url: string;
    readonly destination: string;
    readonly protocol: "https" | "ssh";
  }): Promise<{ readonly ok: true; readonly cwd: string } | { readonly ok: false; readonly error: string }>;
  getPathForFile?(file: File): string;
  startFileDrag?(path: string): Promise<boolean>;
  setPowerSaveBlock?(key: string, mode: DesktopPowerSaveBlockMode | null): Promise<void>;
  onDeepLink?(listener: (event: DesktopThreadDeepLink) => void): () => void;
  onSystemWake?(listener: (event: { reason: "suspend" | "resume" | "unlock-screen"; asleepMs: number | null }) => void): () => void;
  onOpenFile?(listener: (filePath: string) => void): () => void;
  getUpdateState?(): Promise<DesktopUpdateState>;
  setUpdateChannel?(channel: DesktopUpdateChannel): Promise<DesktopUpdateState>;
  setInstallPolicy?(policy: DesktopUpdateInstallPolicy): Promise<DesktopUpdateState>;
  checkForUpdate?(): Promise<{ readonly checked: boolean; readonly state: DesktopUpdateState }>;
  downloadUpdate?(): Promise<UpdateActionResult>;
  installUpdate?(): Promise<UpdateActionResult>;
  onUpdateState?(listener: (state: DesktopUpdateState) => void): () => void;
}

declare global {
  interface Window {
    goat2Desktop?: Goat2DesktopBridge;
  }
  interface ImportMetaEnv {
    readonly VITE_GOAT2_MODE?: string;
    readonly VITE_GOAT2_COMMIT?: string;
  }
}

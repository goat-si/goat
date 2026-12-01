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

export interface Goat2DesktopBridge {
  readonly platform: string;
  openPermissionGuide?(pane: "screen-recording" | "accessibility", target?: DesktopPermissionGuideTarget): Promise<boolean>;
  openSystemSettings?(pane: "screen-recording" | "accessibility" | "input-monitoring" | "full-disk-access" | "microphone" | "notifications" | "automation", target?: DesktopPermissionGuideTarget): Promise<boolean>;
  closePermissionGuide?(): Promise<boolean>;
  revealWindow(): Promise<void>;
  setNotificationBadge(badge: { count: number; image: string | null }): Promise<void>;
  setTrayMenu?(payload: { needsYou: number; running: number; recentThreads: { threadId: string; title: string; project: string | null }[] }): void;
  onTrayAction?(listener: (action: { kind: 'inbox' | 'new-thread' } | { kind: 'open-thread'; threadId: string }) => void): () => void;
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

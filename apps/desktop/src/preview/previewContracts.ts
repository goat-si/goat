// Types the desktop browser needs from GOAT v1 @goat/contracts @ 916b5ccc1b2, copied as plain TypeScript
// (apps/desktop has no Effect/Schema; lane P3-B plan D3):
// - packages/contracts/src/ipc.ts:656-736 (DesktopPreviewNavStatus, DesktopPreviewColorScheme,
//   FAVICON_DATA_URL_MAX_LENGTH, DesktopPreviewFavicon, DesktopPreviewTabState, DesktopPreviewOpenLinkEvent,
//   DesktopPreviewWebviewConfig), :1027-1031 (DesktopPreviewTabDefaults), :1256-1325 (DesktopPreviewBridge subset)
// - packages/contracts/src/keybindings.ts:4,8,184-198 (KeybindingShortcut, PreviewForwardedShortcut, limits)
// - packages/contracts/src/previewAutomationSnapshot.ts:93-99 (PreviewAutomationLoadError)
// GOAT 2 differences (shared contract with the web half, 2026-11-29): no serverTab (no server relay yet),
// pictureInPicture is always false (no picture-in-picture: PRD decision 2026-11-29), getPreviewConfig has no
// preloadUrl (main forces the guest preload in will-attach-webview), PreviewForwardedShortcut.command is any
// string (v1 checked it against its own command list; GOAT 2's web decides its commands).

export type DesktopPreviewNavStatus =
  | { kind: "Idle" }
  | { kind: "Loading"; url: string; title: string }
  | { kind: "Success"; url: string; title: string }
  | {
      kind: "LoadFailed";
      url: string;
      title: string;
      code: number;
      description: string;
    };

export type DesktopPreviewColorScheme = "system" | "light" | "dark";

/**
 * GOAT 2: the one persistent guest session (shared contract with the web half, 2026-11-29). main.ts refuses every
 * other <webview> partition in will-attach-webview and installs the permission handlers on this one.
 */
export const GOAT2_BROWSER_PARTITION = "persist:goat2-browser";

export const FAVICON_DATA_URL_MAX_LENGTH = 8192;

export interface DesktopPreviewFavicon {
  dataUrl: string;
  pageUrl: string;
  capturedAt: number;
}

export interface DesktopPreviewTabState {
  tabId: string;
  webContentsId: number | null;
  navStatus: DesktopPreviewNavStatus;
  canGoBack: boolean;
  canGoForward: boolean;
  zoomFactor: number;
  /** Always false in GOAT 2 (no picture-in-picture). */
  pictureInPicture: boolean;
  colorScheme: DesktopPreviewColorScheme;
  audioMuted: boolean;
  /** Chromium reports playback even when audioMuted is true. */
  audible: boolean;
  controller: "human" | "agent" | "none";
  /** A screenshot or stream of the guest is pending, so the client keeps it painting while hidden. */
  capturing: boolean;
  favicon?: DesktopPreviewFavicon;
  updatedAt: string;
}

export interface DesktopPreviewOpenLinkEvent {
  tabId: string;
  url: string;
  background: boolean;
}

export interface DesktopPreviewWebviewConfig {
  partition: string;
  webPreferences: string;
}

/** Apply zoom and color scheme at creation to avoid flashing browser defaults. */
export interface DesktopPreviewTabDefaults {
  readonly zoomFactor?: number | undefined;
  readonly colorScheme?: DesktopPreviewColorScheme | undefined;
}

export const MAX_KEYBINDING_VALUE_LENGTH = 64;
export const MAX_KEYBINDINGS_COUNT = 256;

export interface KeybindingShortcut {
  readonly key: string;
  readonly metaKey: boolean;
  readonly ctrlKey: boolean;
  readonly shiftKey: boolean;
  readonly altKey: boolean;
  readonly modKey: boolean;
}

export interface PreviewForwardedShortcut {
  readonly command: string;
  readonly shortcut: KeybindingShortcut;
}

/** Why the tab shows the browser's error page instead of the page it tried to load. */
export interface PreviewAutomationLoadError {
  readonly url: string;
  readonly code: number;
  readonly description: string;
}

/** window.goat2Desktop.preview: the slice-1 subset of v1 DesktopPreviewBridge, same names and shapes. */
export interface DesktopPreviewBridge {
  setForwardedShortcuts: (shortcuts: ReadonlyArray<PreviewForwardedShortcut>) => Promise<void>;
  createTab: (tabId: string, defaults?: DesktopPreviewTabDefaults) => Promise<void>;
  closeTab: (tabId: string) => Promise<void>;
  registerWebview: (tabId: string, guestId: number, reportDraw?: boolean) => Promise<void>;
  navigate: (tabId: string, url: string) => Promise<void>;
  goBack: (tabId: string) => Promise<void>;
  goForward: (tabId: string) => Promise<void>;
  refresh: (tabId: string) => Promise<void>;
  stopLoading: (tabId: string) => Promise<void>;
  zoomIn: (tabId: string) => Promise<void>;
  zoomOut: (tabId: string) => Promise<void>;
  resetZoom: (tabId: string) => Promise<void>;
  setZoomFactor: (tabId: string, zoomFactor: number) => Promise<void>;
  hardReload: (tabId: string) => Promise<void>;
  setAudioMuted: (tabId: string, audioMuted: boolean) => Promise<void>;
  openDevTools: (tabId: string) => Promise<void>;
  getPreviewConfig: (environmentId: string, profileId?: string) => Promise<DesktopPreviewWebviewConfig>;
  onStateChange: (listener: (tabId: string, state: DesktopPreviewTabState) => void) => () => void;
  onOpenLink: (listener: (event: DesktopPreviewOpenLinkEvent) => void) => () => void;
}

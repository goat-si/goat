// Types the desktop browser needs from GOAT v1 @goat/contracts @ 916b5ccc1b2, copied as plain TypeScript
// (apps/desktop has no Effect/Schema; lane P3-B plan D3):
// - packages/contracts/src/ipc.ts:656-736 (DesktopPreviewNavStatus, DesktopPreviewColorScheme,
//   FAVICON_DATA_URL_MAX_LENGTH, DesktopPreviewFavicon, DesktopPreviewTabState, DesktopPreviewOpenLinkEvent,
//   DesktopPreviewWebviewConfig), :1027-1031 (DesktopPreviewTabDefaults), :1256-1325 (DesktopPreviewBridge subset)
// - packages/contracts/src/keybindings.ts:4,8,184-198 (KeybindingShortcut, PreviewForwardedShortcut, limits)
// - packages/contracts/src/previewAutomationSnapshot.ts:93-99 (PreviewAutomationLoadError)
// - slice 2a: packages/contracts/src/ipc.ts:813-820 (DesktopPreviewScreenshotArtifact), :1074-1076
//   (DesktopPreviewArtifactInputSchema: a trimmed, non-empty path), :1301-1305 (captureScreenshot, revealArtifact,
//   copyArtifactToClipboard); packages/contracts/src/previewCapture.ts:1-33 (PreviewCaptureFailure, its encoded
//   shape and messages)
// - slice 2b: packages/contracts/src/ipc.ts:707-728 (DesktopPreviewRecordingInput and its event), :794-801
//   (DesktopPreviewRecordingArtifact), :1078-1082 (the save payload rules, in preview/ipc.ts), :1255
//   (DESKTOP_PREVIEW_RECORDING_CAPTURE_TRIGGER), :1310-1319 (recording bridge without onFrame: v1's desktop path
//   records through getDisplayMedia, so no frame fan-out has a caller)
// GOAT 2 differences (shared contract with the web half, 2026-11-29): no serverTab (no server relay yet),
// pictureInPicture is always false (no picture-in-picture: PRD decision 2026-11-29), getPreviewConfig has no
// preloadUrl (main forces the guest preload in will-attach-webview), PreviewForwardedShortcut.command is any
// string (v1 checked it against its own command list; GOAT 2's web decides its commands). PreviewCaptureFailure
// has one more reason, "redaction-refused" (GOAT 2: a screenshot is refused when the page could not be checked for
// secrets, lane P3-B plan 2a / PART3.md P3-B quality gates).
// Recording (shared contract with the web half, 2026-11-29): two GOAT 2 additions, the "pointer-move" input (the
// person's pointer in video pixels for the canvas compositor; GOAT 2 draws no cursor inside the page) and
// recording.onPrivate (the page could not be verified as masked: the compositor draws a private frame).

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

/** GOAT 2 (P4-E): a hibernated tab's last redacted frame, a small JPEG shown while the tab wakes. */
export interface DesktopPreviewTabPoster {
  readonly dataUrl: string;
  readonly width: number;
  readonly height: number;
}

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
  /** A download owned by this guest is still progressing; absent on older hosts. */
  downloading?: boolean;
  controller: "human" | "agent" | "none";
  /** A screenshot or stream of the guest is pending, so the client keeps it painting while hidden. */
  capturing: boolean;
  /** An agent CDP lease or step is active (plus bounded post-step grace); keeps hidden guest painting at 60 Hz. */
  agentActive?: boolean;
  /** Additive internal IPC signal; absent on older hosts. */
  unresponsive?: boolean;
  /** Loading has continued for at least ten seconds; absent on older hosts. */
  slowLoading?: boolean;
  favicon?: DesktopPreviewFavicon;
  updatedAt: string;
}

export interface DesktopPreviewOpenLinkEvent {
  tabId: string;
  url: string;
  background: boolean;
}

export interface DesktopPreviewFindInput {
  readonly tabId: string;
  readonly text: string;
  readonly forward: boolean;
  readonly newSession: boolean;
}

export interface DesktopPreviewFindResult {
  readonly tabId: string;
  readonly activeMatchOrdinal: number;
  readonly matches: number;
}

export type DesktopPreviewAnnotationThemeMode = "light" | "dark";

export interface DesktopPreviewAnnotationStartOptions {
  readonly theme?: DesktopPreviewAnnotationThemeMode | undefined;
  readonly sendEnabled?: boolean | undefined;
}

export interface DesktopPreviewPickedElementStackFrame {
  readonly functionName: string | null;
  readonly fileName: string | null;
  readonly lineNumber: number | null;
  readonly columnNumber: number | null;
}

export interface DesktopPreviewPickedElementPayload {
  readonly pageUrl: string;
  readonly pageTitle: string | null;
  readonly tagName: string;
  readonly selector: string | null;
  readonly htmlPreview: string;
  readonly componentName: string | null;
  readonly source: DesktopPreviewPickedElementStackFrame | null;
  readonly stack: ReadonlyArray<DesktopPreviewPickedElementStackFrame>;
  readonly styles: string;
  readonly pickedAt: string;
}

export interface DesktopPreviewAnnotationRect {
  readonly x: number;
  readonly y: number;
  readonly width: number;
  readonly height: number;
}

export interface DesktopPreviewAnnotationPoint {
  readonly x: number;
  readonly y: number;
}

export interface DesktopPreviewAnnotationElementTarget {
  readonly id: string;
  readonly element: DesktopPreviewPickedElementPayload;
  readonly rect: DesktopPreviewAnnotationRect;
}

export interface DesktopPreviewAnnotationRegionTarget {
  readonly id: string;
  readonly rect: DesktopPreviewAnnotationRect;
}

export interface DesktopPreviewAnnotationStrokeTarget {
  readonly id: string;
  readonly color: string;
  readonly width: number;
  readonly points: ReadonlyArray<DesktopPreviewAnnotationPoint>;
  readonly bounds: DesktopPreviewAnnotationRect;
}

export interface DesktopPreviewAnnotationStyleChange {
  readonly targetId: string;
  readonly selector: string | null;
  readonly property: string;
  readonly previousValue: string;
  readonly value: string;
}

export interface DesktopPreviewAnnotationScreenshot {
  readonly dataUrl: string;
  readonly width: number;
  readonly height: number;
  readonly cropRect: DesktopPreviewAnnotationRect;
}

export interface DesktopPreviewAnnotationPayload {
  readonly id: string;
  readonly pageUrl: string;
  readonly pageTitle: string | null;
  readonly comment: string;
  readonly elements: ReadonlyArray<DesktopPreviewAnnotationElementTarget>;
  readonly regions: ReadonlyArray<DesktopPreviewAnnotationRegionTarget>;
  readonly strokes: ReadonlyArray<DesktopPreviewAnnotationStrokeTarget>;
  readonly styleChanges: ReadonlyArray<DesktopPreviewAnnotationStyleChange>;
  readonly screenshot: DesktopPreviewAnnotationScreenshot | null;
  readonly createdAt: string;
}

export type DesktopPreviewAnnotationSubmission = "attach" | "send";

export interface DesktopPreviewAnnotationCapturedEvent {
  readonly tabId: string;
  readonly annotation: DesktopPreviewAnnotationPayload;
  readonly submission: DesktopPreviewAnnotationSubmission;
  readonly screenshotFailed?: boolean | undefined;
}

export interface DesktopPreviewPickStateEvent {
  readonly tabId: string;
  readonly active: boolean;
}

/** GOAT 2 (automation port): open (with url) or close a thread's agent Browser tab; tabId is the registry tab id. */
/**
 * P3-S: a relayed request's deadline for the renderer. Main and renderer do not share a monotonic clock, so main
 * stamps the time left (expiresInMs) and that moment on the wall clock (deadlineAtMs); the preload drops the request
 * when the wall clock is past deadlineAtMs or disagrees with expiresInMs (a clock step), before the renderer acts.
 */
export interface DesktopPreviewAgentTabDeadline {
  expiresInMs?: number;
  deadlineAtMs?: number;
}

export type DesktopPreviewAgentTabRequest =
  | ({ action: "open"; threadKey: string; tabId: string; url: string; profileId?: string } & DesktopPreviewAgentTabDeadline)
  | ({ action: "close"; threadKey: string; tabId: string } & DesktopPreviewAgentTabDeadline)
  /** Host a hibernated agent tab's guest again (the agent's next step on it; AutomationAgentTabSleep.ts). */
  | ({ action: "wake"; threadKey: string; tabId: string } & DesktopPreviewAgentTabDeadline);

export interface DesktopPreviewWebviewConfig {
  partition: string;
  webPreferences: string;
  incognito?: boolean;
}

export type DesktopPreviewDownloadState = "progressing" | "completed" | "cancelled" | "interrupted";

export interface DesktopPreviewDownloadRecord {
  readonly id: string;
  readonly url: string;
  readonly filename: string;
  readonly mimeType: string;
  readonly savePath: string;
  readonly totalBytes: number;
  readonly receivedBytes: number;
  readonly state: DesktopPreviewDownloadState;
  readonly startedAt: number;
  readonly completedAt: number | null;
  readonly webContentsId: number | null;
}

export interface DesktopPreviewClearDataInput {
  readonly environmentId?: string | undefined;
  readonly profileId?: string | undefined;
  readonly incognito?: boolean | undefined;
  /** Incognito only: the tab whose own in-memory partition is meant. */
  readonly tabNonce?: string | undefined;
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

export interface DesktopPreviewScreenshotArtifact {
  id: string;
  tabId: string;
  path: string;
  mimeType: "image/png";
  sizeBytes: number;
  createdAt: string;
}

export type PreviewCaptureFailureReason =
  | "renderer-unavailable"
  | "capture-unavailable"
  | "capture-timeout"
  | "recording-conflict"
  | "capture-failed"
  /** GOAT 2: the page could not be checked for secrets, so nothing was captured. */
  | "redaction-refused";

export type PreviewCaptureFailureStage = "screenshot" | "capture-page" | "recording-start";

/** v1 PreviewCaptureFailureEncoded: a plain failure crosses IPC and contextBridge without an Error or stack. */
export interface PreviewCaptureFailureEncoded {
  readonly _tag: "PreviewCaptureFailure";
  readonly reason: PreviewCaptureFailureReason;
  readonly stage: PreviewCaptureFailureStage;
}

/** v1 PreviewCaptureFailure.message. */
export const previewCaptureFailureMessage = (failure: PreviewCaptureFailureEncoded): string => {
  switch (failure.reason) {
    case "renderer-unavailable":
      return "The preview renderer is unavailable. Reopen the preview tab before retrying.";
    case "capture-unavailable":
      return "The preview capture surface is unavailable. Present the target tab and check that the preview host is unlocked, its display is on and its window is restored before retrying.";
    case "capture-timeout":
      return `Preview capture timed out during ${failure.stage}. Check the preview host's lock, display and window state before retrying.`;
    case "recording-conflict":
      return "A recording capture is already starting, stopping or active. Wait for it to settle, or stop the active recording before retrying.";
    case "capture-failed":
      return `Preview capture failed during ${failure.stage}. Check the preview host and target tab before retrying.`;
    case "redaction-refused":
      return failure.stage === "recording-start"
        ? "The page could not be checked for passwords and other secrets, so the recording did not start. Close DevTools for this tab and retry."
        : "The page could not be checked for passwords and other secrets, so no screenshot was taken. Close DevTools for this tab and retry.";
  }
};

/** window.goat2Desktop.preview: the slice-1 and 2a subset of v1 DesktopPreviewBridge, same names and shapes. */
export interface DesktopPreviewBridge {
  setForwardedShortcuts: (shortcuts: ReadonlyArray<PreviewForwardedShortcut>) => Promise<void>;
  createTab: (tabId: string, defaults?: DesktopPreviewTabDefaults) => Promise<void>;
  closeTab: (tabId: string) => Promise<void>;
  reserveIdleTabClose: (tabId: string, guest: number, version: number) => Promise<string | null>;
  beginIdleTabCleanup: (tabId: string, id: string, version: number) => Promise<boolean>;
  requestIdleTabCloseCancel: (tabId: string, id: string, version: number) => Promise<void>;
  finishIdleTabClose: (tabId: string, id: string, version: number) => Promise<boolean>;
  cancelIdleTabClose: (tabId: string, id: string, version: number) => Promise<void>;
  /** GOAT 2 (P4-E): the redacted poster of a tab inside its begun idle close, or null (Manager.captureIdleTabPoster). */
  captureIdleTabPoster: (tabId: string, id: string, version: number) => Promise<DesktopPreviewTabPoster | null>;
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
  setColorScheme: (tabId: string, colorScheme: DesktopPreviewColorScheme) => Promise<void>;
  setExplicitHumanTakeover?: (tabId: string, active: boolean) => Promise<void>;
  openDevTools: (tabId: string) => Promise<void>;
  findInPage: (input: DesktopPreviewFindInput) => Promise<void>;
  stopFindInPage: (tabId: string) => Promise<void>;
  onFindResult: (listener: (event: DesktopPreviewFindResult) => void) => () => void;
  getPreviewConfig: (
    environmentId: string,
    profileId?: string,
    options?: { readonly incognito?: boolean | undefined; readonly tabNonce?: string | undefined },
  ) => Promise<DesktopPreviewWebviewConfig>;
  clearCookies: (input?: DesktopPreviewClearDataInput) => Promise<void>;
  clearCache: (input?: DesktopPreviewClearDataInput) => Promise<void>;
  onStateChange: (listener: (tabId: string, state: DesktopPreviewTabState) => void) => () => void;
  onOpenLink: (listener: (event: DesktopPreviewOpenLinkEvent) => void) => () => void;
  /** GOAT 2: the automation port opens or closes an agent Browser tab of a thread (scoped thread key). */
  onAgentTab: (listener: (request: DesktopPreviewAgentTabRequest) => void) => () => void;
  captureScreenshot: (
    tabId: string,
  ) => Promise<DesktopPreviewScreenshotArtifact | PreviewCaptureFailureEncoded>;
  revealArtifact: (path: string) => Promise<void>;
  copyArtifactToClipboard: (path: string) => Promise<void>;
  recording: {
    startScreencast: (tabId: string) => Promise<void | PreviewCaptureFailureEncoded>;
    stopScreencast: (tabId: string) => Promise<void>;
    save: (tabId: string, mimeType: string, data: Uint8Array) => Promise<DesktopPreviewRecordingArtifact>;
    onInput: (listener: (event: DesktopPreviewRecordingInputEvent) => void) => () => void;
    /** GOAT 2: the tab's recording is private while its masks are not verified. */
    onPrivate: (listener: (event: DesktopPreviewRecordingPrivateEvent) => void) => () => void;
  };
  createLocalFilePreviewUrl: (input: {
    readonly filePath: string;
    readonly workspaceRoot?: string | null | undefined;
  }) => Promise<{ readonly url: string }>;
  permissions: {
    respond: (requestId: string, decision: DesktopPreviewPermissionResponseDecision) => Promise<boolean>;
    listPending: () => Promise<ReadonlyArray<DesktopPreviewPermissionRequest>>;
    onRequest: (listener: (request: DesktopPreviewPermissionRequest) => void) => () => void;
    onSettled: (listener: (event: DesktopPreviewPermissionSettledEvent) => void) => () => void;
  };
  annotation: {
    startPick: (tabId: string, options?: DesktopPreviewAnnotationStartOptions) => Promise<void>;
    cancelPick: (tabId: string) => Promise<void>;
    setTheme: (tabId: string, theme: DesktopPreviewAnnotationThemeMode) => Promise<void>;
    setSendEnabled: (tabId: string, enabled: boolean) => Promise<void>;
    onCaptured: (listener: (event: DesktopPreviewAnnotationCapturedEvent) => void) => () => void;
    onPickStateChange: (listener: (event: DesktopPreviewPickStateEvent) => void) => () => void;
  };
  downloads: {
    list: () => Promise<ReadonlyArray<DesktopPreviewDownloadRecord>>;
    cancel: (downloadId: string) => Promise<boolean>;
    onUpdate: (listener: (record: DesktopPreviewDownloadRecord) => void) => () => void;
  };
  prompts?: {
    respond: (requestId: string, response: DesktopPreviewPromptResponse) => Promise<boolean>;
    listPending: () => Promise<ReadonlyArray<DesktopPreviewPromptRequest>>;
    onRequest: (listener: (request: DesktopPreviewPromptRequest) => void) => () => void;
    onSettled: (listener: (event: DesktopPreviewPromptSettledEvent) => void) => () => void;
  };
}

export interface DesktopPreviewPromptRequest {
  readonly requestId: string;
  readonly webContentsId: number;
  readonly tabId?: string;
  readonly origin: string;
  readonly message: string;
  readonly defaultPromptText: string;
  readonly createdAt: number;
}

export interface DesktopPreviewPromptResponse {
  readonly accepted: boolean;
  readonly value?: string;
}

export type DesktopPreviewPromptSettledReason =
  | "accepted"
  | "cancelled"
  | "timeout"
  | "no-listener"
  | "requester-closed"
  | "destroyed";

export interface DesktopPreviewPromptSettledEvent {
  readonly requestId: string;
  readonly reason: DesktopPreviewPromptSettledReason;
}

export type DesktopPreviewPermissionDecision = "allow-once" | "allow-origin" | "block";
export type DesktopPreviewPermissionResponseDecision = DesktopPreviewPermissionDecision | "dismiss";
export type DesktopPreviewPermissionKind = "clipboard-read" | "geolocation" | "media" | "openExternal";

export interface DesktopPreviewPermissionRequest {
  readonly requestId: string;
  readonly kind: DesktopPreviewPermissionKind;
  readonly origin: string;
  readonly message: string;
  readonly detail?: string;
  readonly mediaDevices?: ReadonlyArray<"camera" | "microphone">;
  readonly externalUrl?: string;
  readonly choices: ReadonlyArray<DesktopPreviewPermissionDecision>;
  readonly webContentsId: number | null;
  readonly createdAt: number;
}

export interface DesktopPreviewPermissionSettledEvent {
  readonly requestId: string;
  readonly reason:
    | DesktopPreviewPermissionDecision
    | "dismiss"
    | "timeout"
    | "requester-closed"
    | "destroyed";
}

export type DesktopPreviewRecordingInput =
  | {
      readonly type: "pointer";
      readonly phase: "move" | "down" | "up" | "click";
      readonly x: number;
      readonly y: number;
      readonly width: number;
      readonly height: number;
    }
  | { readonly type: "key"; readonly label: string | null; readonly held: boolean; readonly width: number }
  | { readonly type: "clear" }
  /** GOAT 2: the person's pointer in video pixels (guest CSS px * zoom * screen scale), at most one per frame. */
  | { readonly type: "pointer-move"; readonly x: number; readonly y: number };

export interface DesktopPreviewRecordingInputEvent {
  readonly tabId: string;
  readonly input: DesktopPreviewRecordingInput;
}

/** GOAT 2 (recording.onPrivate). */
export interface DesktopPreviewRecordingPrivateEvent {
  readonly tabId: string;
  readonly private: boolean;
}

export interface DesktopPreviewRecordingArtifact {
  id: string;
  tabId: string;
  path: string;
  mimeType: string;
  sizeBytes: number;
  createdAt: string;
}

/** Renderer callback invoked by Electron with a fresh user gesture before display-media capture. */
export const DESKTOP_PREVIEW_RECORDING_CAPTURE_TRIGGER = "__t3DesktopPreviewRecordingCapture";

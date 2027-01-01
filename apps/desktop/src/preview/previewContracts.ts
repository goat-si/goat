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
      /** The page had arrived before its load broke off, so what is there can be read. */
      committed?: true;
    };

export type DesktopPreviewColorScheme = "system" | "light" | "dark";

export const GOAT2_BROWSER_PARTITION = "persist:goat2-browser";

export const FAVICON_DATA_URL_MAX_LENGTH = 8192;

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
  pictureInPicture: boolean;
  colorScheme: DesktopPreviewColorScheme;
  audioMuted: boolean;
  /** Chromium reports playback even when audioMuted is true. */
  audible: boolean;
  downloading?: boolean;
  controller: "human" | "agent" | "none";
  /** Keeps the client painting the guest while hidden during screenshots/streams. */
  capturing: boolean;
  agentActive?: boolean;
  keyboardShielded?: boolean;
  unresponsive?: boolean;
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

/** Main stamps remaining ms and wall-clock deadline so preload can drop expired or clock-stepped requests. */
export interface DesktopPreviewAgentTabDeadline {
  expiresInMs?: number;
  deadlineAtMs?: number;
}

export type DesktopPreviewAgentTabRequest =
  | ({ action: "open"; threadKey: string; tabId: string; url: string; profileId?: string } & DesktopPreviewAgentTabDeadline)
  | ({ action: "close"; threadKey: string; tabId: string } & DesktopPreviewAgentTabDeadline)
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
  readonly refusedReason?: string;
}

export interface DesktopPreviewClearDataInput {
  readonly environmentId?: string | undefined;
  readonly profileId?: string | undefined;
  readonly incognito?: boolean | undefined;
  readonly tabNonce?: string | undefined;
}

export interface DesktopPreviewTabDefaults {
  readonly zoomFactor?: number | undefined;
  readonly colorScheme?: DesktopPreviewColorScheme | undefined;
  readonly audioMuted?: boolean | undefined;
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

export interface PreviewAutomationLoadError {
  readonly url: string;
  readonly code: number;
  readonly description: string;
  readonly committed?: true;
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
  | "redaction-refused";

export type PreviewCaptureFailureStage = "screenshot" | "capture-page" | "recording-start";

export interface PreviewCaptureFailureEncoded {
  readonly _tag: "PreviewCaptureFailure";
  readonly reason: PreviewCaptureFailureReason;
  readonly stage: PreviewCaptureFailureStage;
}

export interface DesktopPreviewBridge {
  setForwardedShortcuts: (shortcuts: ReadonlyArray<PreviewForwardedShortcut>) => Promise<void>;
  createTab: (tabId: string, defaults?: DesktopPreviewTabDefaults) => Promise<void>;
  closeTab: (tabId: string) => Promise<void>;
  reserveIdleTabClose: (tabId: string, guest: number, version: number) => Promise<string | null>;
  beginIdleTabCleanup: (tabId: string, id: string, version: number) => Promise<boolean>;
  requestIdleTabCloseCancel: (tabId: string, id: string, version: number) => Promise<void>;
  finishIdleTabClose: (tabId: string, id: string, version: number) => Promise<boolean>;
  cancelIdleTabClose: (tabId: string, id: string, version: number) => Promise<void>;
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
  /** handedBack: the person gave the tab back. Left out when the app ends a takeover by itself. */
  setExplicitHumanTakeover?: (tabId: string, active: boolean, handedBack?: boolean) => Promise<void>;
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
  certTrust?: {
    list: () => Promise<ReadonlyArray<{ readonly partition: string; readonly origin: string; readonly fingerprint: string; readonly error: string }>>;
    revoke: (input: { readonly partition: string; readonly origin: string; readonly fingerprint: string }) => Promise<boolean>;
    revokeAll: () => Promise<void>;
  };
  onStateChange: (listener: (tabId: string, state: DesktopPreviewTabState) => void) => () => void;
  onOpenLink: (listener: (event: DesktopPreviewOpenLinkEvent) => void) => () => void;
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

/** A login the person may save. The password is not in it: Electron main keeps that. */
export interface DesktopPreviewLoginOffer {
  readonly offerId: string;
  readonly webContentsId: number;
  readonly origin: string;
  readonly username: string;
  /** The Vault has another password for this site and user name. */
  readonly update: boolean;
  readonly state: "offered" | "saving" | "locked" | "failed";
}

/** An offer as the window gets it, with the browser tab it belongs to. */
export type DesktopPreviewTabLoginOffer = DesktopPreviewLoginOffer & { readonly tabId: string | null };

export type DesktopPreviewLoginOfferResponse =
  /** updateShownFor: the user name the window showed an update for, or null. Only that is consent to replace its password. */
  | { readonly action: "save"; readonly username: string; readonly updateShownFor: string | null }
  | { readonly action: "dismiss" };
export type DesktopPreviewLoginOfferOutcome = "created" | "updated" | "unchanged" | "dismissed" | "expired" | "discarded";
/** confirm-update: the user name was edited to one the Vault has, so the person has to agree to the update first. */
export type DesktopPreviewLoginOfferResult =
  | Exclude<DesktopPreviewLoginOfferOutcome, "expired" | "discarded">
  | "locked" | "confirm-update" | "failed" | "busy" | "gone";
export type DesktopPreviewLoginOfferEvent =
  | { readonly type: "offer"; readonly offer: DesktopPreviewLoginOffer }
  | { readonly type: "settled"; readonly offerId: string; readonly outcome: DesktopPreviewLoginOfferOutcome };

export type DesktopPreviewTabLoginOfferEvent =
  | { readonly type: "offer"; readonly offer: DesktopPreviewTabLoginOffer }
  | Extract<DesktopPreviewLoginOfferEvent, { readonly type: "settled" }>;

export type DesktopPreviewLoginUnlockResult = "unlocked" | "locked" | "cancelled";

export interface DesktopPreviewLoginOffersBridge {
  list: () => Promise<ReadonlyArray<DesktopPreviewTabLoginOffer>>;
  respond: (offerId: string, response: DesktopPreviewLoginOfferResponse) => Promise<DesktopPreviewLoginOfferResult>;
  /** Opens the Vault and saves what waits for it. reason completes the system prompt "GOAT is trying to ...". */
  unlock: (reason: string) => Promise<DesktopPreviewLoginUnlockResult>;
  /** Copies the password of an open offer for 30 seconds. */
  copyPassword: (offerId: string) => Promise<boolean>;
  onEvent: (listener: (event: DesktopPreviewTabLoginOfferEvent) => void) => () => void;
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
  | { readonly type: "pointer-move"; readonly x: number; readonly y: number };

export interface DesktopPreviewRecordingInputEvent {
  readonly tabId: string;
  readonly input: DesktopPreviewRecordingInput;
}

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
export const DESKTOP_PREVIEW_RECORDING_CAPTURE_TRIGGER = "__goat2DesktopPreviewRecordingCapture";

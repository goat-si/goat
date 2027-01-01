// Desktop preview bridge adapter for GOAT 2's built-in browser.
// Reads window.goat2Desktop.preview from the Electron preload, decodes capture failures stripped
// across contextBridge, and folds private-content events into the recording input stream.
import {
  type DesktopPreviewBridge,
  type DesktopPreviewColorScheme,
  type DesktopPreviewFindBridge,
  type DesktopPreviewWebviewConfig,
  type PreviewAnnotationPayload,
  type PreviewAnnotationSubmission,
  PreviewCaptureFailure,
  type PreviewCaptureFailureEncoded,
} from "@goat2/contracts";
import * as Option from "effect/Option";
import * as Schema from "effect/Schema";

import type { RecordingCompositorInput } from "../../browser/recordingCompositor";

declare module "../../env" {
  interface Goat2DesktopBridge {
    onMenuAction?(listener: (action: string) => void): () => void;
    getWindowZoomFactor?(): number;
    /** Offers to save a login used in a built-in browser tab. Absent in older desktop apps. */
    readonly loginOffers?: Goat2LoginOffersBridge;
  }
}

/** A login the person may save. Electron main keeps its password. */
export interface Goat2LoginOffer {
  readonly offerId: string;
  /** The desktop tab id, as in navigate and onStateChange. */
  readonly tabId: string | null;
  readonly origin: string;
  readonly username: string;
  /** The Vault has another password for this site and user name. */
  readonly update: boolean;
  readonly state: "offered" | "saving" | "locked" | "failed";
}

export interface Goat2LoginOffersBridge {
  readonly list: () => Promise<ReadonlyArray<Goat2LoginOffer>>;
  /** updateShownFor names the user name an update was shown for. Only that lets the Vault replace a password. */
  readonly respond: (
    offerId: string,
    response: { readonly action: "dismiss" } | { readonly action: "save"; readonly username: string; readonly updateShownFor: string | null },
  ) => Promise<string>;
  readonly unlock: (reason: string) => Promise<"unlocked" | "locked" | "cancelled">;
  readonly copyPassword: (offerId: string) => Promise<boolean>;
  readonly onEvent: (
    listener: (event: { readonly type: "offer"; readonly offer: Goat2LoginOffer } | { readonly type: "settled"; readonly offerId: string }) => void,
  ) => () => void;
}

/** Recording input event forwarded to the compositor, including pointer moves and private notices. */
export interface Goat2RecordingInputEvent {
  readonly tabId: string;
  readonly input: RecordingCompositorInput;
}

interface Goat2CaptureFailureEncoded {
  readonly _tag: "PreviewCaptureFailure";
  readonly reason: string;
  readonly stage: string;
}

/** window.goat2Desktop.preview.recording (shared contract with apps/desktop, lane P3-B). */
export interface Goat2PreviewRecordingBridge {
  readonly startScreencast: (
    tabId: string,
  ) => Promise<void | PreviewCaptureFailureEncoded | Goat2CaptureFailureEncoded>;
  readonly stopScreencast: DesktopPreviewBridge["recording"]["stopScreencast"];
  readonly save: DesktopPreviewBridge["recording"]["save"];
  readonly onInput: (listener: (event: Goat2RecordingInputEvent) => void) => () => void;
  readonly onPrivate: (
    listener: (event: { readonly tabId: string; readonly private: boolean }) => void,
  ) => () => void;
}

type ScreenshotArtifact = Exclude<
  Awaited<ReturnType<DesktopPreviewBridge["captureScreenshot"]>>,
  PreviewCaptureFailureEncoded
>;

export type Goat2PreviewBridge = Pick<
  DesktopPreviewBridge,
  | "setForwardedShortcuts"
  | "createTab"
  | "closeTab"
  | "reserveIdleTabClose"
  | "beginIdleTabCleanup"
  | "requestIdleTabCloseCancel"
  | "finishIdleTabClose"
  | "cancelIdleTabClose"
  | "registerWebview"
  | "navigate"
  | "goBack"
  | "goForward"
  | "refresh"
  | "stopLoading"
  | "zoomIn"
  | "zoomOut"
  | "resetZoom"
  | "setZoomFactor"
  | "hardReload"
  | "setAudioMuted"
  | "openDevTools"
  | "onStateChange"
  | "onOpenLink"
  | "revealArtifact"
  | "copyArtifactToClipboard"
> &
  DesktopPreviewFindBridge & {
    /** Desktop preview webview configuration; preloadUrl is enforced by main in will-attach-webview. */
    readonly getPreviewConfig: (
      ...args: [
        ...Parameters<DesktopPreviewBridge["getPreviewConfig"]>,
        options?: { readonly incognito?: boolean; readonly tabNonce?: string },
      ]
    ) => Promise<Omit<DesktopPreviewWebviewConfig, "preloadUrl"> & { readonly preloadUrl?: string | null }>;
    readonly captureScreenshot: (
      tabId: string,
    ) => Promise<ScreenshotArtifact | PreviewCaptureFailureEncoded | Goat2CaptureFailureEncoded>;
    readonly recording: Goat2PreviewRecordingBridge;
    /** The desktop sends a scoped thread key and a registry tab ID. */
    readonly onAgentTab?: (listener: (request: Goat2AgentTabRequest) => void) => () => void;
    /** Mint an isolated goat2-local-preview:// URL for a local file. */
    readonly createLocalFilePreviewUrl?: (input: {
      readonly filePath: string;
      readonly workspaceRoot?: string | null | undefined;
    }) => Promise<{ readonly url: string }>;
    /** Non-modal per-origin permission dock bridge. */
    readonly permissions?: Goat2PreviewPermissionsBridge;
    /** Non-modal person-owned `window.prompt()` dialog bridge. */
    readonly prompts?: Goat2PreviewPromptsBridge;
    readonly annotation?: Goat2PreviewAnnotationBridge;
    readonly downloads?: Goat2PreviewDownloadsBridge;
    /** Clear cookies for the active browser partition/profile. */
    readonly clearCookies?: (input?: Goat2PreviewClearDataInput) => Promise<void>;
    /** Clear HTTP cache for the active browser partition/profile. */
    readonly clearCache?: (input?: Goat2PreviewClearDataInput) => Promise<void>;
    /** Latch or release explicit human takeover of an agent browser tab in desktop main. */
    readonly setExplicitHumanTakeover?: (tabId: string, active: boolean, handedBack?: boolean) => Promise<void>;
    readonly setColorScheme?: (
      tabId: string,
      colorScheme: DesktopPreviewColorScheme,
    ) => Promise<void>;
    /**
     * GOAT 2 (P4-E): the redacted poster of a tab inside its begun idle close, or null when the desktop skipped it (a
     * sensitive page, no control session). Absent in desktop apps older than the poster: tabs then sleep without one.
     */
    readonly captureIdleTabPoster?: (
      tabId: string,
      id: string,
      version: number,
    ) => Promise<{ readonly dataUrl: string; readonly width: number; readonly height: number } | null>;
  };

export type Goat2PreviewDownloadState = "progressing" | "completed" | "cancelled" | "interrupted";

export interface Goat2PreviewDownloadRecord {
  readonly id: string;
  readonly url: string;
  readonly filename: string;
  readonly mimeType: string;
  readonly savePath: string;
  readonly totalBytes: number;
  readonly receivedBytes: number;
  readonly state: Goat2PreviewDownloadState;
  readonly startedAt: number;
  readonly completedAt: number | null;
  readonly webContentsId: number | null;
}

export interface Goat2PreviewDownloadsBridge {
  readonly list: () => Promise<ReadonlyArray<Goat2PreviewDownloadRecord>>;
  readonly cancel: (downloadId: string) => Promise<boolean>;
  readonly onUpdate: (listener: (record: Goat2PreviewDownloadRecord) => void) => () => void;
}

export interface Goat2PreviewClearDataInput {
  readonly environmentId?: string | undefined;
  readonly profileId?: string | undefined;
  readonly incognito?: boolean | undefined;
}

export type Goat2PreviewAnnotationThemeMode = "light" | "dark";

export interface Goat2PreviewAnnotationStartOptions {
  readonly theme?: Goat2PreviewAnnotationThemeMode | undefined;
  readonly sendEnabled?: boolean | undefined;
}

export interface Goat2PreviewAnnotationCapturedEvent {
  readonly tabId: string;
  readonly annotation: PreviewAnnotationPayload;
  readonly submission: PreviewAnnotationSubmission;
  readonly screenshotFailed?: boolean | undefined;
}

export interface Goat2PreviewPickStateEvent {
  readonly tabId: string;
  readonly active: boolean;
}

export interface Goat2PreviewAnnotationBridge {
  readonly startPick: (
    tabId: string,
    options?: Goat2PreviewAnnotationStartOptions,
  ) => Promise<void>;
  readonly cancelPick: (tabId: string) => Promise<void>;
  readonly setTheme: (tabId: string, theme: Goat2PreviewAnnotationThemeMode) => Promise<void>;
  readonly setSendEnabled: (tabId: string, enabled: boolean) => Promise<void>;
  readonly onCaptured: (
    listener: (event: Goat2PreviewAnnotationCapturedEvent) => void,
  ) => () => void;
  readonly onPickStateChange: (
    listener: (event: Goat2PreviewPickStateEvent) => void,
  ) => () => void;
}

export type Goat2PreviewPermissionDecision = "allow-once" | "allow-origin" | "block";
export type Goat2PreviewPermissionResponseDecision = Goat2PreviewPermissionDecision | "dismiss";
export type Goat2PreviewPermissionKind = "clipboard-read" | "geolocation" | "media" | "openExternal";

export interface Goat2PreviewPermissionRequest {
  readonly requestId: string;
  readonly kind: Goat2PreviewPermissionKind;
  readonly origin: string;
  readonly message: string;
  readonly detail?: string;
  readonly mediaDevices?: ReadonlyArray<"camera" | "microphone">;
  readonly externalUrl?: string;
  readonly choices: ReadonlyArray<Goat2PreviewPermissionDecision>;
  readonly webContentsId: number | null;
  readonly createdAt: number;
}

export interface Goat2PreviewPermissionSettledEvent {
  readonly requestId: string;
  readonly reason:
    | Goat2PreviewPermissionDecision
    | "dismiss"
    | "timeout"
    | "requester-closed"
    | "destroyed";
}

export interface Goat2PreviewPermissionsBridge {
  readonly respond: (
    requestId: string,
    decision: Goat2PreviewPermissionResponseDecision,
  ) => Promise<boolean>;
  readonly listPending: () => Promise<ReadonlyArray<Goat2PreviewPermissionRequest>>;
  readonly onRequest: (listener: (request: Goat2PreviewPermissionRequest) => void) => () => void;
  readonly onSettled: (listener: (event: Goat2PreviewPermissionSettledEvent) => void) => () => void;
}

export interface Goat2PreviewPromptRequest {
  readonly requestId: string;
  readonly webContentsId: number;
  readonly tabId?: string;
  readonly origin: string;
  readonly message: string;
  readonly defaultPromptText: string;
  readonly createdAt: number;
}

export interface Goat2PreviewPromptResponse {
  readonly accepted: boolean;
  readonly value?: string;
}

export type Goat2PreviewPromptSettledReason =
  | "accepted"
  | "cancelled"
  | "timeout"
  | "no-listener"
  | "requester-closed"
  | "destroyed";

export interface Goat2PreviewPromptSettledEvent {
  readonly requestId: string;
  readonly reason: Goat2PreviewPromptSettledReason;
}

export interface Goat2PreviewPromptsBridge {
  readonly respond: (
    requestId: string,
    response: Goat2PreviewPromptResponse,
  ) => Promise<boolean>;
  readonly listPending: () => Promise<ReadonlyArray<Goat2PreviewPromptRequest>>;
  readonly onRequest: (listener: (request: Goat2PreviewPromptRequest) => void) => () => void;
  readonly onSettled: (listener: (event: Goat2PreviewPromptSettledEvent) => void) => () => void;
}

export type Goat2AgentTabRequest =
  | { readonly action: "open"; readonly threadKey: string; readonly tabId: string; readonly url: string; readonly profileId?: string }
  | { readonly action: "close"; readonly threadKey: string; readonly tabId: string }
  | { readonly action: "wake"; readonly threadKey: string; readonly tabId: string };

export type PreviewBridge = Omit<Goat2PreviewBridge, "captureScreenshot" | "recording"> &
  Pick<DesktopPreviewBridge, "setShown" | "setCaptureDrawn"> & {
    readonly captureScreenshot: (tabId: string) => Promise<ScreenshotArtifact>;
    readonly recording: {
      readonly startScreencast: (tabId: string) => Promise<void>;
      readonly stopScreencast: Goat2PreviewRecordingBridge["stopScreencast"];
      readonly save: Goat2PreviewRecordingBridge["save"];
      readonly onInput: Goat2PreviewRecordingBridge["onInput"];
    };
  };

export function readGoat2PreviewBridge(): Goat2PreviewBridge | null {
  if (typeof window === "undefined") return null;
  return (window.goat2Desktop?.preview as unknown as Goat2PreviewBridge | undefined) ?? null;
}

const decodeCaptureFailure = Schema.decodeUnknownOption(PreviewCaptureFailure);

const goat2CaptureFailureMessage = (reason: string, stage: string): string | undefined =>
  reason === "redaction-refused"
    ? stage === "recording-start"
      ? "The page could not be checked for passwords and other secrets, so the recording did not start. Close DevTools for this tab and retry."
      : "The page could not be checked for passwords and other secrets, so no screenshot was taken. Close DevTools for this tab and retry."
    : undefined;

const isCaptureFailureTagged = (value: unknown): value is Goat2CaptureFailureEncoded =>
  typeof value === "object" && value !== null && (value as { _tag?: unknown })._tag === "PreviewCaptureFailure";

/** Unwraps capture results and rethrows encoded desktop failures as Errors. */
export function unwrapPreviewCaptureResult<A>(
  result: A | PreviewCaptureFailureEncoded | Goat2CaptureFailureEncoded,
): A {
  const failure = decodeCaptureFailure(result);
  if (Option.isSome(failure)) throw failure.value;
  if (isCaptureFailureTagged(result)) {
    const { reason, stage } = result;
    throw Object.assign(
      new Error(
        goat2CaptureFailureMessage(reason, stage) ??
          `Preview capture failed during ${stage}. Check the preview host and target tab before retrying.`,
      ),
      { name: "PreviewCaptureFailure", reason, stage },
    );
  }
  return result as A;
}

const nativePreviewBridge = readGoat2PreviewBridge();

/** Tabs last reported private by the desktop, replayed to each new onInput listener. */
const privateTabIds = new Set<string>();
nativePreviewBridge?.recording?.onPrivate((event) => {
  if (event.private) privateTabIds.add(event.tabId);
  else privateTabIds.delete(event.tabId);
});

export const previewBridge: PreviewBridge | null = nativePreviewBridge
  ? {
      ...nativePreviewBridge,
      // Local desktop tabs track visibility through BrowserSurfaceSlot; keep setShown as a no-op stub.
      setShown: async () => undefined,
      captureScreenshot: async (tabId: string) =>
        unwrapPreviewCaptureResult<ScreenshotArtifact>(await nativePreviewBridge.captureScreenshot(tabId)),
      recording: {
        startScreencast: async (tabId: string) =>
          unwrapPreviewCaptureResult<void>(await nativePreviewBridge.recording.startScreencast(tabId)),
        stopScreencast: (tabId) => nativePreviewBridge.recording.stopScreencast(tabId),
        save: (tabId, mimeType, data) => nativePreviewBridge.recording.save(tabId, mimeType, data),
        onInput: (listener) => {
          for (const tabId of privateTabIds) listener({ tabId, input: { type: "private", private: true } });
          const offInput = nativePreviewBridge.recording.onInput(listener);
          const offPrivate = nativePreviewBridge.recording.onPrivate((event) =>
            listener({ tabId: event.tabId, input: { type: "private", private: event.private } }),
          );
          return () => {
            offInput();
            offPrivate();
          };
        },
      },
    }
  : null;

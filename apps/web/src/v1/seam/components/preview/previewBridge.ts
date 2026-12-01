// Seam (P3-B slices 1, 2a, 2b): replaces v1 apps/web/src/components/preview/previewBridge.ts @916b5ccc1b2 (28 lines).
// v1 reads window.desktopBridge.preview (Electron preload) and wraps captureScreenshot / recording.startScreencast to
// decode capture failures that contextBridge strips from rejected Errors. GOAT 2's shell never sets window.desktopBridge
// (seam/goat2/globals.d.ts); its main-window preload exposes window.goat2Desktop.preview instead (apps/desktop/src/
// preload.cts, trusted app page only) with v1 DesktopPreviewBridge's names and shapes for the subset below.
// v1's logic, kept: null outside the desktop app, the native object spread otherwise, and v1 unwrapPreviewCaptureResult
// (:7-12) around captureScreenshot and recording.startScreencast. GOAT 2 differences:
// - a failure whose reason v1's PreviewCaptureFailure schema does not know (GOAT 2 "redaction-refused",
//   apps/desktop/src/preview/previewContracts.ts) still fails: it throws an Error with the desktop's message instead
//   of passing for an artifact;
// - recording.onPrivate (GOAT 2 addition) is folded into recording.onInput as {tabId, input: {type: "private"}}, the
//   path the lifted browserRecording.ts already hands to the recording compositor. A new onInput listener first gets
//   every tab that is private now, so a compositor created after the desktop said "private" starts with it.
// docs/PROVENANCE.md bridge table.
import {
  type DesktopPreviewBridge,
  type DesktopPreviewWebviewConfig,
  PreviewCaptureFailure,
  type PreviewCaptureFailureEncoded,
} from "@goat/contracts";
import * as Option from "effect/Option";
import * as Schema from "effect/Schema";

import type { RecordingCompositorInput } from "../../../browser/recordingCompositor";

declare module "../../../../env" {
  interface Goat2DesktopBridge {
    onMenuAction?(listener: (action: string) => void): () => void;
    getWindowZoomFactor?(): number;
  }
}

/** recording.onInput's event: v1 DesktopPreviewRecordingInputEvent with the GOAT 2 inputs (pointer-move, private). */
export interface Goat2RecordingInputEvent {
  readonly tabId: string;
  readonly input: RecordingCompositorInput;
}

/** GOAT 2's capture failure: v1's encoded PreviewCaptureFailure, whose reason may be one v1 does not know. */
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

/** What GOAT 2's preload exposes (shared contract with apps/desktop, lane P3-B). */
export type Goat2PreviewBridge = Pick<
  DesktopPreviewBridge,
  | "setForwardedShortcuts"
  | "createTab"
  | "closeTab"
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
> & {
  /** v1 DesktopPreviewWebviewConfig without preloadUrl: the desktop forces the guest preload in will-attach-webview. */
  readonly getPreviewConfig: (
    ...args: Parameters<DesktopPreviewBridge["getPreviewConfig"]>
  ) => Promise<Omit<DesktopPreviewWebviewConfig, "preloadUrl"> & { readonly preloadUrl?: string | null }>;
  readonly captureScreenshot: (
    tabId: string,
  ) => Promise<ScreenshotArtifact | PreviewCaptureFailureEncoded | Goat2CaptureFailureEncoded>;
  readonly recording: Goat2PreviewRecordingBridge;
  /**
   * GOAT 2 automation port (desktop main -> renderer): open or close a thread's agent Browser tab. threadKey is the
   * scoped thread key; tabId the registry tab id. Optional: older desktop builds lack it.
   */
  readonly onAgentTab?: (listener: (request: Goat2AgentTabRequest) => void) => () => void;
  /** Mint an isolated goat2-local-preview:// URL for a local file. Optional: older desktop builds lack it. */
  readonly createLocalFilePreviewUrl?: (input: {
    readonly filePath: string;
    readonly workspaceRoot?: string | null | undefined;
  }) => Promise<{ readonly url: string }>;
  /** Non-modal per-origin permission dock bridge. Optional: older desktop builds lack it. */
  readonly permissions?: Goat2PreviewPermissionsBridge;
};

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

export type Goat2AgentTabRequest =
  | { readonly action: "open"; readonly threadKey: string; readonly tabId: string; readonly url: string }
  | { readonly action: "close"; readonly threadKey: string; readonly tabId: string };

/** The bridge the lifted v1 files call: the preload's subset plus v1 members answered here (see each). */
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

/** GOAT 2 reasons v1's schema does not carry; message text from apps/desktop/src/preview/previewContracts.ts (per stage). */
const goat2CaptureFailureMessage = (reason: string, stage: string): string | undefined =>
  reason === "redaction-refused"
    ? stage === "recording-start"
      ? "The page could not be checked for passwords and other secrets, so the recording did not start. Close DevTools for this tab and retry."
      : "The page could not be checked for passwords and other secrets, so no screenshot was taken. Close DevTools for this tab and retry."
    : undefined;

const isCaptureFailureTagged = (value: unknown): value is Goat2CaptureFailureEncoded =>
  typeof value === "object" && value !== null && (value as { _tag?: unknown })._tag === "PreviewCaptureFailure";

// v1 unwrapPreviewCaptureResult (:7-12), plus: a PreviewCaptureFailure-tagged object v1 cannot decode still fails.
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

/** Tabs the desktop last reported private (recording.onPrivate), replayed to each new onInput listener. */
const privateTabIds = new Set<string>();
nativePreviewBridge?.recording?.onPrivate((event) => {
  if (event.private) privateTabIds.add(event.tabId);
  else privateTabIds.delete(event.tabId);
});

export const previewBridge: PreviewBridge | null = nativePreviewBridge
  ? {
      ...nativePreviewBridge,
      // v1 setShown "tells the tab's server whether its webview is on screen" (contracts ipc.ts:1276); v1's desktop
      // forwards it only for server-driven tabs (TabVisibility.ts). GOAT 2 has no server-driven tabs until the
      // browser-helper relay, so there is no one to tell; HostedBrowserWebview still calls it after register.
      setShown: async () => undefined,
      // setCaptureDrawn stays absent, as in v1 desktop builds without it: HostedBrowserWebview then registers without
      // capture-draw reports (registerWebview's third argument false).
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

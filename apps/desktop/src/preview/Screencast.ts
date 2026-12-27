// Screencast: the frame-capture sessions and still screenshots of the desktop browser. GOAT v1
// apps/desktop/src/preview/Manager.ts @ 916b5ccc1b2, adapted to plain TypeScript (no Effect; lane P3-B plan 2a):
// - capture retry constants :200-203 and capturePageWithRetry :361-394,
// - FrameCaptureConsumer / FrameCaptureSession :236-244 without picture-in-picture (decision 2026-11-29: no mini
//   popup), with the recording input options (slice 2b),
// - background throttling :419-466, keepFrameCaptureWebContentsUnthrottled :467-505 (with the recording flag send,
//   2b), stopFrameCapture :506-565 (recording flag off :515-524), stopAllRecordings :567-574 (the pending recording
//   is Recording.ts's), the dom-ready recording flag restore :1021-1035 (restoreRecordingCursor),
// - the frame-capture part of setMainWindow :1458-1489 (windowOpened / windowClosed),
// - resolveArtifactPath :711-734, captureScreenshot :2372-2445, startFrameCapture :2590-2679 without the
//   picture-in-picture frame loop and its initial frame, revealArtifact :3177-3184, copyArtifactToClipboard
//   :3186-3206.
// GOAT 2 additions (plan 2a, Revision A2 build P2s): a screenshot is masked by CaptureRedaction.ts before any pixel
// is taken and refused without a control session; the masks are verified again after the paint confirmation,
// right before capturePage; captures of one tab run one at a time. v1's SynchronizedRef over the session map is
// one AsyncLock here.
import * as path from "node:path";
import { screenshotClip, startsBeforeOrigin, surfaceCssSize, surfaceMissesViewport, type CaptureClip } from "./screenshotClip.ts";
import type { EmulatedViewport } from "../screen/ScreenTabEmulate.ts";
import { AsyncLock } from "./asyncLock.ts";
import { captureWithExponentialBackoff } from "./captureBackoff.ts";
import { artifactSiteSlug } from "./artifactSiteSlug.ts";
import type { CaptureExemption } from "./captureRedactionPolicy.ts";
import { prepareCaptureRedaction, type RedactionDebuggee } from "./CaptureRedaction.ts";
import { confirmPreviewPaint } from "./confirmPreviewPaint.ts";
import type { ControlSessions } from "./ControlSession.ts";
import { RECORDING_CURSOR_CHANNEL } from "./GuestProtocol.ts";
import {
  attempt,
  attemptPromise,
  CapturePageTimeoutError,
  isCapturePageTimeout, isPreviewOperationError,
  PreviewArtifactImageLoadError,
  PreviewArtifactPathOutsideDirectoryError,
  PreviewCaptureRedactionError,
  PreviewMainWindowClosedError,
  PreviewOperationError,
  PreviewTabNotFoundError,
  PreviewWebContentsNotFoundError,
  type PreviewOperationContext,
} from "./ManagerErrors.ts";
import type { DesktopPreviewScreenshotArtifact } from "./previewContracts.ts";
import type { PreviewArtifactPort, PreviewPort } from "./previewPort.ts";
import type { RecordingInputOptions } from "./Recording.ts";
import type { TabStore } from "./TabLife.ts";
import {
  createBackgroundThrottlingController,
  forgetBackgroundThrottlingHold,
  holdBackgroundThrottlingOff,
  type BackgroundThrottlingController,
} from "../window/backgroundThrottling.ts";
import { cropToRegion, type CapturedImage, type CaptureSource } from "./screencastCrop.ts";

// Cold guests can reject capturePage with UnknownVizError or stall; bound each attempt.
const CAPTURE_PAGE_RETRY_ATTEMPTS = 3;
const CAPTURE_PAGE_RETRY_DELAY_MS = 120;
const CAPTURE_PAGE_ATTEMPT_TIMEOUT_MS = 2_000;
/** Settle wait before the one retry: a third-party subframe navigated mid-capture (BR-N1), or no frame came in time. */
const SUBFRAME_SETTLE_RETRY_DELAY_MS = 250;
/** Cap automation screenshots at 1280px CSS width (GOAT 1 parity: ServerBrowserPage.ts) to keep DPR 2x under budget. */
const MAX_AUTOMATION_SCREENSHOT_WIDTH = 1280;
/** Keep automation PNGs within the host's default SCREEN_IMAGE_BYTES (2 MiB) budget. */
const MAX_AUTOMATION_SCREENSHOT_BYTES = 2 * 1024 * 1024;
const MAX_AUTOMATION_DOWNSCALE_STEPS = 4;
/**
 * Hibernation poster: a JPEG of the last frame, shown while a woken tab reloads (captureIdlePoster). The frame is fitted
 * into the first box whose JPEG fits IDLE_POSTER_MAX_BYTES, widest first, so a Retina panel gets a sharp 1280 px poster
 * and a busy page still gets a 640 px one. The boxes also bound the decoded poster (at most 1280 x 1600 RGBA, 8 MiB).
 */
export const IDLE_POSTER_BOXES: ReadonlyArray<{ readonly width: number; readonly height: number }> = [
  { width: 1280, height: 1600 },
  { width: 960, height: 1200 },
  { width: 640, height: 800 },
];
export const IDLE_POSTER_JPEG_QUALITY = 70;
export const IDLE_POSTER_MAX_BYTES = 256 * 1024;
/** The idle close holds its reservation while the poster is taken: past this the poster is dropped (Manager). */
export const IDLE_POSTER_DEADLINE_MS = 8_000;

/** "recording" or a symbol per still image. */
export type FrameCaptureConsumer = "recording" | symbol;

interface FrameCaptureSession {
  readonly recordingInputOptions?: RecordingInputOptions;
  readonly consumers: ReadonlySet<FrameCaptureConsumer>;
  readonly unthrottledWebContentsIds: ReadonlySet<number>;
}

export interface RedactedCaptureOptions {
  readonly viewport?: EmulatedViewport;
  readonly fullPage?: boolean;
  readonly nativePixels?: boolean;
  readonly region?: { readonly x: number; readonly y: number; readonly width: number; readonly height: number };
  readonly format?: "png" | "jpeg";
  readonly quality?: number;
  readonly maxWidth?: number;
  readonly maxBytes?: number;
  readonly filledSecrets?: ReadonlyArray<string>;
}

/** Reads width/height from a valid PNG's IHDR chunk (bytes 16..24, big-endian uint32), or null. */
function readPngDimensions(png: Uint8Array): { readonly width: number; readonly height: number } | null {
  if (png.byteLength < 24) return null;
  if (
    png[0] !== 0x89 ||
    png[1] !== 0x50 ||
    png[2] !== 0x4e ||
    png[3] !== 0x47 ||
    png[4] !== 0x0d ||
    png[5] !== 0x0a ||
    png[6] !== 0x1a ||
    png[7] !== 0x0a
  ) {
    return null;
  }
  const view = new DataView(png.buffer, png.byteOffset, png.byteLength);
  return { width: view.getUint32(16, false), height: view.getUint32(20, false) };
}

/** Reads width/height from a JPEG SOF marker, or null. */
export function readJpegDimensions(jpeg: Uint8Array): { readonly width: number; readonly height: number } | null {
  if (jpeg.byteLength < 4 || jpeg[0] !== 0xff || jpeg[1] !== 0xd8) return null;
  const view = new DataView(jpeg.buffer, jpeg.byteOffset, jpeg.byteLength);
  let offset = 2;
  while (offset + 4 <= jpeg.byteLength) {
    if (jpeg[offset] !== 0xff) return null;
    while (offset < jpeg.byteLength && jpeg[offset] === 0xff) offset += 1;
    if (offset >= jpeg.byteLength) return null;
    const marker = jpeg[offset] ?? 0;
    offset += 1;
    if (marker === 0xd9 || marker === 0xda) return null;
    if (marker === 0x01 || (marker >= 0xd0 && marker <= 0xd8)) continue;
    if (offset + 2 > jpeg.byteLength) return null;
    const segmentLen = view.getUint16(offset, false);
    if (segmentLen < 2 || offset + segmentLen > jpeg.byteLength) return null;
    const isSof =
      marker >= 0xc0 &&
      marker <= 0xcf &&
      marker !== 0xc4 &&
      marker !== 0xc8 &&
      marker !== 0xcc;
    if (isSof && segmentLen >= 7) {
      return { height: view.getUint16(offset + 3, false), width: view.getUint16(offset + 5, false) };
    }
    offset += segmentLen;
  }
  return null;
}

export type Screencast = ReturnType<typeof createScreencast>;

export const createScreencast = (deps: {
  readonly port: PreviewPort;
  readonly store: TabStore;
  readonly control: Pick<ControlSessions, "get"> & Partial<Pick<ControlSessions, "wake">>;
  readonly artifacts: PreviewArtifactPort | undefined;
  /** The window whose page hosts the guests. */
  readonly mainWindow: () => Electron.BrowserWindow | undefined;
  readonly backgroundThrottling?: BackgroundThrottlingController;
  readonly requireWebContents: (tabId: string) => Electron.WebContents;
  readonly isClosing: (tabId: string) => boolean;
  readonly resolvePopup?: (tabId: string) => { readonly webContents: Electron.WebContents; readonly hidden: boolean } | undefined;
  /** A tab that must keep running while hidden: ending a capture leaves its guest unthrottled. */
  readonly mustStayAwake?: (tabId: string) => boolean;
  readonly captureExemption?: (tabId: string) => CaptureExemption;
}) => {
  const { port, store } = deps;
  const throttling =
    deps.backgroundThrottling ??
    createBackgroundThrottlingController({
      restoreRetries: 2,
      log: (line) => port.log(`Failed to restore preview frame capture throttling. ${line}`),
    });
  let mainWindowHold: (() => void) | null = null;
  let sessions: ReadonlyMap<string, FrameCaptureSession> = new Map();
  const sessionsLock = new AsyncLock();
  let frameCaptureWindowOpen = true;
  let mainWindowCleanup: Promise<void> | undefined;
  const captureLocks = new Map<string, { readonly lock: AsyncLock; users: number }>();

  const delay = (ms: number) => new Promise<void>((resolve) => port.setTimeout(resolve, ms));
  const resolveCurrentGuest = (
    tabId: string,
  ): { readonly wc: Electron.WebContents; readonly hidden: boolean; readonly isPopup: boolean } | null => {
    const tab = store.get().get(tabId);
    if (tab) {
      if (tab.webContentsId == null) return null;
      const wc = port.fromId(tab.webContentsId);
      return wc && !wc.isDestroyed() ? { wc, hidden: false, isPopup: false } : null;
    }
    const popup = deps.resolvePopup?.(tabId);
    if (!popup || popup.webContents.isDestroyed()) return null;
    return { wc: popup.webContents, hidden: popup.hidden, isPopup: true };
  };
  const withSessions = (update: (copy: Map<string, FrameCaptureSession>) => void) => {
    const copy = new Map(sessions);
    update(copy);
    sessions = copy;
  };
  const publishCapturing = (tabId: string, capturing: boolean): void => {
    const current = store.get().get(tabId);
    if (current && current.capturing !== capturing) store.update(tabId, { capturing });
  };
  const retry = <A>(times: number, work: () => A): A => {
    for (let attemptIndex = 0; ; attemptIndex++) {
      try {
        return work();
      } catch (error) {
        if (attemptIndex >= times) throw error;
      }
    }
  };

  const acquireMainWindowUnthrottle = (): void => {
    if (mainWindowHold !== null) return;
    const currentWindow = deps.mainWindow();
    if (currentWindow !== undefined) {
      throttling.attachWindow(currentWindow, { observeClose: false });
    }
    mainWindowHold = attempt({ operation: "frameCapture.setBackgroundThrottling" }, () =>
      throttling.acquire("preview-frame-capture"),
    );
  };
  const releaseMainWindowUnthrottle = (): void => {
    const release = mainWindowHold;
    if (release === null) return;
    mainWindowHold = null;
    release();
  };
  const setFrameCaptureWebContentsBackgroundThrottling = (wc: Electron.WebContents, enabled: boolean): void => {
    if (wc.isDestroyed() || typeof wc.setBackgroundThrottling !== "function") return;
    // The guest's frame-capture reason: ending a capture throttles it again only if nothing else holds it.
    attempt({ operation: "frameCapture.setBackgroundThrottling", webContentsId: wc.id }, () =>
      holdBackgroundThrottlingOff(wc, "frame-capture", !enabled),
    );
  };
  const restoreFrameCaptureWebContentsBackgroundThrottling = (
    tabId: string,
    webContentsIds: ReadonlySet<number>,
  ): void => {
    const stayAwake = deps.mustStayAwake?.(tabId) === true;
    const popupWc = deps.resolvePopup?.(tabId)?.webContents;
    for (const webContentsId of webContentsIds) {
      const wc =
        port.fromId(webContentsId) ??
        (popupWc && !popupWc.isDestroyed() && popupWc.id === webContentsId ? popupWc : null);
      if (!wc || wc.isDestroyed()) continue;
      // A tab that must keep running stays unthrottled (TabLife owns its flag now); the capture's reason still ends.
      if (stayAwake) {
        forgetBackgroundThrottlingHold(wc, "frame-capture");
        continue;
      }
      try {
        retry(2, () => setFrameCaptureWebContentsBackgroundThrottling(wc, true));
      } catch (error) {
        port.log(
          `Failed to restore preview webview frame capture throttling. webContentsId=${webContentsId} error=${String(error)}`,
        );
      }
    }
  };

  const keepFrameCaptureWebContentsUnthrottled = (tabId: string, wc: Electron.WebContents): Promise<void> =>
    sessionsLock.run(() => {
      const current = sessions.get(tabId);
      if (!current || current.unthrottledWebContentsIds.has(wc.id)) return;
      setFrameCaptureWebContentsBackgroundThrottling(wc, false);
      if (current.consumers.has("recording")) {
        const tab = store.get().get(tabId);
        attempt({ operation: "recording.cursor", tabId, webContentsId: wc.id }, () =>
          wc.send(RECORDING_CURSOR_CHANNEL, true, current.recordingInputOptions, tab?.controller),
        );
      }
      withSessions((copy) => {
        copy.set(tabId, {
          ...current,
          unthrottledWebContentsIds: new Set([...current.unthrottledWebContentsIds, wc.id]),
        });
      });
    });

  const stopFrameCapture = (tabId: string, consumer: FrameCaptureConsumer): Promise<void> =>
    sessionsLock.run(() => {
      const current = sessions.get(tabId);
      if (!current || !current.consumers.has(consumer)) return;
      if (consumer === "recording") {
        for (const id of current.unthrottledWebContentsIds) {
          try {
            attempt({ operation: "recording.cursor", tabId, webContentsId: id }, () => {
              const contents = port.fromId(id);
              if (contents && !contents.isDestroyed()) contents.send(RECORDING_CURSOR_CHANNEL, false);
            });
          } catch {
            // v1: Effect.ignore.
          }
        }
      }
      const consumers = new Set(current.consumers);
      consumers.delete(consumer);
      if (consumers.size > 0) {
        withSessions((copy) => {
          copy.set(tabId, { ...current, consumers });
        });
        return;
      }
      withSessions((copy) => {
        copy.delete(tabId);
      });
      publishCapturing(tabId, false);
      restoreFrameCaptureWebContentsBackgroundThrottling(tabId, current.unthrottledWebContentsIds);
      if (sessions.size === 0) {
        releaseMainWindowUnthrottle();
      }
    });

  const stopAllRecordings = async (): Promise<void> => {
    await Promise.all([...sessions.keys()].map((tabId) => stopFrameCapture(tabId, "recording")));
  };

  /**
   * quiet: the capture is not published as `capturing` (an idle-close poster must not make the renderer protect the
   * tab it is putting to sleep), and allowClosing admits a tab inside its idle-close reservation, which every other
   * capture refuses. Only captureIdlePoster passes them, after Manager matched the active reservation.
   */
  const startFrameCapture = (
    tabId: string,
    consumer: FrameCaptureConsumer,
    options?: { readonly quiet?: boolean; readonly allowClosing?: boolean },
  ): Promise<void> =>
    sessionsLock.run(async () => {
      if (!frameCaptureWindowOpen) throw new PreviewMainWindowClosedError({ tabId });
      if (deps.isClosing(tabId) && options?.allowClosing !== true) throw new PreviewTabNotFoundError({ tabId });
      const publish = options?.quiet !== true;
      const tab = store.get().get(tabId);
      const popup = tab ? undefined : deps.resolvePopup?.(tabId);
      if (!tab && (!popup || popup.webContents.isDestroyed())) throw new PreviewTabNotFoundError({ tabId });
      const wc = deps.requireWebContents(tabId);
      const current = sessions.get(tabId);
      if (current) {
        if (current.consumers.has(consumer)) return;
        if (!current.unthrottledWebContentsIds.has(wc.id)) setFrameCaptureWebContentsBackgroundThrottling(wc, false);
        withSessions((copy) => {
          copy.set(tabId, {
            ...current,
            consumers: new Set([...current.consumers, consumer]),
            unthrottledWebContentsIds: new Set([...current.unthrottledWebContentsIds, wc.id]),
          });
        });
        // A quiet session joined by a published consumer is published now.
        if (publish) publishCapturing(tabId, true);
        return;
      }
      if (sessions.size === 0) acquireMainWindowUnthrottle();
      try {
        setFrameCaptureWebContentsBackgroundThrottling(wc, false);
      } catch (error) {
        if (sessions.size === 0) {
          releaseMainWindowUnthrottle();
        }
        throw error;
      }
      withSessions((copy) => {
        copy.set(tabId, { consumers: new Set([consumer]), unthrottledWebContentsIds: new Set([wc.id]) });
      });
      if (publish) publishCapturing(tabId, true);
      // A guest frozen while hidden paints no frames; capturing now keeps it from being frozen again. A guest that
      // stays frozen fails the start and gives its hold back.
      try {
        await deps.control.wake?.(wc);
      } catch (error) {
        withSessions((copy) => {
          copy.delete(tabId);
        });
        publishCapturing(tabId, false);
        restoreFrameCaptureWebContentsBackgroundThrottling(tabId, new Set([wc.id]));
        if (sessions.size === 0) releaseMainWindowUnthrottle();
        throw error;
      }
    });

  /** v1 startRecording :3061-3066: the session remembers the recording's input options. */
  const setRecordingInputOptions = (tabId: string, options: RecordingInputOptions): Promise<void> =>
    sessionsLock.run(() => {
      const current = sessions.get(tabId);
      if (current) withSessions((copy) => copy.set(tabId, { ...current, recordingInputOptions: options }));
    });

  /** v1 restoreRecordingCursor (dom-ready): a new document's preload learns whether the tab is recording. */
  const restoreRecordingCursor = (tabId: string, wc: Electron.WebContents): void => {
    const session = sessions.get(tabId);
    if (wc.isDestroyed()) return;
    const tab = store.get().get(tabId);
    try {
      wc.send(RECORDING_CURSOR_CHANNEL, session?.consumers.has("recording") ?? false, session?.recordingInputOptions, tab?.controller);
    } catch {
      // v1 ran this as a forked effect whose failure nobody awaited.
    }
  };

  /** Attaches the replacement window and keeps it unthrottled while frame captures are active. */
  const windowOpened = (window: Electron.BrowserWindow): void => {
    frameCaptureWindowOpen = true;
    const attach = () =>
      sessionsLock.run(() => {
        // Cleanup or lock acquisition can outlive the replacement window.
        if (window.isDestroyed()) return;
        throttling.attachWindow(window, { observeClose: false });
      });
    const setup = mainWindowCleanup === undefined ? attach() : mainWindowCleanup.then(attach);
    mainWindowCleanup = undefined;
    void setup.catch((error: unknown) => port.log(`Preview frame capture window setup failed. error=${String(error)}`));
  };
  /** Detaches the closed window and stops active recordings so no throttling hold can leak. */
  const windowClosed = (
    stopAll: () => Promise<void> = stopAllRecordings,
    closedWindow?: Electron.BrowserWindow,
  ): void => {
    frameCaptureWindowOpen = false;
    if (closedWindow !== undefined) throttling.detachWindow(closedWindow);
    mainWindowCleanup = stopAll()
      .catch(() => undefined)
      .finally(() => {
        if (sessions.size === 0) releaseMainWindowUnthrottle();
      });
  };

  const capturePageWithRetry = async (
    errorContext: PreviewOperationContext,
    tabId: string,
    wc: Electron.WebContents,
  ): Promise<CapturedImage> => {
    const requireCurrentGuest = () => {
      const currentGuest = resolveCurrentGuest(tabId);
      if (!currentGuest || currentGuest.wc !== wc || wc.isDestroyed()) {
        throw new PreviewWebContentsNotFoundError({ tabId, webContentsId: wc.id });
      }
    };
    const captureOnce = async (): Promise<CapturedImage> => {
      requireCurrentGuest();
      let timer: unknown;
      const image = await new Promise<CapturedImage>((resolve, reject) => {
        timer = port.setTimeout(
          () => reject(new PreviewOperationError({ ...errorContext, cause: new CapturePageTimeoutError(CAPTURE_PAGE_ATTEMPT_TIMEOUT_MS) })),
          CAPTURE_PAGE_ATTEMPT_TIMEOUT_MS,
        );
        Promise.resolve()
          .then(() => wc.capturePage())
          .then(resolve, (cause: unknown) => reject(new PreviewOperationError({ ...errorContext, cause })));
      }).finally(() => port.clearTimeout(timer));
      requireCurrentGuest();
      if (image.isEmpty?.() === true) {
        throw new PreviewOperationError({
          ...errorContext,
          cause: new Error("capturePage returned an empty image"),
        });
      }
      return image;
    };
    return captureWithExponentialBackoff(() => captureOnce(), {
      maxAttempts: CAPTURE_PAGE_RETRY_ATTEMPTS,
      baseDelayMs: CAPTURE_PAGE_RETRY_DELAY_MS,
      maxDelayMs: CAPTURE_PAGE_RETRY_DELAY_MS * 4,
      // A capture that ran out of time is tried again once, as a whole (captureRedactedUnlocked).
      shouldRetry: (error) => isPreviewOperationError(error) && !isCapturePageTimeout(error),
      sleep: delay,
    });
  };

  const withCaptureLock = async <A>(tabId: string, work: () => Promise<A>): Promise<A> => {
    const entry = captureLocks.get(tabId) ?? { lock: new AsyncLock(), users: 0 };
    entry.users += 1;
    captureLocks.set(tabId, entry);
    try {
      return await entry.lock.run(work);
    } finally {
      entry.users -= 1;
      if (entry.users === 0 && captureLocks.get(tabId) === entry) captureLocks.delete(tabId);
    }
  };

  const requireArtifacts = (operation: string): PreviewArtifactPort => {
    if (deps.artifacts === undefined)
      throw new PreviewOperationError({ operation, cause: new Error("No browser artifact directory configured") });
    return deps.artifacts;
  };
  const artifactDirectory = (): string => path.resolve(requireArtifacts("resolveArtifactPath").directory);

  /** Runs the full redacted capture pipeline (caller holds withCaptureLock(tabId)). */
  const captureRedactedUnlocked = async (
    tabId: string,
    options?: {
      readonly readLayoutMetrics?: boolean;
      readonly viewport?: EmulatedViewport;
      readonly fullPage?: boolean;
      readonly filledSecrets?: ReadonlyArray<string>;
      /** captureIdlePoster only (startFrameCapture). */
      readonly idlePoster?: boolean;
    },
  ): Promise<{
    readonly wc: Electron.WebContents;
    readonly image: CapturedImage;
    readonly cssWidth?: number;
    readonly cssHeight?: number;
    readonly pageScaleFactor?: number;
    readonly visualViewport?: { readonly offsetX: number; readonly offsetY: number; readonly scale: number; readonly width: number; readonly height: number };
    /** CaptureRedaction.sensitive() of the attempt whose pixels these are. */
    readonly sensitive: boolean;
  }> => {
    const wc = deps.requireWebContents(tabId);
    const target = resolveCurrentGuest(tabId);
    const isHiddenPopup = target?.hidden === true && target.wc === wc;
    const errorContext = { operation: "captureScreenshot.capturePage", tabId, webContentsId: wc.id };
    const capture = () => capturePageWithRetry(errorContext, tabId, wc);
    const consumer = Symbol("still-image");
    await startFrameCapture(tabId, consumer, options?.idlePoster === true ? { quiet: true, allowClosing: true } : undefined);
    let image: CapturedImage;
    let cssWidth: number | undefined;
    let cssHeight: number | undefined;
    let pageScaleFactor: number | undefined;
    let visualViewport: { readonly offsetX: number; readonly offsetY: number; readonly scale: number; readonly width: number; readonly height: number } | undefined;
    let sensitive = true;
    try {
      const control = deps.control.get(wc.id);
      // No control session (DevTools open, another debugger): the page cannot be masked, so nothing is taken.
      if (!control) throw new PreviewCaptureRedactionError({ tabId, webContentsId: wc.id, reason: "no-control-session" });
      const captureViaCdp = async (clip?: CaptureClip): Promise<CapturedImage> => {
        let cdpTimer: unknown;
        const reply = (await new Promise<unknown>((resolve, reject) => {
          cdpTimer = port.setTimeout(
            () => reject(new CapturePageTimeoutError(CAPTURE_PAGE_ATTEMPT_TIMEOUT_MS)),
            CAPTURE_PAGE_ATTEMPT_TIMEOUT_MS,
          );
          Promise.resolve()
            .then(() =>
              control.debugger.sendCommand("Page.captureScreenshot", {
                format: "png",
                fromSurface: true,
                ...(clip ? { clip, captureBeyondViewport: !!options?.fullPage } : {}),
              }),
            )
            .then(resolve, reject);
        }).finally(() => port.clearTimeout(cdpTimer))) as { readonly data?: unknown } | undefined;
        const currentGuest = resolveCurrentGuest(tabId);
        if (!currentGuest || currentGuest.wc !== wc || wc.isDestroyed()) {
          throw new PreviewWebContentsNotFoundError({ tabId, webContentsId: wc.id });
        }
        if (typeof reply?.data !== "string" || reply.data.length === 0) {
          throw new Error("Page.captureScreenshot returned no image data");
        }
        const raw = Buffer.from(reply.data, "base64");
        const dims = readPngDimensions(raw);
        if (!dims || dims.width <= 0 || dims.height <= 0) {
          throw new Error("Page.captureScreenshot returned invalid PNG data");
        }
        const native = port.imageFromBuffer?.(raw);
        return native && native.isEmpty?.() !== true
          ? native
          : { toPNG: () => raw, getSize: () => ({ width: dims.width, height: dims.height }) };
      };
      const attemptRedactedCapture = async (
        keepHiddenFrameIds?: ReadonlyArray<string>, singleCapture = false,
      ): Promise<{ readonly image: CapturedImage; readonly cssWidth?: number; readonly cssHeight?: number; readonly pageScaleFactor?: number; readonly visualViewport?: { readonly offsetX: number; readonly offsetY: number; readonly scale: number; readonly width: number; readonly height: number }; readonly sensitive: boolean }> => {
        let attemptImage: CapturedImage;
        let attemptCssWidth: number | undefined;
        let attemptCssHeight: number | undefined;
        let attemptPageScaleFactor: number | undefined;
        let attemptVisualViewport: { readonly offsetX: number; readonly offsetY: number; readonly scale: number; readonly width: number; readonly height: number } | undefined;
        if (options?.viewport || options?.fullPage) await confirmPreviewPaint(control.debugger, port);
        let beforeOrigin = false;
        const readClip = async () => {
          const metrics: unknown = await control.debugger.sendCommand("Page.getLayoutMetrics", {});
          beforeOrigin = startsBeforeOrigin(metrics);
          return screenshotClip(metrics, options?.viewport, !!options?.fullPage);
        };
        const clip = options?.viewport || options?.fullPage ? await readClip() : undefined;
        const redaction = await prepareCaptureRedaction({
          ...(clip && options?.fullPage ? { documentSize: { width: clip.width, height: clip.height, startsBeforeOrigin: beforeOrigin } } : {}),
          debuggee: control.debugger as unknown as RedactionDebuggee,
          tabId,
          webContentsId: wc.id,
          log: port.log,
          // A stored poster is skipped for a sensitive page whatever the setting says.
          exemption: options?.idlePoster ? undefined : deps.captureExemption?.(tabId),
          ...(options?.filledSecrets ? { filledSecrets: options.filledSecrets } : {}),
          ...(keepHiddenFrameIds && keepHiddenFrameIds.length > 0 ? { keepHiddenFrameIds } : {}),
        });
        try {
          if (clip) {
            await redaction.verify();
            const dpr = options?.viewport?.deviceScaleFactor || redaction.deviceScaleFactor() || 1;
            const width = Math.round(clip.width * clip.scale * dpr);
            const height = Math.round(clip.height * clip.scale * dpr);
            if (width > 16384 || height > 16384 || width * height > 64 * 1024 * 1024) {
              throw new Error("Capture exceeds the redaction pixel limit");
            }
            attemptImage = await captureViaCdp(clip);
            const actual = readPngDimensions(attemptImage.toPNG());
            if (actual?.width !== width || actual.height !== height || JSON.stringify(await readClip()) !== JSON.stringify(clip)) {
              throw new PreviewCaptureRedactionError({ tabId, webContentsId: wc.id, reason: "verification-mismatch" });
            }
            attemptCssWidth = clip.width;
            attemptCssHeight = clip.height;
            attemptPageScaleFactor = clip.scale;
          } else if (isHiddenPopup || singleCapture) {
            // Hidden managed popups (show: false, paintWhenInitiallyHidden: true) and the retry after a timeout skip the
            // wc.capturePage warmup/retries: one redacted CDP Page.captureScreenshot, masks verified before & after.
            const confirmed = await confirmPreviewPaint(control.debugger, port);
            if (!confirmed)
              port.log(`Saving available preview pixels because fresh paint could not be confirmed. tabId=${tabId}`);
            await redaction.verify();
            try {
              attemptImage = await captureViaCdp();
            } catch (cdpError) {
              if (cdpError instanceof PreviewWebContentsNotFoundError) throw cdpError;
              port.log(`Preview ${isHiddenPopup ? "hidden popup" : "retried"} CDP screenshot failed. tabId=${tabId} cause=${cdpError instanceof Error ? cdpError.name : "Error"}`);
              throw new PreviewOperationError({
                operation: "captureScreenshot.cdpCapture",
                tabId,
                webContentsId: wc.id,
                cause: cdpError,
              });
            }
          } else {
            const [confirmed] = await Promise.all([
              confirmPreviewPaint(control.debugger, port),
              capture().catch((cause: unknown) => {
                port.log(`Preview screenshot warmup failed. tabId=${tabId} cause=${String(cause)}`);
              }),
            ]);
            if (!confirmed)
              port.log(`Saving available preview pixels because fresh paint could not be confirmed. tabId=${tabId}`);
            // Masks are checked again on the painted page, immediately before the pixels are taken.
            await redaction.verify();
            try {
              attemptImage = await capture();
              let empty: boolean;
              if (attemptImage.isEmpty) {
                empty = attemptImage.isEmpty();
              } else {
                const png = attemptImage.toPNG();
                empty = png.byteLength === 0;
                const original = attemptImage;
                attemptImage = Object.assign(Object.create(original) as CapturedImage, { toPNG: () => png });
              }
              if (empty) {
                throw new PreviewOperationError({
                  ...errorContext,
                  cause: new Error("capturePage returned empty PNG bytes"),
                });
              }
              const surface = attemptImage;
              const misses = await surfaceMissesViewport(control.debugger, port, surface.getSize?.(1), () => readPngDimensions(surface.toPNG()));
              if (misses ?? redaction.hasRects()) attemptImage = await captureViaCdp();
            } catch (capturePageError) {
              if (!isPreviewOperationError(capturePageError)) throw capturePageError;
              // Fallback to redacted CDP Page.captureScreenshot while CaptureRedaction masks remain active
              // (handles background/occluded/other-Space macOS guests whose Viz surface cannot serve capturePage),
              // strictly bounded to CAPTURE_PAGE_ATTEMPT_TIMEOUT_MS so a non-painting guest can never hang the
              // capture lock, masks, or capturing flag. Post-capture redaction.verify() still runs immediately below.
              try {
                attemptImage = await captureViaCdp();
              } catch (fallbackError) {
                if (fallbackError instanceof PreviewWebContentsNotFoundError) throw fallbackError;
                port.log(
                  `Preview CDP screenshot fallback failed. tabId=${tabId} cause=${fallbackError instanceof Error ? fallbackError.name : "Error"}`,
                );
                throw capturePageError;
              }
            }
          }
          // And after: a frame that navigated or a mask that broke while the pixels were taken voids them.
          await redaction.verify();
          if (options?.readLayoutMetrics && !clip) {
            const metrics = (await control.debugger.sendCommand("Page.getLayoutMetrics", {}).catch(() => null)) as {
              readonly cssLayoutViewport?: { readonly clientWidth?: number; readonly clientHeight?: number };
              readonly layoutViewport?: { readonly clientWidth?: number; readonly clientHeight?: number };
              readonly cssVisualViewport?: { readonly offsetX?: number; readonly offsetY?: number; readonly clientWidth?: number; readonly clientHeight?: number; readonly scale?: number };
              readonly visualViewport?: { readonly offsetX?: number; readonly offsetY?: number; readonly clientWidth?: number; readonly clientHeight?: number; readonly scale?: number };
            } | null;
            const layout = metrics?.cssLayoutViewport ?? metrics?.layoutViewport;
            const shown = await surfaceCssSize(control.debugger, port, layout, redaction.hasRects());
            [attemptCssWidth, attemptCssHeight] = [shown.width, shown.height];
            const vv = metrics?.cssVisualViewport ?? metrics?.visualViewport;
            if (vv && typeof vv.scale === "number" && Number.isFinite(vv.scale) && vv.scale > 0) {
              attemptPageScaleFactor = vv.scale;
              if (typeof vv.clientWidth === "number" && vv.clientWidth > 0 && typeof vv.clientHeight === "number" && vv.clientHeight > 0) {
                attemptVisualViewport = {
                  offsetX: typeof vv.offsetX === "number" && Number.isFinite(vv.offsetX) ? vv.offsetX : 0,
                  offsetY: typeof vv.offsetY === "number" && Number.isFinite(vv.offsetY) ? vv.offsetY : 0,
                  scale: vv.scale,
                  width: vv.clientWidth,
                  height: vv.clientHeight,
                };
              }
            }
          }
          // Host-side PNG pixel redaction (B033): paint opaque #808080 over verified sensitive rects without DOM mutation.
          if (redaction.hasRects()) {
            const rawPng = attemptImage.toPNG();
            const redactedPng = redaction.redactPng(rawPng, {
              ...(attemptCssWidth !== undefined ? { cssWidth: attemptCssWidth } : {}),
              ...(attemptCssHeight !== undefined ? { cssHeight: attemptCssHeight } : {}),
            });
            if (redactedPng !== rawPng) {
              const nativeRedacted = port.imageFromBuffer?.(redactedPng);
              if (nativeRedacted && nativeRedacted.isEmpty?.() !== true) {
                attemptImage = nativeRedacted;
              } else {
                const original = attemptImage;
                attemptImage = Object.assign(Object.create(original) as CapturedImage, { toPNG: () => redactedPng });
              }
            }
          }
          return {
            image: attemptImage,
            ...(attemptCssWidth !== undefined ? { cssWidth: attemptCssWidth } : {}),
            ...(attemptCssHeight !== undefined ? { cssHeight: attemptCssHeight } : {}),
            ...(attemptPageScaleFactor !== undefined ? { pageScaleFactor: attemptPageScaleFactor } : {}),
            ...(attemptVisualViewport !== undefined ? { visualViewport: attemptVisualViewport } : {}),
            sensitive: redaction.sensitive(),
          };
        } finally {
          await redaction.cleanup();
        }
      };
      try {
        const result = await attemptRedactedCapture();
        image = result.image;
        cssWidth = result.cssWidth;
        cssHeight = result.cssHeight;
        pageScaleFactor = result.pageScaleFactor;
        visualViewport = result.visualViewport;
        sensitive = result.sensitive;
      } catch (firstError) {
        const timedOut = options?.idlePoster !== true && isCapturePageTimeout(firstError);
        const navigated = firstError instanceof PreviewCaptureRedactionError && firstError.subreason === "subframe-navigated" && !options?.filledSecrets?.length
          ? (firstError.navigatedFrameIds ?? []) : undefined;
        if (!timedOut && !navigated) throw firstError;
        port.log(
          `Preview screenshot retrying once after ${SUBFRAME_SETTLE_RETRY_DELAY_MS}ms ${timedOut ? "timeout" : "subframe settle"}. tabId=${tabId} frames=${(navigated ?? []).join(",")}`,
        );
        await delay(SUBFRAME_SETTLE_RETRY_DELAY_MS);
        const stillLive = resolveCurrentGuest(tabId);
        if (!stillLive || stillLive.wc !== wc || wc.isDestroyed()) {
          throw new PreviewWebContentsNotFoundError({ tabId, webContentsId: wc.id });
        }
        if (!deps.control.get(wc.id)) {
          throw new PreviewCaptureRedactionError({ tabId, webContentsId: wc.id, reason: "no-control-session" });
        }
        // New masks and checks, as for a first capture. After a timeout one more frame is waited for, not a whole series.
        const retryResult = await attemptRedactedCapture(navigated, timedOut);
        image = retryResult.image;
        cssWidth = retryResult.cssWidth;
        cssHeight = retryResult.cssHeight;
        pageScaleFactor = retryResult.pageScaleFactor;
        visualViewport = retryResult.visualViewport;
        sensitive = retryResult.sensitive;
      }
    } finally {
      await stopFrameCapture(tabId, consumer);
    }
    return {
      wc,
      image,
      ...(cssWidth !== undefined ? { cssWidth } : {}),
      ...(cssHeight !== undefined ? { cssHeight } : {}),
      ...(pageScaleFactor !== undefined ? { pageScaleFactor } : {}),
      ...(visualViewport !== undefined ? { visualViewport } : {}),
      sensitive,
    };
  };

  /**
   * Hibernation poster (Manager.captureIdleTabPoster, inside an active idle-close reservation): the same redacted
   * capture, quiet, then null for a sensitive page (CaptureRedaction.sensitive) rather than a masked poster. Bounded
   * JPEG only: one capture, then one encode per box of IDLE_POSTER_BOXES until a JPEG fits IDLE_POSTER_MAX_BYTES; an
   * image that cannot be resized or encoded as JPEG, or that stays over the cap in the smallest box, is null.
   */
  const captureIdlePoster = (tabId: string, filledSecrets: ReadonlyArray<string> = []): Promise<{ readonly jpeg: Uint8Array; readonly width: number; readonly height: number } | null> =>
    withCaptureLock(tabId, async () => {
      // Secrets filled by agents are matched too: an echo of one is sensitive, so the poster is skipped, not masked.
      const { image, sensitive } = await captureRedactedUnlocked(tabId, {
        idlePoster: true,
        ...(filledSecrets.length > 0 ? { filledSecrets } : {}),
      });
      if (sensitive) return null;
      const size = image.getSize?.();
      if (!size || size.width <= 0 || size.height <= 0 || !image.resize) return null;
      let previous = "";
      for (const box of IDLE_POSTER_BOXES) {
        const scale = Math.min(1, box.width / size.width, box.height / size.height);
        const width = Math.max(1, Math.round(size.width * scale));
        const height = Math.max(1, Math.round(size.height * scale));
        // A frame smaller than a box encodes the same as in the box before it: nothing new to try.
        if (`${width}x${height}` === previous) continue;
        previous = `${width}x${height}`;
        const small = width === size.width && height === size.height ? image : image.resize({ width, height, quality: "good" });
        if (!small.toJPEG) return null;
        const jpeg = small.toJPEG(IDLE_POSTER_JPEG_QUALITY);
        if (jpeg.byteLength === 0 || jpeg.byteLength > IDLE_POSTER_MAX_BYTES) continue;
        const encoded = small.getSize?.() ?? { width, height };
        return { jpeg, width: encoded.width, height: encoded.height };
      }
      return null;
    });

  /** Redacted in-memory PNG/JPEG capture (automation screenshot path): same CaptureRedaction pipeline, no disk write. */
  const captureRedactedPng = (
    tabId: string,
    options?: RedactedCaptureOptions,
  ): Promise<{ readonly png: Uint8Array; readonly width: number; readonly height: number; readonly cssWidth?: number; readonly cssHeight?: number; readonly dpr?: number; readonly pageScaleFactor?: number; readonly visualViewport?: { readonly offsetX: number; readonly offsetY: number; readonly scale: number; readonly width: number; readonly height: number }; readonly source?: CaptureSource; readonly mimeType: "image/png" | "image/jpeg" }> =>
    withCaptureLock(tabId, async () => {
      const { image, cssWidth: metricsCssWidth, cssHeight: metricsCssHeight, pageScaleFactor, visualViewport } = await captureRedactedUnlocked(tabId, {
        readLayoutMetrics: true,
        ...(options?.viewport ? { viewport: options.viewport } : {}),
        ...(options?.fullPage ? { fullPage: true } : {}),
        ...(options?.filledSecrets ? { filledSecrets: options.filledSecrets } : {}),
      });
      const native = options?.nativePixels || options?.viewport || options?.fullPage;
      let workingImage = image;
      let [cssWidth, cssHeight] = [metricsCssWidth ?? 0, metricsCssHeight ?? 0];
      const cropped = options?.region ? cropToRegion(workingImage, options.region, { width: cssWidth, height: cssHeight }, visualViewport) : undefined;
      if (cropped) ({ image: workingImage, cssWidth, cssHeight } = cropped);
      // Byte-budget downscaling below restarts from this (possibly cropped) frame each step.
      const croppedImage = workingImage;
      const dipSize = workingImage.getSize?.();
      let fallbackPng = dipSize ? undefined : workingImage.toPNG();
      let size = workingImage.getSize?.(1) ?? (fallbackPng && readPngDimensions(fallbackPng)) ?? { width: 0, height: 0 };
      if (cssWidth <= 0) cssWidth = dipSize && dipSize.width > 0 ? dipSize.width : size.width;
      if (cssHeight <= 0) cssHeight = dipSize && dipSize.height > 0 ? dipSize.height : size.height;
      const maxWidth =
        options?.maxWidth !== undefined && Number.isFinite(options.maxWidth)
          ? Math.max(16, Math.min(MAX_AUTOMATION_SCREENSHOT_WIDTH, Math.round(options.maxWidth)))
          : MAX_AUTOMATION_SCREENSHOT_WIDTH;
      const maxBytes =
        options?.maxBytes !== undefined && Number.isFinite(options.maxBytes)
          ? Math.max(1024, Math.min(MAX_AUTOMATION_SCREENSHOT_BYTES, Math.round(options.maxBytes)))
          : MAX_AUTOMATION_SCREENSHOT_BYTES;
      if (!native && workingImage.resize && cssWidth > 0 && cssHeight > 0) {
        const targetWidth = Math.max(1, Math.min(Math.round(cssWidth), maxWidth));
        const targetHeight = Math.max(1, Math.round(cssHeight * (targetWidth / cssWidth)));
        // NativeImage.getSize reports DIP, while the backing pixels may be Retina scale.
        if (size.width >= targetWidth || size.height >= targetHeight) {
          const resized = workingImage.resize({ width: targetWidth, height: targetHeight });
          const resizedSize = resized.getSize?.(1) ?? { width: targetWidth, height: targetHeight };
          if (resizedSize && resizedSize.width > 0 && resizedSize.height > 0) {
            workingImage = resized;
            fallbackPng = undefined;
            size = resizedSize;
          }
        }
      }
      const jpeg = options?.format === "jpeg" && !!workingImage.toJPEG;
      let activeQuality = Math.min(100, Math.max(1, Math.round(options?.quality ?? 80)));
      const encode = (source: CapturedImage, qualityOverride = activeQuality): Uint8Array =>
        jpeg && source.toJPEG ? source.toJPEG(qualityOverride) : source.toPNG();
      let png = fallbackPng && !jpeg ? fallbackPng : encode(workingImage);
      if (jpeg && png.byteLength > maxBytes && workingImage.toJPEG) {
        for (const q of [60, 45, 30]) {
          if (q < activeQuality) {
            activeQuality = q;
            png = encode(workingImage, activeQuality);
            if (png.byteLength <= maxBytes) break;
          }
        }
      }
      size = (jpeg ? readJpegDimensions(png) : readPngDimensions(png)) ?? size;
      if (!native && workingImage.resize && cssWidth > 0 && cssHeight > 0) {
        // Iteratively downscale high-entropy captures that still exceed the byte budget while
        // preserving cssWidth/cssHeight so screenshot-to-CSS coordinate mapping stays exact.
        const maxSteps = options?.maxBytes !== undefined ? Math.max(MAX_AUTOMATION_DOWNSCALE_STEPS, 6) : MAX_AUTOMATION_DOWNSCALE_STEPS;
        let downscaleWidth = size.width;
        for (let step = 0; step < maxSteps && png.byteLength > maxBytes && downscaleWidth > 1; step++) {
          const nextWidth = Math.max(1, Math.floor(downscaleWidth * 0.75));
          if (nextWidth >= downscaleWidth) break;
          const nextHeight = Math.max(1, Math.round(cssHeight * (nextWidth / cssWidth)));
          const resized = croppedImage.resize?.({ width: nextWidth, height: nextHeight });
          if (!resized) break;
          if (jpeg && !resized.toJPEG) break;
          const resizedPng = encode(resized);
          const resizedSize = (jpeg ? readJpegDimensions(resizedPng) : readPngDimensions(resizedPng)) ?? resized.getSize?.(1);
          if (!resizedSize || resizedSize.width <= 0 || resizedSize.height <= 0) break;
          workingImage = resized;
          png = resizedPng;
          size = resizedSize;
          downscaleWidth = resizedSize.width;
        }
      }
      const source = cropped?.source(size);
      const { width: wholeWidth, cssWidth: wholeCssWidth } = source ?? { width: size.width, cssWidth };
      return {
        png,
        width: size.width,
        height: size.height,
        ...(cssWidth > 0 ? { cssWidth } : {}),
        ...(cssHeight > 0 ? { cssHeight } : {}),
        ...(wholeWidth > 0 && wholeCssWidth > 0 ? { dpr: Math.round((wholeWidth / wholeCssWidth) * 1000) / 1000 } : {}),
        ...(pageScaleFactor !== undefined ? { pageScaleFactor } : {}),
        ...(visualViewport !== undefined ? { visualViewport } : {}),
        ...(source !== undefined ? { source } : {}),
        mimeType: jpeg ? "image/jpeg" : "image/png",
      };
    });

  const captureScreenshot = (tabId: string): Promise<DesktopPreviewScreenshotArtifact> =>
    withCaptureLock(tabId, async () => {
      const artifacts = requireArtifacts("captureScreenshot");
      const { wc, image } = await captureRedactedUnlocked(tabId);
      const data = image.toPNG();
      const createdAt = store.nowIso();
      const millis = port.now();
      const uuid = artifacts.randomUUID();
      const id = `browser-screenshot-${artifactSiteSlug(wc.getURL())}-${millis.toString(36)}-${uuid.slice(0, 8)}`;
      const directory = path.resolve(artifacts.directory);
      const artifactPath = path.join(directory, `${id}.png`);
      await attemptPromise(
        { operation: "captureScreenshot.makeDirectory", tabId, webContentsId: wc.id, artifactPath },
        () => artifacts.makeDirectory(directory),
      );
      await attemptPromise(
        { operation: "captureScreenshot.writeFile", tabId, webContentsId: wc.id, artifactPath },
        () => artifacts.writeFile(artifactPath, data),
      );
      return {
        id,
        tabId,
        path: artifactPath,
        mimeType: "image/png" as const,
        sizeBytes: data.byteLength,
        createdAt,
      };
    });

  const resolveArtifactPath = (artifactPath: string): string => {
    const resolvedArtifactDirectory = artifactDirectory();
    const resolvedPath = attempt({ operation: "resolveArtifactPath", artifactPath }, () => {
      const resolved = path.resolve(artifactPath);
      const relativePath = path.relative(resolvedArtifactDirectory, resolved);
      if (
        relativePath.length === 0 ||
        relativePath === ".." ||
        relativePath.startsWith(`..${path.sep}`) ||
        path.isAbsolute(relativePath)
      ) {
        return null;
      }
      return resolved;
    });
    if (resolvedPath === null)
      throw new PreviewArtifactPathOutsideDirectoryError({ artifactPath, artifactDirectory: resolvedArtifactDirectory });
    return resolvedPath;
  };

  const revealArtifact = async (artifactPath: string): Promise<void> => {
    const resolvedPath = resolveArtifactPath(artifactPath);
    const artifacts = requireArtifacts("revealArtifact");
    attempt({ operation: "revealArtifact", artifactPath: resolvedPath }, () => artifacts.showItemInFolder(resolvedPath));
  };

  const copyArtifactToClipboard = async (artifactPath: string): Promise<void> => {
    const resolvedPath = resolveArtifactPath(artifactPath);
    const artifacts = requireArtifacts("copyArtifactToClipboard");
    const image = attempt({ operation: "copyArtifactToClipboard.load", artifactPath: resolvedPath }, () =>
      artifacts.loadImage(resolvedPath),
    );
    if (image.isEmpty()) throw new PreviewArtifactImageLoadError({ artifactPath: resolvedPath });
    await attemptPromise({ operation: "copyArtifactToClipboard.write", artifactPath: resolvedPath }, () =>
      artifacts.writeClipboardPng(Uint8Array.from(image.toPNG())),
    );
  };

  return {
    /** Caller holds the tab lifecycle lock; capture admission uses this same sessions lock. */
    withIdleSession: <A>(tabId: string, work: () => A): Promise<A | null> =>
      sessionsLock.run(() => sessions.has(tabId) ? null : work()),
    startFrameCapture,
    stopFrameCapture,
    stopAllRecordings,
    keepFrameCaptureWebContentsUnthrottled,
    setRecordingInputOptions,
    restoreRecordingCursor,
    /** v1 frameCaptureWindowOpen. */
    isWindowOpen: (): boolean => frameCaptureWindowOpen,
    withCaptureLock,
    windowOpened,
    windowClosed,
    /** Test access: whether a tab's frame capture serves a recording. */
    isRecording: (tabId: string): boolean => sessions.get(tabId)?.consumers.has("recording") ?? false,
    recordingInputOptions: (tabId: string): RecordingInputOptions | undefined => sessions.get(tabId)?.recordingInputOptions,
    captureScreenshot,
    captureRedactedPng,
    captureIdlePoster,
    resolveArtifactPath,
    revealArtifact,
    copyArtifactToClipboard,
    /** Test access: the tabs with a frame capture running. */
    activeTabs: (): ReadonlyArray<string> => [...sessions.keys()],
  };
};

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
import { AsyncLock } from "./asyncLock.ts";
import { artifactSiteSlug } from "./artifactSiteSlug.ts";
import { prepareCaptureRedaction, type CaptureCoverage, type RedactionDebuggee } from "./CaptureRedaction.ts";
import { confirmPreviewPaint } from "./confirmPreviewPaint.ts";
import type { ControlSessions } from "./ControlSession.ts";
import { RECORDING_CURSOR_CHANNEL } from "./GuestProtocol.ts";
import {
  attempt,
  attemptPromise,
  CapturePageTimeoutError,
  isPreviewOperationError,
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

// Cold guests can reject capturePage with UnknownVizError or stall; bound each attempt.
const CAPTURE_PAGE_RETRY_ATTEMPTS = 3;
const CAPTURE_PAGE_RETRY_DELAY_MS = 120;
const CAPTURE_PAGE_ATTEMPT_TIMEOUT_MS = 1_000;

/** "recording" or a symbol per still image. */
export type FrameCaptureConsumer = "recording" | symbol;

interface FrameCaptureSession {
  readonly recordingInputOptions?: RecordingInputOptions;
  readonly consumers: ReadonlySet<FrameCaptureConsumer>;
  readonly unthrottledWebContentsIds: ReadonlySet<number>;
}

interface CapturedImage {
  toPNG(): Uint8Array;
}

export type Screencast = ReturnType<typeof createScreencast>;

export const createScreencast = (deps: {
  readonly port: PreviewPort;
  readonly store: TabStore;
  readonly control: Pick<ControlSessions, "get">;
  readonly artifacts: PreviewArtifactPort | undefined;
  /** The window whose page hosts the guests (v1 mainWindowRef). */
  readonly mainWindow: () => Electron.BrowserWindow | undefined;
  readonly requireWebContents: (tabId: string) => Electron.WebContents;
  readonly isClosing: (tabId: string) => boolean;
}) => {
  const { port, store } = deps;
  let sessions: ReadonlyMap<string, FrameCaptureSession> = new Map();
  const sessionsLock = new AsyncLock();
  let frameCaptureWindowOpen = true;
  let mainWindowCleanup: Promise<void> | undefined;
  const captureLocks = new Map<string, { readonly lock: AsyncLock; users: number }>();

  const delay = (ms: number) => new Promise<void>((resolve) => port.setTimeout(resolve, ms));
  const withSessions = (update: (copy: Map<string, FrameCaptureSession>) => void) => {
    const copy = new Map(sessions);
    update(copy);
    sessions = copy;
  };
  /** v1 Effect.retry({ times }): the first try plus `times` retries, the last error wins. */
  const retry = <A>(times: number, work: () => A): A => {
    for (let attemptIndex = 0; ; attemptIndex++) {
      try {
        return work();
      } catch (error) {
        if (attemptIndex >= times) throw error;
      }
    }
  };

  const setWindowBackgroundThrottling = (window: Electron.BrowserWindow, enabled: boolean): void => {
    if (window.isDestroyed()) return;
    attempt({ operation: "frameCapture.setBackgroundThrottling" }, () =>
      window.webContents.setBackgroundThrottling(enabled),
    );
  };
  const setFrameCaptureBackgroundThrottling = (enabled: boolean): void => {
    const mainWindow = deps.mainWindow();
    if (mainWindow === undefined) return;
    setWindowBackgroundThrottling(mainWindow, enabled);
  };
  const setFrameCaptureWebContentsBackgroundThrottling = (wc: Electron.WebContents, enabled: boolean): void => {
    if (wc.isDestroyed()) return;
    attempt({ operation: "frameCapture.setBackgroundThrottling", webContentsId: wc.id }, () =>
      wc.setBackgroundThrottling(enabled),
    );
  };
  const restoreFrameCaptureWebContentsBackgroundThrottling = (webContentsIds: ReadonlySet<number>): void => {
    for (const webContentsId of webContentsIds) {
      const wc = port.fromId(webContentsId);
      if (!wc || wc.isDestroyed()) continue;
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
      restoreFrameCaptureWebContentsBackgroundThrottling(current.unthrottledWebContentsIds);
      if (sessions.size === 0) {
        try {
          retry(2, () => setFrameCaptureBackgroundThrottling(true));
        } catch (error) {
          port.log(`Failed to restore preview frame capture throttling. error=${String(error)}`);
        }
      }
    });

  const stopAllRecordings = async (): Promise<void> => {
    await Promise.all([...sessions.keys()].map((tabId) => stopFrameCapture(tabId, "recording")));
  };

  const startFrameCapture = (tabId: string, consumer: FrameCaptureConsumer): Promise<void> =>
    sessionsLock.run(() => {
      if (!frameCaptureWindowOpen) throw new PreviewMainWindowClosedError({ tabId });
      const tab = store.get().get(tabId);
      if (!tab || deps.isClosing(tabId)) throw new PreviewTabNotFoundError({ tabId });
      const wc = deps.requireWebContents(tabId);
      const current = sessions.get(tabId);
      if (current) {
        if (current.consumers.has(consumer)) return;
        if (!current.unthrottledWebContentsIds.has(wc.id)) setFrameCaptureWebContentsBackgroundThrottling(wc, false);
        withSessions((copy) => {
          // v1 Manager.ts:2632 keeps the session's other fields (the recording's input options).
          copy.set(tabId, {
            ...current,
            consumers: new Set([...current.consumers, consumer]),
            unthrottledWebContentsIds: new Set([...current.unthrottledWebContentsIds, wc.id]),
          });
        });
        return;
      }
      if (sessions.size === 0) setFrameCaptureBackgroundThrottling(false);
      try {
        setFrameCaptureWebContentsBackgroundThrottling(wc, false);
      } catch (error) {
        if (sessions.size === 0) {
          try {
            setFrameCaptureBackgroundThrottling(true);
          } catch {
            // v1: Effect.ignore.
          }
        }
        throw error;
      }
      withSessions((copy) => {
        copy.set(tabId, { consumers: new Set([consumer]), unthrottledWebContentsIds: new Set([wc.id]) });
      });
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

  /** v1 setMainWindow's frame-capture half: a new window starts unthrottled while captures run. */
  const windowOpened = (window: Electron.BrowserWindow): void => {
    frameCaptureWindowOpen = true;
    const unthrottle = () =>
      sessionsLock.run(() => {
        // Cleanup or lock acquisition can outlive the replacement window.
        if (window.isDestroyed() || sessions.size === 0) return;
        setWindowBackgroundThrottling(window, false);
      });
    // A free lock runs at once (v1 ran this inside setMainWindow); after a close it waits for that cleanup.
    const setup = mainWindowCleanup === undefined ? unthrottle() : mainWindowCleanup.then(unthrottle);
    mainWindowCleanup = undefined;
    void setup.catch((error: unknown) => port.log(`Preview frame capture window setup failed. error=${String(error)}`));
  };
  /** stopAll: Recording.ts's stopAllRecordings (it also clears the pending recording and the masks). */
  const windowClosed = (stopAll: () => Promise<void> = stopAllRecordings): void => {
    frameCaptureWindowOpen = false;
    mainWindowCleanup = stopAll().catch(() => undefined);
  };

  const capturePageWithRetry = async (
    errorContext: PreviewOperationContext,
    tabId: string,
    wc: Electron.WebContents,
  ): Promise<CapturedImage> => {
    const requireCurrentGuest = () => {
      if (wc.isDestroyed() || store.get().get(tabId)?.webContentsId !== wc.id) {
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
      return image;
    };
    for (let attemptIndex = 1; ; attemptIndex++) {
      try {
        return await captureOnce();
      } catch (error) {
        if (attemptIndex >= CAPTURE_PAGE_RETRY_ATTEMPTS || !isPreviewOperationError(error)) throw error;
        await delay(CAPTURE_PAGE_RETRY_DELAY_MS);
      }
    }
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

  /**
   * options (agent capture, automation port): prepareMask learns the page's secrets and returns the thread's extra text
   * mask (CaptureRedaction); onCoverage receives what was masked, after the second verification and before the file
   * is written.
   */
  const captureScreenshot = (
    tabId: string,
    options?: {
      readonly prepareMask?: (sensitiveValues: ReadonlyArray<string>) => ((text: string) => boolean) | null;
      readonly onCoverage?: (coverage: CaptureCoverage) => void;
    },
  ): Promise<DesktopPreviewScreenshotArtifact> =>
    withCaptureLock(tabId, async () => {
      const artifacts = requireArtifacts("captureScreenshot");
      const wc = deps.requireWebContents(tabId);
      const errorContext = { operation: "captureScreenshot.capturePage", tabId, webContentsId: wc.id };
      const capture = () => capturePageWithRetry(errorContext, tabId, wc);
      const consumer = Symbol("still-image");
      await startFrameCapture(tabId, consumer);
      let image: CapturedImage;
      try {
        const control = deps.control.get(wc.id);
        // No control session (DevTools open, another debugger): the page cannot be masked, so nothing is taken.
        if (!control) throw new PreviewCaptureRedactionError({ tabId, webContentsId: wc.id, reason: "no-control-session" });
        const redaction = await prepareCaptureRedaction({
          debuggee: control.debugger as unknown as RedactionDebuggee,
          tabId,
          webContentsId: wc.id,
          log: port.log,
          ...(options?.prepareMask ? { prepareMask: options.prepareMask } : {}),
        });
        try {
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
          image = await capture();
          // And after: a frame that navigated or a mask that broke while the pixels were taken voids them.
          await redaction.verify();
          options?.onCoverage?.(redaction.coverage());
        } finally {
          await redaction.cleanup();
        }
      } finally {
        await stopFrameCapture(tabId, consumer);
      }
      const createdAt = store.nowIso();
      const millis = port.now();
      const uuid = artifacts.randomUUID();
      const id = `browser-screenshot-${artifactSiteSlug(wc.getURL())}-${millis.toString(36)}-${uuid.slice(0, 8)}`;
      const directory = path.resolve(artifacts.directory);
      const artifactPath = path.join(directory, `${id}.png`);
      const data = image.toPNG();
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
    resolveArtifactPath,
    revealArtifact,
    copyArtifactToClipboard,
    /** Test access: the tabs with a frame capture running. */
    activeTabs: (): ReadonlyArray<string> => [...sessions.keys()],
  };
};

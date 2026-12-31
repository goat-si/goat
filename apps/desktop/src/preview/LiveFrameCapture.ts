// Person-only live view JPEG capture (never exposed to agents); intentionally skips CaptureRedaction and works with DevTools open.
import { CapturePageTimeoutError, isPreviewOperationError, PreviewOperationError, PreviewWebContentsNotFoundError } from "./ManagerErrors.ts";
import { captureWithExponentialBackoff } from "./captureBackoff.ts";
import type { ControlSessions } from "./ControlSession.ts";
import type { PreviewPort } from "./previewPort.ts";
import { readJpegDimensions, type Screencast } from "./Screencast.ts";
import { deadlineClock } from "./automation/AutomationPort.ts";

const LIVE_WAKE_TIMEOUT_MS = 1_000;
const LIVE_CAPTURE_ATTEMPT_TIMEOUT_MS = 1_000;
const LIVE_LAYOUT_METRICS_TIMEOUT_MS = 250;
const LIVE_CDP_CAPTURE_QUALITY = 90;
const LIVE_FALLBACK_QUALITIES = [65, 55, 40, 28] as const;
const LIVE_DOWNSCALE_STEPS = 4;

export interface LiveJpegOptions {
  readonly maxWidth: number;
  readonly quality: number;
  readonly maxBytes: number;
  /** Device pixels per CSS pixel the viewer can show (1 when absent): the frame gets up to that many. */
  readonly dpr?: number;
  /** The request's deadline on [deadlineClock]; no step starts after it and every wait ends by it. */
  readonly deadlineAt?: number;
}

export interface LiveJpeg {
  readonly jpeg: Uint8Array;
  readonly width: number;
  readonly height: number;
  /** The CSS layout viewport, only when the tab's control session could read it (the person's input maps onto it). */
  readonly cssWidth?: number;
  readonly cssHeight?: number;
}

interface LiveImage {
  toPNG(): Uint8Array;
  isEmpty?(): boolean;
  toJPEG?(quality: number): Uint8Array;
  getSize?(scaleFactor?: number): { width: number; height: number };
  getScaleFactors?(): number[];
  resize?(options: { width?: number; height?: number; quality?: "good" | "better" | "best" }): LiveImage;
}

/** The pixels the image really has across: its DIP width at the densest scale it holds. */
const backingPixelWidth = (image: LiveImage): number => {
  const dip = image.getSize?.().width;
  return dip === undefined ? Number.POSITIVE_INFINITY : Math.max(1, Math.round(dip * Math.max(1, ...(image.getScaleFactors?.() ?? []))));
};

export function encodeLiveJpeg(
  image: LiveImage,
  size: { readonly width: number; readonly height: number },
  options: LiveJpegOptions,
): LiveJpeg | null {
  if (!image.resize || size.width <= 0 || size.height <= 0) return null;
  const encodeAt = (width: number, quality: number): LiveJpeg | null => {
    const height = Math.max(1, Math.round(size.height * (width / size.width)));
    const scaled = image.resize?.({ width, height, quality: "good" });
    const jpeg = scaled?.toJPEG?.(quality);
    if (!jpeg || jpeg.byteLength === 0) return null;
    const encoded = readJpegDimensions(jpeg);
    return encoded ? { jpeg, width: encoded.width, height: encoded.height } : null;
  };
  let width = Math.max(1, Math.min(Math.round(size.width * (options.dpr ?? 1)), backingPixelWidth(image), options.maxWidth));
  let quality = options.quality;
  let frame = encodeAt(width, quality);
  for (const lower of LIVE_FALLBACK_QUALITIES) {
    if (frame === null || frame.jpeg.byteLength <= options.maxBytes) break;
    if (lower < quality) {
      quality = lower;
      frame = encodeAt(width, quality);
    }
  }
  for (let step = 0; step < LIVE_DOWNSCALE_STEPS && frame !== null && frame.jpeg.byteLength > options.maxBytes; step++) {
    const next = Math.max(1, Math.floor(width * 0.75));
    if (next >= width) break;
    width = next;
    frame = encodeAt(width, quality);
  }
  return frame !== null && frame.jpeg.byteLength <= options.maxBytes ? frame : null;
}

type CdpTarget = Pick<Electron.Debugger, "sendCommand">;

export type LiveFrameCapture = ReturnType<typeof createLiveFrameCapture>;

export const createLiveFrameCapture = (deps: {
  readonly port: PreviewPort;
  readonly screencast: Pick<Screencast, "withCaptureLock" | "startFrameCapture" | "stopFrameCapture">;
  readonly control: Pick<ControlSessions, "get">;
  readonly requireWebContents: (tabId: string) => Electron.WebContents;
  readonly resolvePopup?: (tabId: string) => { readonly webContents: Electron.WebContents; readonly hidden: boolean } | undefined;
  /** The clock of LiveJpegOptions.deadlineAt (tests pass their own). */
  readonly now?: () => number;
}) => {
  const { port } = deps;
  const now = deps.now ?? deadlineClock;
  const cdpOf = (wc: Electron.WebContents): CdpTarget | undefined => {
    const session = deps.control.get(wc.id);
    return session === undefined ? undefined : session.debugger; // justified: ControlSession's CDP handle, not a debugger statement
  };

  /** Runs work, or rejects with `onTimeout()` once timeoutMs pass (the work's own answer is then ignored). */
  const bounded = <A>(work: () => Promise<A>, timeoutMs: number, onTimeout: () => Error): Promise<A> => {
    let timer: unknown;
    return new Promise<A>((resolve, reject) => {
      timer = port.setTimeout(() => reject(onTimeout()), timeoutMs);
      Promise.resolve().then(work).then(resolve, reject);
    }).finally(() => port.clearTimeout(timer));
  };
  const timedOut = (operation: string, tabId: string, wc: Electron.WebContents) => () =>
    new PreviewOperationError({ operation, tabId, webContentsId: wc.id, cause: new CapturePageTimeoutError(LIVE_CAPTURE_ATTEMPT_TIMEOUT_MS) });
  /** A step's time: its own bound, cut to what is left before the deadline; throws when nothing is left. */
  const budget = (fixedMs: number, deadlineAt: number | undefined, onExpired: () => Error): number => {
    if (deadlineAt === undefined) return fixedMs;
    const left = Math.floor(deadlineAt - now());
    if (left <= 0) throw onExpired();
    return Math.min(fixedMs, left);
  };

  /** wc.capturePage with bounded exponential backoff on transient Viz/empty failures (works with DevTools open). */
  const capturePageOnce = async (tabId: string, wc: Electron.WebContents, deadlineAt: number | undefined): Promise<LiveImage> => {
    const operation = "liveFrame.capturePage";
    return captureWithExponentialBackoff(
      async () => {
        const image = (await bounded(
          () => wc.capturePage().catch((cause: unknown) => Promise.reject(new PreviewOperationError({ operation, tabId, webContentsId: wc.id, cause }))),
          budget(LIVE_CAPTURE_ATTEMPT_TIMEOUT_MS, deadlineAt, timedOut(operation, tabId, wc)),
          timedOut(operation, tabId, wc),
        )) as LiveImage;
        if (wc.isDestroyed()) throw new PreviewWebContentsNotFoundError({ tabId, webContentsId: wc.id });
        if (image.isEmpty?.() === true) {
          throw new PreviewOperationError({ operation, tabId, webContentsId: wc.id, cause: new Error("capturePage returned an empty image") });
        }
        return image;
      },
      {
        maxAttempts: 2,
        baseDelayMs: 60,
        maxDelayMs: 240,
        shouldRetry: (error) =>
          !wc.isDestroyed() &&
          isPreviewOperationError(error) &&
          !(error.cause instanceof CapturePageTimeoutError) &&
          (deadlineAt === undefined || deadlineAt - deadlineClock() > 150),
        sleep: (ms) => new Promise((resolve) => { port.setTimeout(resolve, ms); }),
      },
    );
  };

  /** Page.captureScreenshot through the tab's control session (hidden popups, or a guest capturePage cannot serve). */
  const captureViaCdp = async (tabId: string, wc: Electron.WebContents, cdp: CdpTarget, deadlineAt: number | undefined): Promise<LiveImage> => {
    const reply = (await bounded(
      () => cdp.sendCommand("Page.captureScreenshot", { format: "jpeg", quality: LIVE_CDP_CAPTURE_QUALITY, fromSurface: true }),
      budget(LIVE_CAPTURE_ATTEMPT_TIMEOUT_MS, deadlineAt, timedOut("liveFrame.cdpCapture", tabId, wc)),
      timedOut("liveFrame.cdpCapture", tabId, wc),
    )) as { readonly data?: unknown } | undefined;
    if (wc.isDestroyed()) throw new PreviewWebContentsNotFoundError({ tabId, webContentsId: wc.id });
    if (typeof reply?.data !== "string" || reply.data.length === 0) throw new Error("Page.captureScreenshot returned no image data");
    const image = port.imageFromBuffer?.(Buffer.from(reply.data, "base64")) as LiveImage | undefined;
    if (!image || image.isEmpty?.() === true) throw new Error("Page.captureScreenshot returned an undecodable image");
    return image;
  };

  /** The CSS layout viewport, when the tab has a control session and time is left (the image's DIP size otherwise). */
  const cssViewport = async (cdp: CdpTarget | undefined, deadlineAt: number | undefined): Promise<{ width?: number; height?: number }> => {
    if (!cdp) return {};
    const expired = () => new Error("timeout");
    const metrics = (await Promise.resolve()
      .then(() => bounded(() => cdp.sendCommand("Page.getLayoutMetrics", {}), budget(LIVE_LAYOUT_METRICS_TIMEOUT_MS, deadlineAt, expired), expired))
      .catch(() => null)) as {
      readonly cssLayoutViewport?: { readonly clientWidth?: number; readonly clientHeight?: number };
    } | null;
    const viewport = metrics?.cssLayoutViewport;
    return {
      ...(typeof viewport?.clientWidth === "number" && viewport.clientWidth > 0 ? { width: viewport.clientWidth } : {}),
      ...(typeof viewport?.clientHeight === "number" && viewport.clientHeight > 0 ? { height: viewport.clientHeight } : {}),
    };
  };

  /** Captures one live JPEG (`wc.capturePage`, falling back to `Page.captureScreenshot` for hidden popups); returns null if it cannot fit `maxBytes`. */
  const captureLiveJpeg = (tabId: string, options: LiveJpegOptions): Promise<LiveJpeg | null> =>
    deps.screencast.withCaptureLock(tabId, async () => {
      const { deadlineAt } = options;
      const wc = deps.requireWebContents(tabId);
      const popup = deps.resolvePopup?.(tabId);
      const hiddenPopup = popup?.hidden === true && popup.webContents === wc;
      const consumer = Symbol("live-frame");
      // Queued behind another capture of this tab past the deadline: nobody waits for this frame any more.
      const wakeBudget = budget(LIVE_WAKE_TIMEOUT_MS, deadlineAt, timedOut("liveFrame.queued", tabId, wc));
      const started = deps.screencast.startFrameCapture(tabId, consumer);
      try {
        await bounded(() => started, wakeBudget, timedOut("liveFrame.wake", tabId, wc));
      } catch (error) {
        // A wake that answers late still registered this frame's capture: give it back then.
        void started.then(() => deps.screencast.stopFrameCapture(tabId, consumer)).catch(() => undefined);
        throw error;
      }
      try {
        const cdp = cdpOf(wc);
        let image: LiveImage;
        if (hiddenPopup && cdp) {
          image = await captureViaCdp(tabId, wc, cdp, deadlineAt);
        } else {
          try {
            image = await capturePageOnce(tabId, wc, deadlineAt);
          } catch (error) {
            if (!cdp || !isPreviewOperationError(error)) throw error;
            // A CDP timeout is reported as such; any other CDP failure reports the capturePage error.
            image = await captureViaCdp(tabId, wc, cdp, deadlineAt).catch((cdpError: unknown) =>
              Promise.reject(cdpError instanceof PreviewOperationError ? cdpError : error),
            );
          }
        }
        const dip = image.getSize?.();
        if (!image.resize || !image.toJPEG || dip === undefined) throw new Error("The live frame image cannot be scaled or encoded");
        const css = await cssViewport(cdp, deadlineAt);
        const known = css.width !== undefined && css.height !== undefined ? { width: css.width, height: css.height } : undefined;
        const frame = encodeLiveJpeg(image, known ?? dip, options);
        return frame === null || known === undefined ? frame : { ...frame, cssWidth: known.width, cssHeight: known.height };
      } finally {
        await deps.screencast.stopFrameCapture(tabId, consumer);
      }
    });

  return { captureLiveJpeg };
};

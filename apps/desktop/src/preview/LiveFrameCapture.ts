// The paired person's live frame (screen relay `live_frame`, owner report 2026-12-16: naver.com showed "Hidden while
// the page shows private content"). The frame is the guest's pixels as the person would see them on their own screen, as
// a bounded JPEG. It goes only to the person's live view (the host's browser live-frames hub: desktop, web, phone and
// peer panels), never to an agent: a screen cell cannot name live_frame (crates/goat2-host-screen/src/screen/tabs/
// method.rs). So it runs none of the agent screenshot's CaptureRedaction: nothing is masked, nothing is paused, no CDP
// session is needed (DevTools may be open) and a sign-in page, a busy portal or a cross-origin frame never turns the
// view private.
import { CapturePageTimeoutError, isPreviewOperationError, PreviewOperationError, PreviewWebContentsNotFoundError } from "./ManagerErrors.ts";
import type { ControlSessions } from "./ControlSession.ts";
import type { PreviewPort } from "./previewPort.ts";
import { readJpegDimensions, type Screencast } from "./Screencast.ts";

/**
 * One live frame stays inside the host's 2.5 s capture deadline (live_frames.rs CAPTURE_DEADLINE): one capturePage
 * attempt, at most one CDP capture, and the layout metrics, each bounded; the next frame is the retry.
 */
const LIVE_CAPTURE_ATTEMPT_TIMEOUT_MS = 1_000;
const LIVE_LAYOUT_METRICS_TIMEOUT_MS = 250;
/** JPEG quality of the browser's own CDP capture, before the frame is scaled and encoded again. */
const LIVE_CDP_CAPTURE_QUALITY = 90;
/** Lower qualities tried, then up to this many 3/4 downscales, until a frame fits maxBytes (ops_live.rs parity). */
const LIVE_FALLBACK_QUALITIES = [55, 40, 28] as const;
const LIVE_DOWNSCALE_STEPS = 4;

export interface LiveJpegOptions {
  readonly maxWidth: number;
  readonly quality: number;
  readonly maxBytes: number;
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
  resize?(options: { width?: number; height?: number; quality?: "good" | "better" | "best" }): LiveImage;
}

/**
 * Bounded JPEG of a captured image whose page is `size` wide and high (CSS px, else the image's DIP size): at most
 * maxWidth wide, quality then scale lowered until it fits maxBytes.
 */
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
  let width = Math.max(1, Math.min(Math.round(size.width), options.maxWidth));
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
}) => {
  const { port } = deps;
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

  /** One wc.capturePage attempt (works with DevTools open); an empty image is a failed attempt. */
  const capturePageOnce = async (tabId: string, wc: Electron.WebContents): Promise<LiveImage> => {
    const operation = "liveFrame.capturePage";
    const image = (await bounded(
      () => wc.capturePage().catch((cause: unknown) => Promise.reject(new PreviewOperationError({ operation, tabId, webContentsId: wc.id, cause }))),
      LIVE_CAPTURE_ATTEMPT_TIMEOUT_MS,
      timedOut(operation, tabId, wc),
    )) as LiveImage;
    if (wc.isDestroyed()) throw new PreviewWebContentsNotFoundError({ tabId, webContentsId: wc.id });
    if (image.isEmpty?.() === true) {
      throw new PreviewOperationError({ operation, tabId, webContentsId: wc.id, cause: new Error("capturePage returned an empty image") });
    }
    return image;
  };

  /** Page.captureScreenshot through the tab's control session (hidden popups, or a guest capturePage cannot serve). */
  const captureViaCdp = async (tabId: string, wc: Electron.WebContents, cdp: CdpTarget): Promise<LiveImage> => {
    const reply = (await bounded(
      () => cdp.sendCommand("Page.captureScreenshot", { format: "jpeg", quality: LIVE_CDP_CAPTURE_QUALITY, fromSurface: true }),
      LIVE_CAPTURE_ATTEMPT_TIMEOUT_MS,
      timedOut("liveFrame.cdpCapture", tabId, wc),
    )) as { readonly data?: unknown } | undefined;
    if (wc.isDestroyed()) throw new PreviewWebContentsNotFoundError({ tabId, webContentsId: wc.id });
    if (typeof reply?.data !== "string" || reply.data.length === 0) throw new Error("Page.captureScreenshot returned no image data");
    const image = port.imageFromBuffer?.(Buffer.from(reply.data, "base64")) as LiveImage | undefined;
    if (!image || image.isEmpty?.() === true) throw new Error("Page.captureScreenshot returned an undecodable image");
    return image;
  };

  /** The CSS layout viewport, when the tab has a control session (the image's DIP size otherwise). */
  const cssViewport = async (cdp: CdpTarget | undefined): Promise<{ width?: number; height?: number }> => {
    if (!cdp) return {};
    const metrics = (await bounded(() => cdp.sendCommand("Page.getLayoutMetrics", {}), LIVE_LAYOUT_METRICS_TIMEOUT_MS, () => new Error("timeout")).catch(() => null)) as {
      readonly cssLayoutViewport?: { readonly clientWidth?: number; readonly clientHeight?: number };
    } | null;
    const viewport = metrics?.cssLayoutViewport;
    return {
      ...(typeof viewport?.clientWidth === "number" && viewport.clientWidth > 0 ? { width: viewport.clientWidth } : {}),
      ...(typeof viewport?.clientHeight === "number" && viewport.clientHeight > 0 ? { height: viewport.clientHeight } : {}),
    };
  };

  /**
   * One live frame: one wc.capturePage attempt (works with DevTools open), Page.captureScreenshot for a hidden popup
   * or when capturePage cannot serve the guest. Null when it cannot be encoded within maxBytes. Throws the capture's error, or
   * when the image cannot be scaled or encoded at all.
   */
  const captureLiveJpeg = (tabId: string, options: LiveJpegOptions): Promise<LiveJpeg | null> =>
    deps.screencast.withCaptureLock(tabId, async () => {
      const wc = deps.requireWebContents(tabId);
      const popup = deps.resolvePopup?.(tabId);
      const hiddenPopup = popup?.hidden === true && popup.webContents === wc;
      const consumer = Symbol("live-frame");
      await deps.screencast.startFrameCapture(tabId, consumer);
      try {
        const cdp = cdpOf(wc);
        let image: LiveImage;
        if (hiddenPopup && cdp) {
          image = await captureViaCdp(tabId, wc, cdp);
        } else {
          try {
            image = await capturePageOnce(tabId, wc);
          } catch (error) {
            if (!cdp || !isPreviewOperationError(error)) throw error;
            // A CDP timeout is reported as such; any other CDP failure reports the capturePage error.
            image = await captureViaCdp(tabId, wc, cdp).catch((cdpError: unknown) =>
              Promise.reject(cdpError instanceof PreviewOperationError ? cdpError : error),
            );
          }
        }
        const dip = image.getSize?.();
        if (!image.resize || !image.toJPEG || dip === undefined) throw new Error("The live frame image cannot be scaled or encoded");
        const css = await cssViewport(cdp);
        const known = css.width !== undefined && css.height !== undefined ? { width: css.width, height: css.height } : undefined;
        const frame = encodeLiveJpeg(image, known ?? dip, options);
        return frame === null || known === undefined ? frame : { ...frame, cssWidth: known.width, cssHeight: known.height };
      } finally {
        await deps.screencast.stopFrameCapture(tabId, consumer);
      }
    });

  return { captureLiveJpeg };
};

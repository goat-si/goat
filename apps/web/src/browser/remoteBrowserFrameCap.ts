// DPR-aware HD frameCap negotiation for interactive RemoteBrowserLiveView streams.
// Keeps 1x displays on backward-compatible 960px / 125ms defaults while unlocking 1440px (1.5x)
// and 1920px (2x+ Retina) streams strictly bounded by byte & FPS budgets.
import { useSyncExternalStore } from "react";

export const LEGACY_LIVE_BROWSER_MAX_WIDTH = 960;
export const HD_LIVE_BROWSER_MID_WIDTH = 1_440;
export const HD_LIVE_BROWSER_MAX_WIDTH = 1_920;
export const MIN_LIVE_BROWSER_WIDTH = 16;
export const DEFAULT_LIVE_BROWSER_INTERVAL_MS = 125;
export const MIN_LIVE_BROWSER_INTERVAL_MS = 100;
export const MAX_LIVE_BROWSER_INTERVAL_MS = 5_000;
export const HD_MID_MIN_INTERVAL_MS = 125;
export const HD_FULL_MIN_INTERVAL_MS = 167;
export const MIN_LIVE_BROWSER_BYTES = 1_024;
export const MAX_LIVE_BROWSER_BYTES = 256 * 1024;
const HD_MID_MIN_BYTES = 128 * 1024;
const HD_FULL_MIN_BYTES = 192 * 1024;
const MAX_STREAM_BYTES_PER_SEC = 2_048 * 1024;
const MAX_POLL_FPS = 10;
const LOCAL_CAST_FPS = 45;

export interface RemoteBrowserFrameCapRequest {
  readonly cssWidth?: number;
  readonly maxWidth?: number;
  readonly dpr?: number;
  readonly maxBytes?: number;
  readonly maxFps?: number;
  readonly frameIntervalMs?: number;
}

export interface NegotiatedRemoteBrowserFrameCap {
  readonly maxWidth: number;
  readonly frameIntervalMs: number;
  readonly maxBytes: number;
  readonly dpr: number;
  readonly maxFps?: number;
}

function quantizeDisplayDpr(rawDpr: number | undefined): number {
  if (typeof rawDpr !== "number" || !Number.isFinite(rawDpr) || rawDpr <= 1) return 1;
  if (rawDpr <= 1.5) return 1.5;
  return 2;
}

function byteBudgetMaxWidth(maxBytes: number): number {
  if (maxBytes < HD_MID_MIN_BYTES) return LEGACY_LIVE_BROWSER_MAX_WIDTH;
  if (maxBytes < HD_FULL_MIN_BYTES) return HD_LIVE_BROWSER_MID_WIDTH;
  return HD_LIVE_BROWSER_MAX_WIDTH;
}

function fpsBudgetMaxWidth(maxFps: number | undefined): number {
  if (maxFps === undefined) return HD_LIVE_BROWSER_MAX_WIDTH;
  if (maxFps > 8) return LEGACY_LIVE_BROWSER_MAX_WIDTH;
  if (maxFps > 6) return HD_LIVE_BROWSER_MID_WIDTH;
  return HD_LIVE_BROWSER_MAX_WIDTH;
}

function widthMinIntervalMs(width: number): number {
  if (width > HD_LIVE_BROWSER_MID_WIDTH) return HD_FULL_MIN_INTERVAL_MS;
  if (width > LEGACY_LIVE_BROWSER_MAX_WIDTH) return HD_MID_MIN_INTERVAL_MS;
  return MIN_LIVE_BROWSER_INTERVAL_MS;
}

/**
 * Negotiates DPR-aware HD stream bounds strictly within byte, FPS, and sustained bandwidth
 * budgets. Quantizes DPR into stable tiers (`1`, `1.5`, `2`) so fractional zoom never churns
 * `useLiveDesktopFrame`'s subscription key or revokes active takeover control.
 */
export function negotiateRemoteBrowserFrameCap(
  request?: RemoteBrowserFrameCapRequest,
  view?: { displayDpr: number; isRemote: boolean },
): NegotiatedRemoteBrowserFrameCap {
  const dpr = quantizeDisplayDpr(request?.dpr ?? view?.displayDpr);
  const rawMaxBytes =
    typeof request?.maxBytes === "number" && Number.isFinite(request.maxBytes)
      ? Math.round(request.maxBytes)
      : MAX_LIVE_BROWSER_BYTES;
  const maxBytes = Math.max(MIN_LIVE_BROWSER_BYTES, Math.min(MAX_LIVE_BROWSER_BYTES, rawMaxBytes));

  const local = view?.isRemote === false;
  const canCast = local && maxBytes === MAX_LIVE_BROWSER_BYTES;
  const maxFps =
    typeof request?.maxFps === "number" && Number.isFinite(request.maxFps)
      ? Math.max(1, Math.min(canCast ? LOCAL_CAST_FPS : MAX_POLL_FPS, Math.round(request.maxFps)))
      : undefined;

  const explicitMaxWidth =
    typeof request?.maxWidth === "number" && Number.isFinite(request.maxWidth)
      ? Math.max(MIN_LIVE_BROWSER_WIDTH, Math.min(HD_LIVE_BROWSER_MAX_WIDTH, Math.round(request.maxWidth)))
      : HD_LIVE_BROWSER_MAX_WIDTH;

  const baseCssWidth =
    typeof request?.cssWidth === "number" && Number.isFinite(request.cssWidth) && request.cssWidth > 0
      ? Math.max(MIN_LIVE_BROWSER_WIDTH, Math.min(HD_LIVE_BROWSER_MAX_WIDTH, Math.round(request.cssWidth)))
      : LEGACY_LIVE_BROWSER_MAX_WIDTH;

  const desiredWidth = Math.min(Math.round(baseCssWidth * dpr), explicitMaxWidth);
  // Only a full-budget local cast uses adaptive quality instead of the JPEG width tiers.
  const cast = canCast && (maxFps ?? LOCAL_CAST_FPS) > MAX_POLL_FPS;
  const budgetWidthCap = Math.min(byteBudgetMaxWidth(maxBytes), fpsBudgetMaxWidth(cast ? undefined : maxFps));
  const maxWidth = Math.max(MIN_LIVE_BROWSER_WIDTH, Math.min(desiredWidth, budgetWidthCap));

  let frameIntervalMs =
    typeof request?.frameIntervalMs === "number" && Number.isFinite(request.frameIntervalMs)
      ? Math.max(MIN_LIVE_BROWSER_INTERVAL_MS, Math.min(MAX_LIVE_BROWSER_INTERVAL_MS, Math.round(request.frameIntervalMs)))
      : DEFAULT_LIVE_BROWSER_INTERVAL_MS;
  if (maxFps !== undefined) {
    frameIntervalMs = Math.max(frameIntervalMs, Math.ceil(1_000 / maxFps));
  }
  frameIntervalMs = Math.max(frameIntervalMs, widthMinIntervalMs(maxWidth));
  const bwMinIntervalMs = Math.ceil((maxBytes * 1_000) / MAX_STREAM_BYTES_PER_SEC);
  frameIntervalMs = Math.max(
    MIN_LIVE_BROWSER_INTERVAL_MS,
    Math.min(MAX_LIVE_BROWSER_INTERVAL_MS, Math.max(frameIntervalMs, bwMinIntervalMs)),
  );

  const cap = { maxWidth, frameIntervalMs, maxBytes, dpr };
  if (local && (canCast || maxFps !== undefined)) return { ...cap, maxFps: maxFps ?? LOCAL_CAST_FPS };
  return cap;
}

function readQuantizedDevicePixelRatio(): number {
  if (typeof window === "undefined") return 1;
  return quantizeDisplayDpr(window.devicePixelRatio);
}

function subscribeDevicePixelRatio(onChange: () => void): () => void {
  if (typeof window === "undefined") return () => undefined;
  let active = true;
  let media: MediaQueryList | null = null;

  const detachMedia = () => {
    if (media && typeof media.removeEventListener === "function") {
      media.removeEventListener("change", onMediaChange);
    }
    media = null;
  };

  const attachMedia = () => {
    detachMedia();
    if (!active || typeof window.matchMedia !== "function") return;
    const current =
      typeof window.devicePixelRatio === "number" &&
      Number.isFinite(window.devicePixelRatio) &&
      window.devicePixelRatio > 0
        ? window.devicePixelRatio
        : 1;
    const nextMedia = window.matchMedia(`(resolution: ${current}dppx)`);
    if (typeof nextMedia.addEventListener === "function") {
      media = nextMedia;
      media.addEventListener("change", onMediaChange);
    }
  };

  const onMediaChange = () => {
    attachMedia();
    onChange();
  };

  const onResize = () => {
    attachMedia();
    onChange();
  };

  window.addEventListener("resize", onResize);
  attachMedia();
  return () => {
    active = false;
    window.removeEventListener("resize", onResize);
    detachMedia();
  };
}

/** Reactive quantized display DPR hook using `useSyncExternalStore` (0 `useEffect`, React Compiler safe). */
export function useDevicePixelRatio(): number {
  return useSyncExternalStore(subscribeDevicePixelRatio, readQuantizedDevicePixelRatio, () => 1);
}

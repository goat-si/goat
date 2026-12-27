// DPR-aware HD frameCap negotiation and live-frame capture action for AutomationActions.
// Preserves backward-compatible 960px ceiling when caller omits `frameCap`, while allowing
// additive DPR-aware HD negotiation up to 1920px strictly bounded by byte & FPS budgets.
import {
  deadlineClock,
  refusal,
  type AgentTabRef,
  type AutomationRefusal,
  type CapturePngResult,
} from "./AutomationPort.ts";
import type { ActionContext } from "./AutomationActions.ts";

const MIN_LIVE_FRAME_WIDTH = 16;
const LEGACY_LIVE_FRAME_MAX_WIDTH = 960;
const HD_LIVE_FRAME_MAX_WIDTH = 1920;
const HD_1440_MAX_WIDTH = 1440;
const DEFAULT_LIVE_FRAME_QUALITY = 70;
const MIN_LIVE_FRAME_BYTES = 1024;
const MAX_LIVE_FRAME_BYTES = 256 * 1024;
const HD_1440_MIN_BYTES = 128 * 1024;
const HD_1920_MIN_BYTES = 192 * 1024;
const MIN_LIVE_FRAME_DPR = 1;
const MAX_LIVE_FRAME_DPR = 3;
const MIN_LIVE_FRAME_FPS = 1;
const MAX_LIVE_FRAME_FPS = 10;

export interface LiveFrameCap {
  readonly cssWidth?: number;
  readonly maxWidth?: number;
  readonly dpr?: number;
  readonly maxBytes?: number;
  readonly maxFps?: number;
}

export interface LiveFrameCaptureOptions {
  readonly deadlineAt?: number;
  readonly maxWidth?: number;
  readonly quality?: number;
  readonly maxBytes?: number;
  readonly allowHumanOwner?: boolean;
  readonly frameCap?: LiveFrameCap;
}

interface NegotiatedLiveFrameParams {
  readonly maxWidth: number;
  readonly quality: number;
  readonly maxBytes: number;
  /** Set when the viewer sent a frameCap: the capture may use this many device pixels per CSS pixel. */
  readonly dpr?: number;
}

function byteBudgetMaxWidth(maxBytes: number): number {
  if (maxBytes < HD_1440_MIN_BYTES) return LEGACY_LIVE_FRAME_MAX_WIDTH;
  if (maxBytes < HD_1920_MIN_BYTES) return HD_1440_MAX_WIDTH;
  return HD_LIVE_FRAME_MAX_WIDTH;
}

function fpsBudgetMaxWidth(maxFps: number | undefined): number {
  if (maxFps === undefined) return HD_LIVE_FRAME_MAX_WIDTH;
  if (maxFps > 8) return LEGACY_LIVE_FRAME_MAX_WIDTH;
  if (maxFps > 6) return HD_1440_MAX_WIDTH;
  return HD_LIVE_FRAME_MAX_WIDTH;
}

function isSafeIntInRange(value: unknown, min: number, max: number): value is number {
  return typeof value === "number" && Number.isSafeInteger(value) && value >= min && value <= max;
}

function negotiateLiveFrameParams(
  options?: LiveFrameCaptureOptions,
): NegotiatedLiveFrameParams | AutomationRefusal {
  const quality = options?.quality ?? DEFAULT_LIVE_FRAME_QUALITY;
  if (!isSafeIntInRange(quality, 1, 100)) {
    return refusal("params_not_allowed", "live_frame options out of bounds.");
  }

  const rawCap = options?.frameCap;
  if (rawCap === undefined) {
    const maxWidth = options?.maxWidth ?? LEGACY_LIVE_FRAME_MAX_WIDTH;
    const maxBytes = options?.maxBytes ?? MAX_LIVE_FRAME_BYTES;
    if (
      !isSafeIntInRange(maxWidth, MIN_LIVE_FRAME_WIDTH, LEGACY_LIVE_FRAME_MAX_WIDTH) ||
      !isSafeIntInRange(maxBytes, MIN_LIVE_FRAME_BYTES, MAX_LIVE_FRAME_BYTES)
    ) {
      return refusal("params_not_allowed", "live_frame options out of bounds.");
    }
    return { maxWidth, quality, maxBytes };
  }

  if (typeof rawCap !== "object" || rawCap === null || Array.isArray(rawCap)) {
    return refusal("params_not_allowed", "live_frame frameCap must be an object.");
  }

  const dpr = rawCap.dpr ?? MIN_LIVE_FRAME_DPR;
  if (typeof dpr !== "number" || !Number.isFinite(dpr) || dpr < MIN_LIVE_FRAME_DPR || dpr > MAX_LIVE_FRAME_DPR) {
    return refusal("params_not_allowed", "live_frame frameCap.dpr out of bounds.");
  }
  if (rawCap.cssWidth !== undefined && !isSafeIntInRange(rawCap.cssWidth, MIN_LIVE_FRAME_WIDTH, HD_LIVE_FRAME_MAX_WIDTH)) {
    return refusal("params_not_allowed", "live_frame frameCap.cssWidth out of bounds.");
  }
  if (rawCap.maxWidth !== undefined && !isSafeIntInRange(rawCap.maxWidth, MIN_LIVE_FRAME_WIDTH, HD_LIVE_FRAME_MAX_WIDTH)) {
    return refusal("params_not_allowed", "live_frame frameCap.maxWidth out of bounds.");
  }
  if (rawCap.maxBytes !== undefined && !isSafeIntInRange(rawCap.maxBytes, MIN_LIVE_FRAME_BYTES, MAX_LIVE_FRAME_BYTES)) {
    return refusal("params_not_allowed", "live_frame frameCap.maxBytes out of bounds.");
  }
  if (rawCap.maxFps !== undefined && !isSafeIntInRange(rawCap.maxFps, MIN_LIVE_FRAME_FPS, MAX_LIVE_FRAME_FPS)) {
    return refusal("params_not_allowed", "live_frame frameCap.maxFps out of bounds.");
  }
  if (options?.maxWidth !== undefined && !isSafeIntInRange(options.maxWidth, MIN_LIVE_FRAME_WIDTH, HD_LIVE_FRAME_MAX_WIDTH)) {
    return refusal("params_not_allowed", "live_frame maxWidth out of bounds.");
  }
  if (options?.maxBytes !== undefined && !isSafeIntInRange(options.maxBytes, MIN_LIVE_FRAME_BYTES, MAX_LIVE_FRAME_BYTES)) {
    return refusal("params_not_allowed", "live_frame maxBytes out of bounds.");
  }

  const maxBytes = Math.min(options?.maxBytes ?? MAX_LIVE_FRAME_BYTES, rawCap.maxBytes ?? MAX_LIVE_FRAME_BYTES);
  const explicitCeiling = Math.min(
    options?.maxWidth ?? HD_LIVE_FRAME_MAX_WIDTH,
    rawCap.maxWidth ?? HD_LIVE_FRAME_MAX_WIDTH,
  );
  const desiredWidth =
    rawCap.cssWidth !== undefined
      ? Math.min(Math.round(rawCap.cssWidth * dpr), explicitCeiling)
      : rawCap.maxWidth !== undefined || options?.maxWidth !== undefined
        ? explicitCeiling
        : Math.round(LEGACY_LIVE_FRAME_MAX_WIDTH * dpr);

  const budgetCeiling = Math.min(byteBudgetMaxWidth(maxBytes), fpsBudgetMaxWidth(rawCap.maxFps));
  const maxWidth = Math.max(MIN_LIVE_FRAME_WIDTH, Math.min(desiredWidth, budgetCeiling));
  return { maxWidth, quality, maxBytes, dpr };
}

/**
 * The paired person's own live frame (`live_frame`, host-only: a screen cell cannot name it). It shows the page as
 * the person would see it, so it skips the agent screenshot's CaptureRedaction and secret fence: a sign-in page, a
 * page an agent filled, a busy portal or a tab with DevTools open is drawn, never turned "private".
 */
export function createCaptureLiveFrameAction(ctx: ActionContext) {
  return async (
    ref: AgentTabRef,
    options?: LiveFrameCaptureOptions,
  ): Promise<CapturePngResult | AutomationRefusal> => {
    const allowHumanOwner = options?.allowHumanOwner === true;
    const checkLive = (targetRef: AgentTabRef) =>
      ctx.liveForLiveFrame ? ctx.liveForLiveFrame(targetRef, allowHumanOwner) : ctx.live(targetRef);
    const checked = checkLive(ref);
    if ("kind" in checked) return checked;
    const negotiated = negotiateLiveFrameParams(options);
    if ("kind" in negotiated) return negotiated;
    const { maxWidth, quality, maxBytes, dpr } = negotiated;
    if (options?.deadlineAt !== undefined && deadlineClock() >= options.deadlineAt) {
      return refusal("expired", "The deadline passed before the browser acted.");
    }
    const captureLiveJpeg = ctx.tabs.captureLiveJpeg;
    if (!captureLiveJpeg) return refusal("unavailable", "Live frame capture is not wired on this desktop build.");
    // The deadline also bounds the wait behind another capture of this tab and every step after it.
    const captured = await captureLiveJpeg(ref.tabId, {
      maxWidth,
      quality,
      maxBytes,
      ...(dpr !== undefined ? { dpr } : {}),
      ...(options?.deadlineAt !== undefined ? { deadlineAt: options.deadlineAt } : {}),
    });
    if (captured === "image_too_large") return refusal("image_too_large", "The live frame exceeded the byte budget.");
    if (captured === "capture_timeout") return refusal("capture_timeout", "The live frame timed out waiting for a rendered frame; try again.");
    if (captured === "capture_surface_unavailable") return refusal("capture_surface_unavailable", "The browser tab display surface was unavailable for live capture; try again.");
    if (captured === "unavailable") return refusal("unavailable", "The live frame capture failed; try again.");
    if (captured === null) return refusal("tab_closed", `Tab ${ref.tabId} has no live page.`);
    // The tab may have closed or changed hands (a local person took it) while the pixels were taken.
    const recheck = checkLive(ref);
    if ("kind" in recheck) return recheck;
    if (captured.jpeg.byteLength === 0 || captured.jpeg.byteLength > maxBytes) {
      return refusal("image_too_large", "The live frame exceeded the byte budget.");
    }
    return {
      png: captured.jpeg,
      width: captured.width,
      height: captured.height,
      ...(captured.cssWidth !== undefined ? { cssWidth: captured.cssWidth } : {}),
      ...(captured.cssHeight !== undefined ? { cssHeight: captured.cssHeight } : {}),
      mimeType: "image/jpeg",
    };
  };
}

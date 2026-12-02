// Redacted hover-preview thumbnail capture helper for built-in browser tabs.
// Captures a compact blurred JPEG (~320px wide, Q60) on navigation settle, tab hide/switch,
// or agent action settle, while skipping private tabs, sensitive URLs, and password-bearing pages.
import type { AgentCursorSnapshot } from "@goat2/contracts-rs";
import { useEffect, useRef } from "react";
import type { PreviewBridge } from "../../../components/preview/previewBridge";
import { selectTabAgentCursorPhase, useAgentCursorStore } from "../browser/agentCursorStore";
import {
  clearSpacePreviewThumbnail,
  isSensitivePreviewUrl,
  setSpacePreviewPrivate,
  setSpacePreviewThumbnail,
} from "./spacePreviewModel";

export const SPACE_THUMBNAIL_MAX_WIDTH = 320;
export const SPACE_THUMBNAIL_JPEG_QUALITY = 0.6;
export const SPACE_THUMBNAIL_BLUR_PX = 1.5;
const NAV_SETTLE_DELAY_MS = 250;
const MIN_CAPTURE_INTERVAL_MS = 1_500;

const SENSITIVE_DOM_CHECK_SCRIPT = `(() => {
  try {
    const sel = 'input[type="password"], input[autocomplete*="cc-"], input[autocomplete="one-time-code"], [data-sensitive], [data-private]';
    if (document.querySelector(sel)) return true;
    const frames = document.querySelectorAll('iframe');
    for (const frame of frames) {
      try {
        const doc = frame.contentDocument;
        if (doc && doc.querySelector(sel)) return true;
      } catch {
        // Cross-origin frame: check src conservatively for auth/payment paths.
        const src = String(frame.getAttribute('src') || '').toLowerCase();
        if (/(login|signin|sign-in|auth|oauth|checkout|payment|billing|bank|password|vault)/.test(src)) {
          return true;
        }
      }
    }
    return false;
  } catch {
    return true;
  }
})()`;

interface CapturableNativeImage {
  readonly isEmpty?: () => boolean;
  readonly getSize?: () => { readonly width: number; readonly height: number };
  readonly resize?: (options: { readonly width?: number; readonly height?: number }) => CapturableNativeImage;
  readonly toDataURL: () => string;
  readonly toJPEG?: (quality: number) => Uint8Array;
}

interface CapturableWebviewElement extends HTMLElement {
  readonly capturePage?: () => Promise<CapturableNativeImage | null | undefined>;
  readonly executeJavaScript?: (code: string, userGesture?: boolean) => Promise<unknown>;
}

function escapeAttr(value: string): string {
  if (typeof CSS !== "undefined" && typeof CSS.escape === "function") return CSS.escape(value);
  return value.replaceAll("\\", "\\\\").replaceAll('"', '\\"');
}

function findCapturableWebview(runtimeTabId: string): CapturableWebviewElement | null {
  if (typeof document === "undefined") return null;
  return document.querySelector<CapturableWebviewElement>(
    `webview[data-preview-tab="${escapeAttr(runtimeTabId)}"]`,
  );
}

function uint8ToBase64(bytes: Uint8Array): string {
  let binary = "";
  for (let i = 0; i < bytes.length; i += 1) {
    binary += String.fromCharCode(bytes[i]!);
  }
  return btoa(binary);
}

async function renderBlurredThumbnailDataUrl(sourceDataUrl: string): Promise<string | null> {
  if (typeof document === "undefined" || typeof Image === "undefined") {
    return null;
  }
  return new Promise<string | null>((resolve) => {
    const img = new Image();
    img.onload = () => {
      try {
        const naturalWidth = img.naturalWidth || img.width;
        const naturalHeight = img.naturalHeight || img.height;
        if (naturalWidth <= 0 || naturalHeight <= 0) {
          resolve(null);
          return;
        }
        const targetWidth = Math.min(SPACE_THUMBNAIL_MAX_WIDTH, naturalWidth);
        const targetHeight = Math.max(1, Math.round((naturalHeight / naturalWidth) * targetWidth));
        const canvas = document.createElement("canvas");
        canvas.width = targetWidth;
        canvas.height = targetHeight;
        const ctx = canvas.getContext("2d");
        if (!ctx) {
          resolve(null);
          return;
        }
        if ("filter" in ctx) {
          ctx.filter = `blur(${SPACE_THUMBNAIL_BLUR_PX}px)`;
        }
        ctx.drawImage(img, 0, 0, targetWidth, targetHeight);
        const jpeg = canvas.toDataURL("image/jpeg", SPACE_THUMBNAIL_JPEG_QUALITY);
        resolve(jpeg.startsWith("data:image/jpeg") ? jpeg : null);
      } catch {
        resolve(null);
      }
    };
    img.onerror = () => resolve(null);
    img.src = sourceDataUrl;
  });
}

async function encodeNativeImageToThumbnail(image: CapturableNativeImage): Promise<string | null> {
  if (image.isEmpty?.()) return null;
  const size = image.getSize?.();
  const resized =
    typeof image.resize === "function" && (!size || size.width > SPACE_THUMBNAIL_MAX_WIDTH)
      ? image.resize({ width: SPACE_THUMBNAIL_MAX_WIDTH })
      : image;

  const rawDataUrl =
    typeof resized.toJPEG === "function"
      ? `data:image/jpeg;base64,${uint8ToBase64(resized.toJPEG(Math.round(SPACE_THUMBNAIL_JPEG_QUALITY * 100)))}`
      : resized.toDataURL();

  if (!rawDataUrl || !rawDataUrl.startsWith("data:image/")) return null;
  return renderBlurredThumbnailDataUrl(rawDataUrl);
}

export interface CaptureSpacePreviewThumbnailInput {
  readonly threadId: string;
  readonly tabId: string | null;
  readonly runtimeTabId: string;
  readonly url: string | null;
  readonly isPrivate: boolean;
  readonly isStillCurrent?: () => boolean;
}

/**
 * Captures a compact blurred JPEG preview for the tab and stores it in spacePreviewModel.
 * Skips and clears cached previews for private tabs, sensitive URLs, and password-bearing pages.
 */
export async function captureSpacePreviewThumbnail(
  input: CaptureSpacePreviewThumbnailInput,
): Promise<string | null> {
  const { threadId, tabId, runtimeTabId, url, isPrivate, isStillCurrent } = input;
  if (isPrivate || isSensitivePreviewUrl(url)) {
    setSpacePreviewPrivate(threadId, tabId, true);
    return null;
  }

  const webview = findCapturableWebview(runtimeTabId);
  if (!webview || typeof webview.capturePage !== "function") {
    return null;
  }

  if (typeof webview.executeJavaScript !== "function") {
    clearSpacePreviewThumbnail(threadId, tabId);
    return null;
  }

  try {
    const hasSensitiveFields = await webview.executeJavaScript(SENSITIVE_DOM_CHECK_SCRIPT, false);
    if (hasSensitiveFields !== false) {
      setSpacePreviewPrivate(threadId, tabId, true);
      return null;
    }
  } catch {
    // Fail closed when sensitive-field inspection cannot be verified.
    clearSpacePreviewThumbnail(threadId, tabId);
    return null;
  }

  if (isStillCurrent && !isStillCurrent()) return null;

  try {
    const captured = await webview.capturePage();
    if (!captured) return null;
    if (isStillCurrent && !isStillCurrent()) return null;
    const dataUrl = await encodeNativeImageToThumbnail(captured);
    if (!dataUrl) return null;
    if (isStillCurrent && !isStillCurrent()) return null;
    setSpacePreviewThumbnail(threadId, tabId, dataUrl);
    return dataUrl;
  } catch {
    return null;
  }
}

export interface UseSpacePreviewThumbnailCaptureInput {
  readonly bridge: PreviewBridge | null;
  readonly threadId: string;
  readonly tabId: string | null;
  readonly runtimeTabId: string | null;
  readonly url: string;
  readonly visible: boolean;
  readonly loading: boolean;
  readonly settled: boolean;
  readonly unreachable: boolean;
  readonly controller: "human" | "agent" | "none";
}

function isActiveAgentPhase(phase: AgentCursorSnapshot["phase"] | null): boolean {
  return phase === "moving" || phase === "acting";
}

/**
 * Wires automatic space thumbnail capture for a mounted browser tab on navigation settle,
 * tab hide/switch, and agent action settle while honoring privacy/redaction rules.
 */
export function useSpacePreviewThumbnailCapture(input: UseSpacePreviewThumbnailCaptureInput): void {
  const { bridge, threadId, tabId, runtimeTabId, url, visible, loading, settled, unreachable, controller } = input;
  const cursorPhase = useAgentCursorStore((state) =>
    selectTabAgentCursorPhase(state.byThreadId, threadId, tabId, runtimeTabId),
  );

  const privateRef = useRef(false);
  const latestRef = useRef({ threadId, tabId, runtimeTabId, url, visible, settled, unreachable });
  latestRef.current = { threadId, tabId, runtimeTabId, url, visible, settled, unreachable };
  const lastCaptureRef = useRef<{ readonly url: string; readonly at: number }>({ url: "", at: 0 });
  const prevVisibleRef = useRef(visible);
  const prevAgentBusyRef = useRef(controller === "agent" || isActiveAgentPhase(cursorPhase));
  const captureSeqRef = useRef(0);

  const runCapture = (force: boolean) => {
    const current = latestRef.current;
    if (!current.runtimeTabId || !current.settled || current.unreachable) return;
    if (privateRef.current || isSensitivePreviewUrl(current.url)) {
      setSpacePreviewPrivate(current.threadId, current.tabId, true);
      return;
    }
    const now = Date.now();
    if (
      !force &&
      lastCaptureRef.current.url === current.url &&
      now - lastCaptureRef.current.at < MIN_CAPTURE_INTERVAL_MS
    ) {
      return;
    }
    lastCaptureRef.current = { url: current.url, at: now };
    const seq = ++captureSeqRef.current;
    const expectedUrl = current.url;
    const expectedRuntimeTabId = current.runtimeTabId;
    void captureSpacePreviewThumbnail({
      threadId: current.threadId,
      tabId: current.tabId,
      runtimeTabId: expectedRuntimeTabId,
      url: expectedUrl,
      isPrivate: privateRef.current,
      isStillCurrent: () =>
        captureSeqRef.current === seq &&
        !privateRef.current &&
        latestRef.current.runtimeTabId === expectedRuntimeTabId &&
        latestRef.current.url === expectedUrl &&
        !isSensitivePreviewUrl(latestRef.current.url),
    });
  };

  // ratchet-allow react-effect-hooks -- listens to desktop private-tab events to clear cached hover thumbnails immediately
  useEffect(() => {
    privateRef.current = false;
    if (!bridge?.recording?.onInput || !runtimeTabId) return;
    return bridge.recording.onInput((event) => {
      if (event.tabId !== runtimeTabId || event.input.type !== "private") return;
      privateRef.current = event.input.private;
      if (event.input.private) {
        captureSeqRef.current += 1;
        setSpacePreviewPrivate(threadId, tabId, true);
      } else {
        setSpacePreviewPrivate(threadId, tabId, false);
      }
    });
  }, [bridge, runtimeTabId, threadId, tabId]);

  // ratchet-allow react-effect-hooks -- captures on navigation settle, clears on sensitive/unreachable pages, and captures before tab switch/unmount
  useEffect(() => {
    if (!runtimeTabId) return;
    if (!url || unreachable) {
      captureSeqRef.current += 1;
      clearSpacePreviewThumbnail(threadId, tabId);
      return;
    }
    if (privateRef.current || isSensitivePreviewUrl(url)) {
      captureSeqRef.current += 1;
      setSpacePreviewPrivate(threadId, tabId, true);
      return;
    }
    setSpacePreviewPrivate(threadId, tabId, false);

    if (!visible || loading || !settled) return;
    const timer = setTimeout(() => {
      runCapture(false);
    }, NAV_SETTLE_DELAY_MS);
    return () => {
      clearTimeout(timer);
    };
  }, [runtimeTabId, threadId, tabId, url, visible, loading, settled, unreachable]);

  // ratchet-allow react-effect-hooks -- captures a fresh snapshot when the tab hides or switches away
  useEffect(() => {
    const wasVisible = prevVisibleRef.current;
    prevVisibleRef.current = visible;
    if (wasVisible && !visible && settled && !unreachable && !loading) {
      runCapture(true);
    }
  }, [visible, settled, unreachable, loading]);

  // ratchet-allow react-effect-hooks -- captures a fresh snapshot when an agent action settles on this tab
  useEffect(() => {
    const isAgentBusy = controller === "agent" || isActiveAgentPhase(cursorPhase);
    const wasBusy = prevAgentBusyRef.current;
    prevAgentBusyRef.current = isAgentBusy;
    if (!wasBusy || isAgentBusy || !visible || !settled || loading || unreachable) return;
    const timer = setTimeout(() => {
      runCapture(false);
    }, NAV_SETTLE_DELAY_MS);
    return () => {
      clearTimeout(timer);
    };
  }, [controller, cursorPhase, visible, settled, loading, unreachable]);
}

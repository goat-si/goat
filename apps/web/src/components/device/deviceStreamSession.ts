import { createCanvasFrameSink, type DeviceFrameSink } from "~/device/frame.ts";
import type { DuoControlState } from "@goat2/client/runtime/device/duoControl";
import {
  createDeviceStreamClient,
  type DeviceHardwareButton,
  type DeviceScreenSize,
  type DeviceStreamClient,
  type DeviceStreamStatus,
} from "~/device/stream.ts";
import type { DeviceHubAccess } from "@goat2/client/runtime/device/hubAccess";
import type { DevicePlatform, EnvironmentId } from "@goat2/contracts";
import { Atom } from "effect/reactivity";

import { createHevcStreamClient } from "~/device/hevcStreamClient";
import { physicalStreamReaction, type DeviceCurtain } from "~/device/physicalStreamErrors";
import {
  devicePhysicalAct,
  devicePhysicalInputTicket,
  refreshDeviceHubAccess,
  type PhysicalIosInputCommand,
  type PhysicalIosOrientation,
} from "~/state/device";
import "../../i18n/groups/surfaceView.ts";
import { webT } from "../../i18n/index.ts";

export interface DeviceStreamState {
  readonly status: DeviceStreamStatus;
  readonly detail: string | undefined;
  /** A frame arrived during this session, so a reconnect can keep showing it. */
  readonly hasFrame: boolean;
  readonly screen: DeviceScreenSize | null;
  readonly mjpegUrl: string | null;
  readonly mjpegGeneration: number;
  readonly input: { readonly connected: boolean; readonly detail?: string };
  readonly duoControl: DuoControlState;
  readonly phoneUnavailable: boolean;
  readonly streamError?: { readonly code: string; readonly message: string } | null;
  /** True when live HEVC streaming is unavailable and the panel fell back to bounded adaptive snapshots. */
  readonly snapshotFallback?: boolean;
  /** Why the host holds the picture back. The preview returns by itself; this is never a stream failure. */
  readonly curtain?: DeviceCurtain | null;
  /** Informational status from an input refusal, cleared on the next accepted input. */
  readonly secureScreen: boolean;
}

export interface DeviceStreamSession {
  readonly stream: DeviceStreamClient;
  /** The stream draws here; the view mounts it and the 3D viewers sample it. */
  readonly canvas: HTMLCanvasElement;
  readonly setFrameListener: (listener: (() => void) | null) => void;
  /** Optional direct GPU frame sink (e.g. WebGL2 texSubImage2D) to bypass 2D canvas copies in 3D mode. */
  readonly setDirectFrameSink: (sink: DeviceFrameSink | null) => void;
  /** Called when the hub rejects a Duo control, so the 3D viewer drops its optimistic pose. */
  readonly setControlRejectedListener: (listener: (() => void) | null) => void;
  readonly markPhoneUnavailable: () => void;
  readonly reconnect: () => void;
  /** Tries live video now while snapshots stay on screen. Only streams that fall back to snapshots have it. */
  readonly retryLiveVideo?: () => void;
  readonly state: DeviceStreamState;
}

export interface DeviceStreamKey {
  readonly environmentId: EnvironmentId;
  readonly hostId: string;
  readonly platform: DevicePlatform;
  readonly deviceId: string;
  readonly physical?: boolean;
  readonly access: DeviceHubAccess;
  /** Each mounted view owns its own client: one canvas cannot be in two places. */
  readonly viewId: string;
}

const PHYSICAL_TAP_THRESHOLD = 0.015;
const PHYSICAL_SWIPE_MIN_MS = 80;
const PHYSICAL_SWIPE_MAX_MS = 1200;
const PHYSICAL_INPUT_RECONNECT_BASE_MS = 500;
const PHYSICAL_INPUT_RECONNECT_MAX_MS = 8_000;
const SNAPSHOT_FALLBACK_INTERACTION_DELAY_MS = 250;
const SNAPSHOT_FALLBACK_IDLE_BACKOFF_MS = [1_500, 2_500, 4_000] as const;
const SNAPSHOT_FALLBACK_ERROR_BACKOFF_MS = 3_000;
const SNAPSHOT_FALLBACK_FETCH_TIMEOUT_MS = 10_000;
const SNAPSHOT_FAILURES_BEFORE_ERROR = 5;
export const TICKET_REFRESH_COOLDOWN_MS = 30_000;
const physicalLastTicketRefreshAt = new Map<string, number>();

function canRefreshPhysicalTicket(deviceKey: string, now = Date.now()): boolean {
  const lastAt = physicalLastTicketRefreshAt.get(deviceKey);
  return lastAt === undefined || now - lastAt >= TICKET_REFRESH_COOLDOWN_MS;
}

function markPhysicalTicketRefreshed(deviceKey: string, now = Date.now()): void {
  if (physicalLastTicketRefreshAt.size > 64) {
    for (const [entryKey, ts] of physicalLastTicketRefreshAt) {
      if (now - ts >= TICKET_REFRESH_COOLDOWN_MS) physicalLastTicketRefreshAt.delete(entryKey);
    }
  }
  physicalLastTicketRefreshAt.set(deviceKey, now);
}

function resetPhysicalTicketRefreshCooldown(deviceKey: string): void {
  physicalLastTicketRefreshAt.delete(deviceKey);
}
const PHYSICAL_TRANSIENT_WS_REFUSAL_CODES = new Set([
  "control_disabled",
  "device_locked",
  "secure_screen_active",
  "incoming_call_active",
  "blocked_bundle",
  "device_paused",
  "control_lock_held",
  "stale_screen",
]);

function physicalIosWsOrigin(wsBase: string): string {
  try {
    return new URL(wsBase).origin;
  } catch {
    return wsBase.replace(/\/api\/device-hub\/?$/u, "").replace(/\/+$/u, "");
  }
}

export function buildPhysicalIosHevcUrl(access: DeviceHubAccess, deviceId: string): string {
  const origin = physicalIosWsOrigin(access.wsBase);
  // A browser cannot read the HTTP answer that refuses a WebSocket, so ask for the reason as a frame.
  const params = new URLSearchParams({ format: "annexb", refusals: "frame" });
  const wsTicket = access.query.wsTicket;
  if (wsTicket) params.set("wsTicket", wsTicket);
  return `${origin}/api/device/physical-ios/${encodeURIComponent(deviceId)}/stream.hevc?${params.toString()}`;
}

export function buildPhysicalIosInputUrl(
  access: DeviceHubAccess,
  deviceId: string,
  inputTicket?: string,
): string {
  const origin = physicalIosWsOrigin(access.wsBase);
  const base = `${origin}/api/device/physical-ios/${encodeURIComponent(deviceId)}/input`;
  return inputTicket ? `${base}?inputTicket=${encodeURIComponent(inputTicket)}` : base;
}

export function buildPhysicalIosScreenshotUrl(access: DeviceHubAccess, deviceId: string): string {
  let origin: string;
  try {
    origin = new URL(access.httpBase).origin;
  } catch {
    origin = access.httpBase.replace(/\/api\/device-hub\/?$/u, "").replace(/\/+$/u, "");
  }
  const wsTicket = access.query.wsTicket;
  const query = wsTicket ? `?wsTicket=${encodeURIComponent(wsTicket)}` : "";
  return `${origin}/api/device/physical-ios/${encodeURIComponent(deviceId)}/screenshot${query}`;
}

const PHYSICAL_IOS_BUTTON_NAMES: Readonly<Partial<Record<DeviceHardwareButton, string>>> = {
  home: "home",
  power: "lock",
  volumeUp: "volume-up",
  volumeDown: "volume-down",
  appSwitcher: "app-switcher",
  controlCenter: "control-center",
  notificationCenter: "notification-center",
};

function mapPhysicalIosKey(event: KeyboardEvent): PhysicalIosInputCommand | null {
  const modifiers: string[] = [];
  if (event.metaKey) modifiers.push("meta");
  if (event.ctrlKey) modifiers.push("ctrl");
  if (event.altKey) modifiers.push("alt");
  if (event.shiftKey) modifiers.push("shift");
  if (event.key.length === 1 && !event.metaKey && !event.ctrlKey && !event.altKey) {
    return { type: "typeText", text: event.key };
  }
  const specialKeys = new Set([
    "Enter",
    "Backspace",
    "Tab",
    "Escape",
    "Delete",
    "ArrowUp",
    "ArrowDown",
    "ArrowLeft",
    "ArrowRight",
    "Home",
    "End",
    "PageUp",
    "PageDown",
  ]);
  if (event.key === " ") return { type: "keyPress", key: "Space", modifiers };
  if (specialKeys.has(event.key) || (event.key.length === 1 && modifiers.length > 0)) {
    return { type: "keyPress", key: event.key, modifiers };
  }
  return null;
}

const SNAPSHOT_UNAVAILABLE = "snapshot_unavailable";

/** The code and message of a refused screenshot; the host words both for people. */
async function readRefusal(response: Response): Promise<{ readonly code: string; readonly message: string }> {
  try {
    const body: unknown = await response.json();
    if (typeof body === "object" && body !== null && "code" in body && typeof body.code === "string") {
      const message = "message" in body && typeof body.message === "string" ? body.message : webT("surfaceView.noPicture");
      return { code: body.code, message };
    }
  } catch {
    // Not JSON: the answer names no reason.
  }
  return { code: SNAPSHOT_UNAVAILABLE, message: webT("surfaceView.noPicture") };
}

function createPhysicalIosStreamClient(
  key: DeviceStreamKey,
  frameSink: DeviceFrameSink,
  callbacks: {
    readonly onStatus: (status: DeviceStreamStatus, detail?: string) => void;
    readonly onScreen: (screen: DeviceScreenSize) => void;
    readonly onUnauthorized: () => void;
    readonly onInputConnected: (connected: boolean, detail?: string) => void;
    /** The device accepted an input (WS `ok: true` or a successful HTTP act): the only signal that ends M13's latch. */
    readonly onInputAccepted: () => void;
    readonly onStreamError: (error: { code: string; message: string }) => void;
    readonly onSnapshotFallback: (active: boolean) => void;
    readonly onCurtain: (curtain: DeviceCurtain | null) => void;
    readonly onPictureCleared: () => void;
  },
): DeviceStreamClient & { readonly retryLiveVideo: () => void } {
  const deviceKey = deviceScreenKey(key.environmentId, key.hostId, key.deviceId);
  let stopped = true;
  let streaming = false;
  let lastSize: { width: number; height: number } | null = null;
  let currentOrientation: PhysicalIosOrientation = "portrait";
  let activeTouch: { startX: number; startY: number; curX: number; curY: number; startedAt: number } | null =
    null;
  let activeWsTouch = false;
  let inputSocket: WebSocket | null = null;
  // M13 freshness for HTTP acts: the last act sent, and the last act already sent when a secure refusal arrived.
  let httpActSeq = 0;
  let secureRefusalFloor = 0;
  let wsActSeq = 0;
  let wsSecureRefusalFloor = 0;
  const wsPendingActSeqs: number[] = [];
  let inputConnectGen = 0;
  let inputTicketAbort: AbortController | null = null;
  let inputConnecting = false;
  let inputReconnectTimer: ReturnType<typeof setTimeout> | null = null;
  let inputReconnectAttempt = 0;
  let pendingTouchMove: { x: number; y: number } | null = null;
  let pendingTouchMoveRaf: number | null = null;
  let snapshotFallbackActive = false;
  let snapshotGen = 0;
  let snapshotInFlight = false;
  let snapshotPendingImmediate = false;
  let snapshotIdleStep = 0;
  let snapshotTimer: ReturnType<typeof setTimeout> | null = null;
  let snapshotAbort: AbortController | null = null;
  let snapshotVisibilityHandler: (() => void) | null = null;
  let snapshotFailures = 0;
  let snapshotErrorShown = false;
  let curtain: DeviceCurtain | null = null;
  /** The picture on screen came from live video, so it says nothing about the screen once video is gone. */
  let pictureIsLive = false;
  let liveWanted = false;

  const clearPicture = () => {
    frameSink.reclaim?.();
    streaming = false;
    pictureIsLive = false;
    callbacks.onPictureCleared();
  };

  const isDocumentHidden = () =>
    typeof document !== "undefined" && document.visibilityState === "hidden";

  const detachSnapshotVisibilityListener = () => {
    if (snapshotVisibilityHandler && typeof document !== "undefined") {
      document.removeEventListener("visibilitychange", snapshotVisibilityHandler);
      snapshotVisibilityHandler = null;
    }
  };

  const stopSnapshotFallback = () => {
    snapshotGen++;
    snapshotFallbackActive = false;
    snapshotInFlight = false;
    snapshotPendingImmediate = false;
    snapshotIdleStep = 0;
    detachSnapshotVisibilityListener();
    if (snapshotTimer !== null) {
      clearTimeout(snapshotTimer);
      snapshotTimer = null;
    }
    if (snapshotAbort !== null) {
      snapshotAbort.abort();
      snapshotAbort = null;
    }
  };

  const decodeAndPresentSnapshotBlob = async (blob: Blob, gen: number): Promise<boolean> => {
    if (stopped || !snapshotFallbackActive || gen !== snapshotGen || isDocumentHidden()) return false;
    if (typeof createImageBitmap === "function") {
      let bitmap: ImageBitmap | null = null;
      try {
        bitmap = await createImageBitmap(blob);
        if (stopped || !snapshotFallbackActive || gen !== snapshotGen || isDocumentHidden()) return false;
        return presentSnapshot(bitmap, bitmap.width, bitmap.height);
      } finally {
        bitmap?.close();
      }
    }
    if (typeof Image === "function" && typeof URL !== "undefined" && typeof URL.createObjectURL === "function") {
      const objectUrl = URL.createObjectURL(blob);
      try {
        const img = new Image();
        const loaded = await new Promise<boolean>((resolve) => {
          img.onload = () => resolve(true);
          img.onerror = () => resolve(false);
          img.src = objectUrl;
        });
        if (!loaded || stopped || !snapshotFallbackActive || gen !== snapshotGen || isDocumentHidden()) return false;
        return presentSnapshot(img, img.naturalWidth || img.width, img.naturalHeight || img.height);
      } finally {
        if (typeof URL.revokeObjectURL === "function") URL.revokeObjectURL(objectUrl);
      }
    }
    return false;
  };

  const scheduleNextSnapshot = (delayMs: number, gen: number) => {
    if (stopped || !snapshotFallbackActive || gen !== snapshotGen) return;
    if (snapshotTimer !== null) {
      clearTimeout(snapshotTimer);
      snapshotTimer = null;
    }
    snapshotTimer = setTimeout(() => {
      snapshotTimer = null;
      void pollSnapshotOnce(gen);
    }, delayMs);
  };

  const pollSnapshotOnce = async (gen: number): Promise<void> => {
    if (stopped || !snapshotFallbackActive || gen !== snapshotGen || snapshotInFlight) return;
    if (typeof document !== "undefined" && document.visibilityState === "hidden") {
      return;
    }
    if (typeof fetch !== "function") {
      callbacks.onStreamError({
        code: "video_stream_unavailable",
        message: webT("surfaceView.noVideoNoScreenshots"),
      });
      return;
    }
    snapshotInFlight = true;
    snapshotPendingImmediate = false;
    const controller = typeof AbortController === "function" ? new AbortController() : null;
    snapshotAbort = controller;
    let timeoutHandle: ReturnType<typeof setTimeout> | null = null;
    if (controller) {
      timeoutHandle = setTimeout(() => {
        timeoutHandle = null;
        controller.abort();
      }, SNAPSHOT_FALLBACK_FETCH_TIMEOUT_MS);
    }
    let nextDelay: number =
      SNAPSHOT_FALLBACK_IDLE_BACKOFF_MS[
        Math.min(snapshotIdleStep, SNAPSHOT_FALLBACK_IDLE_BACKOFF_MS.length - 1)
      ] ?? 4_000;
    try {
      const response = await fetch(buildPhysicalIosScreenshotUrl(key.access, key.deviceId), {
        method: "GET",
        cache: "no-store",
        credentials: key.access.credentials ? "include" : "same-origin",
        ...(controller ? { signal: controller.signal } : {}),
      });
      if (stopped || !snapshotFallbackActive || gen !== snapshotGen) return;
      if (response.status === 401) {
        if (key.access.query.wsTicket && canRefreshPhysicalTicket(deviceKey)) {
          markPhysicalTicketRefreshed(deviceKey);
          callbacks.onUnauthorized();
        }
        nextDelay = SNAPSHOT_FALLBACK_ERROR_BACKOFF_MS;
        return;
      }
      if (response.status === 423 || response.status === 403) {
        // Fail closed immediately BEFORE awaiting body read: clear canvas pixels,
        // advance both HTTP and WS refusal floors so older in-flight input completions
        // across either transport cannot clear the latch, and latch secureScreen right away.
        frameSink.reclaim?.();
        secureRefusalFloor = httpActSeq;
        wsSecureRefusalFloor = wsActSeq;
        const initialCode = response.status === 423 ? "device_locked" : "secure_screen_active";
        callbacks.onInputConnected(true, initialCode);
        try {
          const text = await response.text();
          if (stopped || !snapshotFallbackActive || gen !== snapshotGen) return;
          let refinedCode = initialCode;
          if (/\bsecure_screen_active\b/u.test(text)) refinedCode = "secure_screen_active";
          else if (/\bdevice_locked\b/u.test(text)) refinedCode = "device_locked";
          if (refinedCode !== initialCode) {
            secureRefusalFloor = httpActSeq;
            wsSecureRefusalFloor = wsActSeq;
            callbacks.onInputConnected(true, refinedCode);
          }
        } catch {
          // Keep status-derived fail-closed code already latched above.
        }
        nextDelay = SNAPSHOT_FALLBACK_ERROR_BACKOFF_MS;
        return;
      }
      if (!response.ok) {
        nextDelay = SNAPSHOT_FALLBACK_ERROR_BACKOFF_MS;
        const refusal = await readRefusal(response);
        if (stopped || !snapshotFallbackActive || gen !== snapshotGen) return;
        snapshotFailed(refusal.code, refusal.message);
        return;
      }
      const contentType = response.headers.get("content-type") ?? "";
      if (contentType && !contentType.toLowerCase().startsWith("image/")) {
        nextDelay = SNAPSHOT_FALLBACK_ERROR_BACKOFF_MS;
        snapshotFailed(SNAPSHOT_UNAVAILABLE, webT("surfaceView.noPicture"));
        return;
      }
      const blob = await response.blob();
      if (stopped || !snapshotFallbackActive || gen !== snapshotGen || isDocumentHidden()) return;
      if (blob.size > 0) {
        const presented = await decodeAndPresentSnapshotBlob(blob, gen);
        if (presented) {
          nextDelay =
            SNAPSHOT_FALLBACK_IDLE_BACKOFF_MS[snapshotIdleStep] ??
            SNAPSHOT_FALLBACK_IDLE_BACKOFF_MS[SNAPSHOT_FALLBACK_IDLE_BACKOFF_MS.length - 1] ??
            4_000;
          snapshotIdleStep = Math.min(snapshotIdleStep + 1, SNAPSHOT_FALLBACK_IDLE_BACKOFF_MS.length - 1);
        } else if (!stopped && snapshotFallbackActive && gen === snapshotGen) {
          nextDelay = SNAPSHOT_FALLBACK_ERROR_BACKOFF_MS;
          snapshotFailed(SNAPSHOT_UNAVAILABLE, webT("surfaceView.noPicture"));
        }
      }
    } catch {
      if (stopped || !snapshotFallbackActive || gen !== snapshotGen) return;
      nextDelay = SNAPSHOT_FALLBACK_ERROR_BACKOFF_MS;
      snapshotFailed(SNAPSHOT_UNAVAILABLE, webT("surfaceView.noPicture"));
    } finally {
      if (timeoutHandle !== null) clearTimeout(timeoutHandle);
      if (snapshotAbort === controller) snapshotAbort = null;
      if (gen === snapshotGen) {
        snapshotInFlight = false;
        if (!stopped && snapshotFallbackActive && !isDocumentHidden()) {
          const delay = snapshotPendingImmediate ? SNAPSHOT_FALLBACK_INTERACTION_DELAY_MS : nextDelay;
          snapshotPendingImmediate = false;
          scheduleNextSnapshot(delay, gen);
        }
      }
    }
  };

  /** Forgets a snapshot that was already asked for, and asks for a new one a little later. */
  const dropPendingSnapshot = () => {
    if (!snapshotFallbackActive) return;
    const gen = ++snapshotGen;
    snapshotInFlight = false;
    snapshotPendingImmediate = false;
    snapshotAbort?.abort();
    snapshotAbort = null;
    if (!isDocumentHidden()) scheduleNextSnapshot(SNAPSHOT_FALLBACK_ERROR_BACKOFF_MS, gen);
  };

  /** An error the person has to act on replaces a curtain, which would promise that the picture returns by itself. */
  const showError = (error: { readonly code: string; readonly message: string }) => {
    curtain = null;
    callbacks.onStreamError(error);
  };

  /** Holds the picture back. Only a picture asked for after this moment may show again. */
  const raiseCurtain = (reason: DeviceCurtain) => {
    dropPendingSnapshot();
    if (curtain === reason) return;
    curtain = reason;
    clearPicture();
    callbacks.onCurtain(reason);
  };

  const snapshotFailed = (code: string, message: string) => {
    const reaction = physicalStreamReaction(code);
    if (reaction.kind === "curtain") {
      snapshotFailures = 0;
      const wasHeld = curtain !== null;
      raiseCurtain(reaction.curtain);
      // Frames of a socket opened before the curtain do not count.
      if (!wasHeld && liveWanted) {
        hevc.stop();
        hevc.start();
      }
      return;
    }
    snapshotFailures++;
    if (curtain !== null && reaction.kind !== "error") return;
    if (pictureIsLive || (streaming && snapshotFailures >= 2)) clearPicture();
    if (reaction.kind === "error" || snapshotFailures >= SNAPSHOT_FAILURES_BEFORE_ERROR) {
      snapshotErrorShown = true;
      showError({ code, message });
    }
  };

  const triggerSnapshotInteractionRefresh = () => {
    if (stopped || !snapshotFallbackActive) return;
    if (isDocumentHidden()) return;
    snapshotIdleStep = 0;
    if (snapshotInFlight) {
      snapshotPendingImmediate = true;
      return;
    }
    scheduleNextSnapshot(SNAPSHOT_FALLBACK_INTERACTION_DELAY_MS, snapshotGen);
  };

  const startSnapshotFallback = () => {
    if (stopped || snapshotFallbackActive) return;
    if (pictureIsLive) clearPicture();
    snapshotFallbackActive = true;
    snapshotFailures = 0;
    snapshotErrorShown = false;
    const gen = ++snapshotGen;
    snapshotIdleStep = 0;
    snapshotPendingImmediate = false;
    detachSnapshotVisibilityListener();
    if (typeof document !== "undefined") {
      snapshotVisibilityHandler = () => {
        if (stopped || !snapshotFallbackActive) return;
        if (isDocumentHidden()) {
          // Bump generation so any in-flight decode (e.g. createImageBitmap) cannot present
          // stale pixels after hiding or block a future resume.
          snapshotGen++;
          snapshotInFlight = false;
          snapshotPendingImmediate = false;
          if (snapshotTimer !== null) {
            clearTimeout(snapshotTimer);
            snapshotTimer = null;
          }
          if (snapshotAbort !== null) {
            snapshotAbort.abort();
            snapshotAbort = null;
          }
        } else {
          const resumeGen = ++snapshotGen;
          snapshotInFlight = false;
          snapshotIdleStep = 0;
          snapshotPendingImmediate = false;
          if (snapshotTimer !== null) {
            clearTimeout(snapshotTimer);
            snapshotTimer = null;
          }
          if (snapshotAbort !== null) {
            snapshotAbort.abort();
            snapshotAbort = null;
          }
          void pollSnapshotOnce(resumeGen);
        }
      };
      document.addEventListener("visibilitychange", snapshotVisibilityHandler);
    }
    callbacks.onSnapshotFallback(true);
    callbacks.onStatus("connecting", webT("surfaceView.loadingSnapshotView"));
    void pollSnapshotOnce(gen);
  };

  const clearPendingTouchMove = () => {
    if (pendingTouchMoveRaf !== null && typeof cancelAnimationFrame === "function") {
      cancelAnimationFrame(pendingTouchMoveRaf);
    }
    pendingTouchMoveRaf = null;
    pendingTouchMove = null;
  };

  const clearInputReconnectTimer = () => {
    if (inputReconnectTimer !== null) {
      clearTimeout(inputReconnectTimer);
      inputReconnectTimer = null;
    }
  };

  const closeInputSocket = () => {
    inputConnectGen++;
    inputConnecting = false;
    wsPendingActSeqs.length = 0;
    clearInputReconnectTimer();
    if (inputTicketAbort !== null) {
      inputTicketAbort.abort();
      inputTicketAbort = null;
    }
    const ws = inputSocket;
    inputSocket = null;
    if (ws) {
      ws.onopen = null;
      ws.onmessage = null;
      ws.onerror = null;
      ws.onclose = null;
      try {
        ws.close();
      } catch {
        // Ignore close errors during teardown.
      }
    }
  };

  const isInputWsOpen = (): boolean =>
    !stopped &&
    inputSocket !== null &&
    typeof WebSocket === "function" &&
    inputSocket.readyState === WebSocket.OPEN;

  const scheduleInputReconnect = () => {
    if (stopped || inputReconnectTimer !== null || inputConnecting || isInputWsOpen()) return;
    const exponent = Math.min(inputReconnectAttempt, 4);
    const delayMs = Math.min(
      PHYSICAL_INPUT_RECONNECT_MAX_MS,
      PHYSICAL_INPUT_RECONNECT_BASE_MS * 2 ** exponent,
    );
    inputReconnectAttempt = Math.min(inputReconnectAttempt + 1, 10);
    inputReconnectTimer = setTimeout(() => {
      inputReconnectTimer = null;
      if (!stopped) openInputSocket();
    }, delayMs);
  };

  const sendInputWs = (payload: unknown): boolean => {
    if (!isInputWsOpen() || inputSocket === null) return false;
    try {
      inputSocket.send(JSON.stringify(payload));
      wsPendingActSeqs.push(++wsActSeq);
      return true;
    } catch {
      return false;
    }
  };

  const openInputSocket = () => {
    if (stopped || typeof WebSocket !== "function") return;
    closeInputSocket();
    const gen = ++inputConnectGen;
    inputConnecting = true;
    const abort = typeof AbortController === "function" ? new AbortController() : null;
    inputTicketAbort = abort;

    const connectWithTicket = (ticket?: string) => {
      if (stopped || gen !== inputConnectGen) return;
      let ws: WebSocket;
      try {
        ws = new WebSocket(buildPhysicalIosInputUrl(key.access, key.deviceId, ticket));
      } catch {
        inputConnecting = false;
        scheduleInputReconnect();
        return;
      }
      inputSocket = ws;
      ws.onopen = () => {
        if (stopped || inputSocket !== ws) return;
        inputConnecting = false;
        inputReconnectAttempt = 0;
        clearInputReconnectTimer();
        callbacks.onInputConnected(true);
      };
      ws.onmessage = (event) => {
        if (stopped || inputSocket !== ws || typeof event.data !== "string") return;
        try {
          const parsed: unknown = JSON.parse(event.data);
          if (typeof parsed !== "object" || parsed === null) return;
          const record = parsed as Record<string, unknown>;
          if (record.ok === true) {
            const ackSeq = wsPendingActSeqs.shift();
            callbacks.onInputConnected(true);
            if (wsSecureRefusalFloor === 0 || (ackSeq !== undefined && ackSeq > wsSecureRefusalFloor)) {
              callbacks.onInputAccepted();
            }
            return;
          }
          if (record.ok === false) {
            wsPendingActSeqs.shift();
            const code = typeof record.code === "string" ? record.code.trim() : "";
            const message =
              typeof record.message === "string" && record.message.trim().length > 0
                ? record.message
                : typeof record.error === "string" && record.error.trim().length > 0
                  ? record.error
                  : webT("surfaceView.physicalInputFailed");
            if (code === "control_disabled" || /control_disabled|control is disabled/iu.test(message)) {
              callbacks.onInputConnected(true, "control_disabled");
            } else if (PHYSICAL_TRANSIENT_WS_REFUSAL_CODES.has(code)) {
              if (SECURE_SCREEN_INPUT_CODES.has(code)) secureRefusalFloor = httpActSeq;
              callbacks.onInputConnected(true, code || message);
            } else {
              callbacks.onInputConnected(false, message);
            }
          }
        } catch {
          // Ignore malformed WS responses.
        }
      };
      ws.onerror = () => {
        if (inputSocket !== ws) return;
        // Stay on HTTP fallback if the WS transport fails.
      };
      ws.onclose = () => {
        if (inputSocket !== ws) return;
        inputSocket = null;
        inputConnecting = false;
        wsPendingActSeqs.length = 0;
        clearPendingTouchMove();
        if (!stopped) scheduleInputReconnect();
      };
    };

    void devicePhysicalInputTicket(key.deviceId, abort?.signal)
      .then((res) => {
        if (inputTicketAbort === abort) inputTicketAbort = null;
        if (stopped || gen !== inputConnectGen) return;
        if (typeof res?.ticket === "string" && res.ticket.length > 0) {
          connectWithTicket(res.ticket);
        } else {
          inputConnecting = false;
          scheduleInputReconnect();
        }
      })
      .catch(() => {
        if (inputTicketAbort === abort) inputTicketAbort = null;
        if (stopped || gen !== inputConnectGen) return;
        inputConnecting = false;
        scheduleInputReconnect();
      });
  };

  const trackedSink: DeviceFrameSink = {
    present(source, width, height) {
      const ok = frameSink.present(source, width, height);
      if (ok && width > 0 && height > 0) {
        resetPhysicalTicketRefreshCooldown(deviceKey);
        if (!lastSize || lastSize.width !== width || lastSize.height !== height) {
          lastSize = { width, height };
          currentOrientation = width > height ? "landscape_left" : "portrait";
          callbacks.onScreen({
            width,
            height,
            orientation: currentOrientation,
          });
        }
        if (curtain !== null) {
          curtain = null;
          callbacks.onCurtain(null);
        }
        if (!streaming || snapshotErrorShown) {
          streaming = true;
          callbacks.onStatus("streaming");
        }
      }
      return ok;
    },
  };

  const presentSnapshot = (source: CanvasImageSource, width: number, height: number): boolean => {
    if (!trackedSink.present(source, width, height)) return false;
    pictureIsLive = false;
    snapshotFailures = 0;
    if (snapshotErrorShown) {
      snapshotErrorShown = false;
      callbacks.onSnapshotFallback(true);
    }
    return true;
  };

  /** The first live frame ends snapshot mode. */
  const liveSink: DeviceFrameSink = {
    present(source, width, height) {
      if (!trackedSink.present(source, width, height)) return false;
      pictureIsLive = true;
      if (snapshotFallbackActive) {
        stopSnapshotFallback();
        snapshotErrorShown = false;
        callbacks.onSnapshotFallback(false);
      }
      return true;
    },
  };

  const hevc = createHevcStreamClient({
    url: buildPhysicalIosHevcUrl(key.access, key.deviceId),
    sink: liveSink,
    framing: "annexb",
    maxDecodeQueueSize: 8,
    onDegraded: startSnapshotFallback,
    onStreamError(error) {
      if (stopped) return "stop";
      const reaction = physicalStreamReaction(error.code);
      switch (reaction.kind) {
        case "retry":
          return "retry";
        case "curtain":
          raiseCurtain(reaction.curtain);
          startSnapshotFallback();
          return "slow";
        case "snapshots":
          if (!reaction.live) {
            liveWanted = false;
            hevc.stop();
          }
          startSnapshotFallback();
          return reaction.live ? "slow" : "stop";
        case "error":
          liveWanted = false;
          stopSnapshotFallback();
          showError(error);
          return "stop";
      }
    },
    onReconnecting(_attempt, detail, opened) {
      // Snapshots stay on screen while live video tries again; their own requests notice an expired ticket.
      if (stopped || snapshotFallbackActive) return;
      streaming = false;
      // A socket that opened had a valid ticket. A refresh starts a new session with new retry budgets, so asking for
      // one after every stop would retry forever.
      if (opened !== true && key.access.query.wsTicket && canRefreshPhysicalTicket(deviceKey)) {
        markPhysicalTicketRefreshed(deviceKey);
        callbacks.onUnauthorized();
      }
      const message =
        detail instanceof Error && detail.message
          ? detail.message
          : webT("surfaceView.reconnectingPhysicalIos");
      callbacks.onStatus("connecting", message);
    },
    // This browser cannot decode or draw the video: snapshots need neither.
    onFallback() {
      if (stopped) return;
      liveWanted = false;
      startSnapshotFallback();
    },
  });

  const dispatchCommand = (
    command: PhysicalIosInputCommand,
    orientation?: PhysicalIosOrientation,
  ) => {
    if (stopped) return;
    if (sendInputWs(command)) return;
    // HTTP acts run concurrently, so a success proves the screen is clear only if the request was sent after the
    // latest secure-screen refusal (M13); an older request answering late says nothing about the screen now.
    const seq = ++httpActSeq;
    void devicePhysicalAct({
      udid: key.deviceId,
      command,
      ...(orientation !== undefined ? { orientation } : {}),
    })
      .then(() => {
        if (stopped) return;
        callbacks.onInputConnected(true);
        if (seq > secureRefusalFloor) callbacks.onInputAccepted();
        if (!isInputWsOpen() && !inputConnecting) {
          clearInputReconnectTimer();
          inputReconnectAttempt = 0;
          openInputSocket();
        }
      })
      .catch((cause: unknown) => {
        if (stopped) return;
        const message = cause instanceof Error ? cause.message : webT("surfaceView.physicalInputFailed");
        // The HTTP layer (seam/state/device.ts deviceHttpRequest) keeps only the server's message; the host words a
        // lock and a secure screen alike as "Device is locked" (goat2-host-device physical_ios DeviceLocked).
        const code =
          typeof cause === "object" && cause !== null && "code" in cause && typeof cause.code === "string"
            ? cause.code
            : (/\b(device_locked|secure_screen_active)\b/u.exec(message)?.[1] ??
              (/\bdevice is locked\b/iu.test(message) ? "device_locked" : ""));
        if (SECURE_SCREEN_INPUT_CODES.has(code)) {
          secureRefusalFloor = httpActSeq;
          wsSecureRefusalFloor = wsActSeq;
          callbacks.onInputConnected(true, code);
          return;
        }
        if (/control_disabled|control is disabled/iu.test(message) || (typeof cause === "object" && cause !== null && "code" in cause && cause.code === "control_disabled")) {
          callbacks.onInputConnected(true, "control_disabled");
          return;
        }
        if (/\b401\b|unauthorized/iu.test(message)) {
          callbacks.onUnauthorized();
        }
        callbacks.onInputConnected(false, message);
      });
  };

  return {
    start() {
      stopped = false;
      streaming = false;
      lastSize = null;
      currentOrientation = "portrait";
      activeTouch = null;
      activeWsTouch = false;
      inputReconnectAttempt = 0;
      clearInputReconnectTimer();
      clearPendingTouchMove();
      stopSnapshotFallback();
      curtain = null;
      pictureIsLive = false;
      liveWanted = true;
      callbacks.onCurtain(null);
      callbacks.onSnapshotFallback(false);
      callbacks.onStatus("connecting");
      callbacks.onInputConnected(true);
      hevc.start();
      openInputSocket();
    },
    stop() {
      stopped = true;
      streaming = false;
      activeTouch = null;
      activeWsTouch = false;
      inputReconnectAttempt = 0;
      clearPendingTouchMove();
      stopSnapshotFallback();
      closeInputSocket();
      hevc.stop();
    },
    retryLiveVideo() {
      if (stopped) return;
      liveWanted = true;
      hevc.stop();
      hevc.start();
    },
    setMjpegImage() {},
    sendTouch(phase, x, y) {
      if (stopped) return;
      if (isInputWsOpen()) {
        if (phase === "begin") {
          clearPendingTouchMove();
          activeTouch = null;
          activeWsTouch = true;
          sendInputWs({
            type: "touchBegin",
            contactId: 0,
            x,
            y,
            orientation: currentOrientation,
          });
          return;
        }
        if (phase === "move") {
          if (typeof requestAnimationFrame === "function") {
            pendingTouchMove = { x, y };
            if (pendingTouchMoveRaf === null) {
              pendingTouchMoveRaf = requestAnimationFrame(() => {
                pendingTouchMoveRaf = null;
                const latest = pendingTouchMove;
                pendingTouchMove = null;
                if (latest) {
                  sendInputWs({
                    type: "touchMove",
                    contactId: 0,
                    x: latest.x,
                    y: latest.y,
                    orientation: currentOrientation,
                  });
                }
              });
            }
          } else {
            sendInputWs({
              type: "touchMove",
              contactId: 0,
              x,
              y,
              orientation: currentOrientation,
            });
          }
          return;
        }
        if (phase === "cancel") {
          clearPendingTouchMove();
          activeTouch = null;
          activeWsTouch = false;
          sendInputWs({ type: "touchCancel", contactId: 0 });
          return;
        }
        clearPendingTouchMove();
        activeTouch = null;
        activeWsTouch = false;
        sendInputWs({
          type: "touchEnd",
          contactId: 0,
          x,
          y,
          orientation: currentOrientation,
        });
        triggerSnapshotInteractionRefresh();
        return;
      }

      if (phase === "begin") {
        clearPendingTouchMove();
        activeWsTouch = false;
        activeTouch = { startX: x, startY: y, curX: x, curY: y, startedAt: Date.now() };
        return;
      }
      if (phase === "move") {
        if (activeTouch) {
          activeTouch.curX = x;
          activeTouch.curY = y;
        }
        return;
      }
      if (phase === "cancel") {
        clearPendingTouchMove();
        activeTouch = null;
        activeWsTouch = false;
        return;
      }
      clearPendingTouchMove();
      const touch = activeTouch;
      activeTouch = null;
      if (activeWsTouch) {
        activeWsTouch = false;
        return;
      }
      if (!touch) {
        dispatchCommand({ type: "tap", x, y }, currentOrientation);
        triggerSnapshotInteractionRefresh();
        return;
      }
      const dist = Math.hypot(x - touch.startX, y - touch.startY);
      if (dist < PHYSICAL_TAP_THRESHOLD) {
        dispatchCommand({ type: "tap", x, y }, currentOrientation);
        triggerSnapshotInteractionRefresh();
      } else {
        const durationMs = Math.min(
          PHYSICAL_SWIPE_MAX_MS,
          Math.max(PHYSICAL_SWIPE_MIN_MS, Date.now() - touch.startedAt),
        );
        dispatchCommand(
          {
            type: "swipe",
            x1: touch.startX,
            y1: touch.startY,
            x2: x,
            y2: y,
            durationMs,
          },
          currentOrientation,
        );
        triggerSnapshotInteractionRefresh();
      }
    },
    sendKey(event, phase) {
      if (phase !== "down") return;
      const command = mapPhysicalIosKey(event);
      if (command) {
        dispatchCommand(command);
        triggerSnapshotInteractionRefresh();
      }
    },
    sendText(text) {
      if (!text) return;
      dispatchCommand({ type: "typeText", text });
      triggerSnapshotInteractionRefresh();
    },
    pressButton(button: DeviceHardwareButton) {
      const name = PHYSICAL_IOS_BUTTON_NAMES[button];
      if (name) {
        dispatchCommand({ type: "button", name });
        triggerSnapshotInteractionRefresh();
      }
    },
    rotate() {},
    setOrientation() {},
    controlDuo() {},
    setDuoPanels() {},
    sendRawTouch() {},
  };
}

/** Input refusals that mean the screen itself must not be shown (goat2-phone and physical iOS refusal codes). */
export const SECURE_SCREEN_INPUT_CODES: ReadonlySet<string> = new Set(["device_locked", "secure_screen_active"]);

export const IDLE_DEVICE_STREAM_STATE: DeviceStreamState = {
  status: "connecting",
  detail: undefined,
  hasFrame: false,
  screen: null,
  mjpegUrl: null,
  mjpegGeneration: 0,
  input: { connected: false },
  duoControl: { pending: false, requested: null, error: null },
  phoneUnavailable: false,
  snapshotFallback: false,
  curtain: null,
  secureScreen: false,
};

export const deviceScreenKey = (environmentId: EnvironmentId, hostId: string, deviceId: string) =>
  `${environmentId}\u0000${hostId}\u0000${deviceId}`;

/**
 * The screen one view's stream last reported, null while that view streams nothing.
 * Keyed by view, not device: two views of one device stream independently, and one
 * ending must not clear the other's size. The mini player lays out its frame from it.
 */
export const deviceStreamScreenAtom = Atom.family((viewId: string) =>
  Atom.make<DeviceScreenSize | null>(null).pipe(Atom.withLabel(`device-stream-screen:${viewId}`)),
);

/** A device's video and input connection, live while a view reads it. */
export const deviceStreamSessionAtom = Atom.family((key: DeviceStreamKey) =>
  Atom.make((get): DeviceStreamSession => {
    const screenAtom = deviceStreamScreenAtom(key.viewId);
    const canvas = document.createElement("canvas");
    canvas.style.display = "block";
    canvas.style.width = "100%";
    canvas.style.height = "100%";
    let frameListener: (() => void) | null = null;
    let directFrameSink: DeviceFrameSink | null = null;
    let controlRejectedListener: (() => void) | null = null;
    let disposed = false;
    let state = IDLE_DEVICE_STREAM_STATE;
    let session: DeviceStreamSession;
    const canvasSink = createCanvasFrameSink(canvas, () => frameListener?.());
    const frameSink: DeviceFrameSink = {
      present(source, width, height) {
        if (directFrameSink?.present(source, width, height)) return true;
        return canvasSink.present(source, width, height);
      },
      reclaim() {
        directFrameSink?.reclaim?.();
        canvasSink.reclaim?.();
        canvas.width = 0;
        canvas.height = 0;
      },
    };
    const update = (patch: Partial<DeviceStreamState>) => {
      state = { ...state, ...patch };
      session = { ...session, state };
      get.setSelf(session);
    };
    // A secure-screen refusal latches; only an accepted input ends it (a reconnect, a drop or another refusal says
    // nothing about the screen).
    const applyInput = (connected: boolean, detail?: string) => {
      const secureScreen = state.secureScreen || (detail !== undefined && SECURE_SCREEN_INPUT_CODES.has(detail));
      update({ input: { connected, ...(detail ? { detail } : {}) }, secureScreen });
    };
    const acceptInput = () => {
      if (state.secureScreen) update({ secureScreen: false });
    };
    const physicalClient =
      key.physical && key.platform === "ios"
        ? createPhysicalIosStreamClient(key, frameSink, {
            onStatus: (status, detail) =>
              update({ status, detail, ...(status === "streaming" ? { hasFrame: true, streamError: null } : {}) }),
            onScreen: (screen) => {
              get.set(screenAtom, screen);
              update({ screen });
            },
            onUnauthorized: () => refreshDeviceHubAccess(key.environmentId),
            onStreamError: (streamError) => update({ streamError, status: "error", snapshotFallback: false, curtain: null }),
            onSnapshotFallback: (snapshotFallback) => update({ snapshotFallback, ...(snapshotFallback ? { streamError: null } : {}) }),
            onCurtain: (curtain) =>
              update({ curtain, ...(curtain ? { streamError: null, status: "connecting", detail: undefined } : {}) }),
            onPictureCleared: () =>
              update({ hasFrame: false, ...(state.status === "streaming" ? { status: "connecting", detail: undefined } : {}) }),
            onInputConnected: applyInput,
            onInputAccepted: acceptInput,
          })
        : null;
    const client =
      physicalClient ??
      createDeviceStreamClient(
            { platform: key.platform, deviceId: key.deviceId, access: key.access },
            frameSink,
            {
              onDuoControl: (duoControl) => {
                if (duoControl.error && duoControl.error !== state.duoControl.error)
                  controlRejectedListener?.();
                update({ duoControl });
              },
              onDuoUnavailable: () => update({ phoneUnavailable: true }),
              onStatus: (status, detail) =>
                update({ status, detail, ...(status === "streaming" ? { hasFrame: true } : {}) }),
              onScreen: (screen) => {
                get.set(screenAtom, screen);
                update({ screen });
              },
              onUnauthorized: () => refreshDeviceHubAccess(key.environmentId),
              onMjpegFallback: (mjpegUrl) =>
                update({ mjpegUrl, mjpegGeneration: state.mjpegGeneration + 1 }),
              onCanvasVideo: () => update({ mjpegUrl: null }),
              onSnapshotFallback: (snapshotFallback) => update({ snapshotFallback }),
              onCurtain: (curtain) => update({ curtain, ...(curtain ? { hasFrame: false } : {}) }),
              onPictureCleared: () => update({ hasFrame: false }),
              onInputConnected: applyInput,
            },
          );
    session = {
      stream: client,
      canvas,
      setFrameListener: (listener) => {
        frameListener = listener;
      },
      setDirectFrameSink: (sink) => {
        directFrameSink = sink;
      },
      setControlRejectedListener: (listener) => {
        controlRejectedListener = listener;
      },
      markPhoneUnavailable: () => update({ phoneUnavailable: true }),
      ...(physicalClient ? { retryLiveVideo: physicalClient.retryLiveVideo } : {}),
      reconnect: () => {
        if (disposed) return;
        client.stop();
        update({ phoneUnavailable: false, streamError: null });
        if (key.physical && key.platform === "ios") {
          resetPhysicalTicketRefreshCooldown(
            deviceScreenKey(key.environmentId, key.hostId, key.deviceId),
          );
          refreshDeviceHubAccess(key.environmentId);
          if (key.access.query.wsTicket) {
            update({ status: "connecting", detail: webT("surfaceView.refreshingTicket") });
            return;
          }
        }
        client.start();
      },
      state,
    };
    get.addFinalizer(() => {
      disposed = true;
      client.stop();
      canvasSink.dispose?.();
      frameListener = null;
      directFrameSink = null;
      controlRejectedListener = null;
      canvas.width = 0;
      canvas.height = 0;
      get.registry.set(screenAtom, null);
    });
    client.start();
    return session;
  }).pipe(Atom.withLabel(`device-stream:${key.platform}:${key.deviceId}`)),
);

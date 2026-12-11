import { createCanvasFrameSink, type DeviceFrameSink } from "~/runtime-overrides/client-runtime/device/frame.ts";
import type { DuoControlState } from "@goat2/client-runtime/device/duo-control";
import {
  createDeviceStreamClient,
  type DeviceHardwareButton,
  type DeviceScreenSize,
  type DeviceStreamClient,
  type DeviceStreamStatus,
} from "~/runtime-overrides/client-runtime/device/stream.ts";
import type { DeviceHubAccess } from "~/runtime-overrides/client-runtime/state/deviceHubAccess.ts";
import type { DevicePlatform, EnvironmentId } from "@goat2/contracts";
import { Atom } from "effect/reactivity";

import { createHevcStreamClient } from "~/device/hevcStreamClient";
import {
  devicePhysicalAct,
  devicePhysicalInputTicket,
  refreshDeviceHubAccess,
  type PhysicalIosInputCommand,
  type PhysicalIosOrientation,
} from "~/state/device";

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
  /**
   * The device refused input because it is locked or shows protected content (M13, Android FLAG_SECURE /
   * iOS lock screen). The canvas was cleared when the refusal arrived and frames stay undrawn until input is
   * accepted again; a dropped input connection keeps it set.
   */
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
  const params = new URLSearchParams({ format: "annexb" });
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
  },
): DeviceStreamClient {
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
  let inputConnectGen = 0;
  let inputTicketAbort: AbortController | null = null;
  let inputConnecting = false;
  let inputReconnectTimer: ReturnType<typeof setTimeout> | null = null;
  let inputReconnectAttempt = 0;
  let pendingTouchMove: { x: number; y: number } | null = null;
  let pendingTouchMoveRaf: number | null = null;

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
            callbacks.onInputConnected(true);
            callbacks.onInputAccepted();
            return;
          }
          if (record.ok === false) {
            const code = typeof record.code === "string" ? record.code.trim() : "";
            const message =
              typeof record.message === "string" && record.message.trim().length > 0
                ? record.message
                : typeof record.error === "string" && record.error.trim().length > 0
                  ? record.error
                  : "Physical device input failed.";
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
        if (!streaming) {
          streaming = true;
          callbacks.onStatus("streaming");
        }
      }
      return ok;
    },
  };

  const hevc = createHevcStreamClient({
    url: buildPhysicalIosHevcUrl(key.access, key.deviceId),
    sink: trackedSink,
    framing: "annexb",
    maxDecodeQueueSize: 8,
    onStreamError(error) { if (!stopped) callbacks.onStreamError(error); },
    onReconnecting(_attempt, detail) {
      if (stopped) return;
      streaming = false;
      if (key.access.query.wsTicket && canRefreshPhysicalTicket(deviceKey)) {
        markPhysicalTicketRefreshed(deviceKey);
        callbacks.onUnauthorized();
      }
      const message =
        detail instanceof Error && detail.message
          ? detail.message
          : "Reconnecting physical iOS video stream…";
      callbacks.onStatus("connecting", message);
    },
    onFallback(reason, detail) {
      if (stopped) return;
      streaming = false;
      if (reason === "decoder-error" && key.access.query.wsTicket && canRefreshPhysicalTicket(deviceKey)) {
        markPhysicalTicketRefreshed(deviceKey);
        callbacks.onUnauthorized();
      }
      const message =
        reason === "unsupported"
          ? "HEVC hardware video decoding is not supported in this browser."
          : detail instanceof Error && detail.message
            ? detail.message
            : "Physical iOS video stream disconnected.";
      callbacks.onStatus("error", message);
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
        const message = cause instanceof Error ? cause.message : "Physical device input failed.";
        // The HTTP layer (seam/state/device.ts deviceHttpRequest) keeps only the server's message; the host words a
        // lock and a secure screen alike as "Device is locked" (goat2-host-device physical_ios DeviceLocked).
        const code =
          typeof cause === "object" && cause !== null && "code" in cause && typeof cause.code === "string"
            ? cause.code
            : (/\b(device_locked|secure_screen_active)\b/u.exec(message)?.[1] ??
              (/\bdevice is locked\b/iu.test(message) ? "device_locked" : ""));
        if (SECURE_SCREEN_INPUT_CODES.has(code)) {
          secureRefusalFloor = httpActSeq;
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
      closeInputSocket();
      hevc.stop();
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
        return;
      }
      const dist = Math.hypot(x - touch.startX, y - touch.startY);
      if (dist < PHYSICAL_TAP_THRESHOLD) {
        dispatchCommand({ type: "tap", x, y }, currentOrientation);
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
      }
    },
    sendKey(event, phase) {
      if (phase !== "down") return;
      const command = mapPhysicalIosKey(event);
      if (command) dispatchCommand(command);
    },
    sendText(text) {
      if (!text) return;
      dispatchCommand({ type: "typeText", text });
    },
    pressButton(button: DeviceHardwareButton) {
      const name = PHYSICAL_IOS_BUTTON_NAMES[button];
      if (name) dispatchCommand({ type: "button", name });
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
        // Consumed but never drawn while the device shows a locked or protected screen.
        if (state.secureScreen) return true;
        if (directFrameSink?.present(source, width, height)) return true;
        return canvasSink.present(source, width, height);
      },
    };
    const update = (patch: Partial<DeviceStreamState>) => {
      state = { ...state, ...patch };
      session = { ...session, state };
      get.setSelf(session);
    };
    // Setting a canvas dimension, even to its current value, resets its bitmap for 2D and WebGL alike.
    const clearFrame = () => {
      const width = canvas.width;
      canvas.width = width;
    };
    // A secure-screen refusal latches; only an accepted input ends it (a reconnect, a drop or another refusal says
    // nothing about the screen).
    const applyInput = (connected: boolean, detail?: string) => {
      const secureScreen = state.secureScreen || (detail !== undefined && SECURE_SCREEN_INPUT_CODES.has(detail));
      if (secureScreen && !state.secureScreen) clearFrame();
      update({ input: { connected, ...(detail ? { detail } : {}) }, secureScreen });
    };
    const acceptInput = () => {
      if (state.secureScreen) update({ secureScreen: false });
    };
    const client =
      key.physical && key.platform === "ios"
        ? createPhysicalIosStreamClient(key, frameSink, {
            onStatus: (status, detail) =>
              update({ status, detail, ...(status === "streaming" ? { hasFrame: true, streamError: null } : {}) }),
            onScreen: (screen) => {
              get.set(screenAtom, screen);
              update({ screen });
            },
            onUnauthorized: () => refreshDeviceHubAccess(key.environmentId),
            onStreamError: (streamError) => update({ streamError, status: "error" }),
            onInputConnected: applyInput,
            onInputAccepted: acceptInput,
          })
        : createDeviceStreamClient(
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
            update({ status: "connecting", detail: "Refreshing stream ticket…" });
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

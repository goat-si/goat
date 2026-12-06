import { createCanvasFrameSink, type DeviceFrameSink } from "@goat/client-runtime/device/frame";
import type { DuoControlState } from "@goat/client-runtime/device/duo-control";
import {
  createDeviceStreamClient,
  type DeviceHardwareButton,
  type DeviceScreenSize,
  type DeviceStreamClient,
  type DeviceStreamStatus,
} from "@goat/client-runtime/device/stream";
import type { DeviceHubAccess } from "@goat/client-runtime/state/deviceHubAccess";
import type { DevicePlatform, EnvironmentId } from "@goat/contracts";
import { Atom } from "effect/reactivity";

import { createHevcStreamClient } from "~/seam/goat2/device/hevcStreamClient";
import {
  devicePhysicalAct,
  refreshDeviceHubAccess,
  type PhysicalIosInputCommand,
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
    readonly onStreamError: (error: { code: string; message: string }) => void;
  },
): DeviceStreamClient {
  let stopped = true;
  let streaming = false;
  let refreshedTicket = false;
  let lastSize: { width: number; height: number } | null = null;
  let activeTouch: { startX: number; startY: number; curX: number; curY: number; startedAt: number } | null =
    null;

  const trackedSink: DeviceFrameSink = {
    present(source, width, height) {
      const ok = frameSink.present(source, width, height);
      if (ok && width > 0 && height > 0) {
        if (!lastSize || lastSize.width !== width || lastSize.height !== height) {
          lastSize = { width, height };
          callbacks.onScreen({
            width,
            height,
            orientation: width > height ? "landscape_left" : "portrait",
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
    onStreamError(error) { if (!stopped) callbacks.onStreamError(error); },
    onReconnecting(_attempt, detail) {
      if (stopped) return;
      streaming = false;
      if (key.access.query.wsTicket && !refreshedTicket) {
        refreshedTicket = true;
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
      if (reason === "decoder-error" && key.access.query.wsTicket && !refreshedTicket) {
        refreshedTicket = true;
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

  const dispatchCommand = (command: PhysicalIosInputCommand) => {
    if (stopped) return;
    void devicePhysicalAct({ udid: key.deviceId, command })
      .then(() => {
        if (!stopped) callbacks.onInputConnected(true);
      })
      .catch((cause: unknown) => {
        if (stopped) return;
        const message = cause instanceof Error ? cause.message : "Physical device input failed.";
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
      callbacks.onStatus("connecting");
      callbacks.onInputConnected(true);
      hevc.start();
    },
    stop() {
      stopped = true;
      streaming = false;
      activeTouch = null;
      hevc.stop();
    },
    setMjpegImage() {},
    sendTouch(phase, x, y) {
      if (phase === "begin") {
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
      const touch = activeTouch;
      activeTouch = null;
      if (!touch) {
        dispatchCommand({ type: "tap", x, y });
        return;
      }
      const dist = Math.hypot(x - touch.startX, y - touch.startY);
      if (dist < PHYSICAL_TAP_THRESHOLD) {
        dispatchCommand({ type: "tap", x, y });
      } else {
        const durationMs = Math.min(
          PHYSICAL_SWIPE_MAX_MS,
          Math.max(PHYSICAL_SWIPE_MIN_MS, Date.now() - touch.startedAt),
        );
        dispatchCommand({
          type: "swipe",
          x1: touch.startX,
          y1: touch.startY,
          x2: x,
          y2: y,
          durationMs,
        });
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
      const name = button === "home" ? "home" : button === "power" ? "lock" : button === "volumeUp" ? "volume-up" : button === "volumeDown" ? "volume-down" : null;
      if (name) dispatchCommand({ type: "button", name });
    },
    rotate() {},
    setOrientation() {},
    controlDuo() {},
    setDuoPanels() {},
    sendRawTouch() {},
  };
}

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
    };
    const update = (patch: Partial<DeviceStreamState>) => {
      state = { ...state, ...patch };
      session = { ...session, state };
      get.setSelf(session);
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
            onInputConnected: (connected, detail) =>
              update({ input: { connected, ...(detail ? { detail } : {}) } }),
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
              onInputConnected: (connected, detail) =>
                update({ input: { connected, ...(detail ? { detail } : {}) } }),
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

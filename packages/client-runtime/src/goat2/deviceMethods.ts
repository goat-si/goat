import {
  DeviceDetail,
  DeviceHostId,
  DeviceHostUnavailableError,
  DeviceNotFoundError,
  DeviceOperationError,
  DeviceServiceState,
  DeviceSession,
  LOCAL_DEVICE_HOST_ID,
  WS_METHODS,
  type DeviceActionInput,
  type DeviceCloseInput,
  type DeviceConfigureInput,
  type DeviceDetailInput,
  type DeviceError,
  type DeviceId,
  type DeviceListInput,
  type DeviceOpenInput,
  type DeviceShutdownInput,
} from "@goat2/contracts";
import * as Effect from "effect/Effect";
import * as Schema from "effect/Schema";
import * as Stream from "effect/Stream";
import type { PreparedHttpAuthorization } from "../connection/model.ts";
import type { makeGoat2Wire } from "./wire.ts";

type Wire = Effect.Success<ReturnType<typeof makeGoat2Wire>>;

export interface Goat2DeviceHttpContext {
  readonly httpBaseUrl: string;
  readonly httpAuthorization: PreparedHttpAuthorization | null;
  readonly fetchImpl?: typeof fetch;
}

const deviceHttpContexts = new WeakMap<object, Goat2DeviceHttpContext>();

export function bindGoat2DeviceHttpContext(wire: object, context: Goat2DeviceHttpContext): void {
  deviceHttpContexts.set(wire, context);
}

export function getGoat2DeviceHttpContext(wire: object): Goat2DeviceHttpContext | undefined {
  return deviceHttpContexts.get(wire);
}

const decodeDeviceServiceState = Schema.decodeUnknownSync(DeviceServiceState);
const decodeDeviceSession = Schema.decodeUnknownSync(DeviceSession);
const decodeDeviceDetail = Schema.decodeUnknownSync(DeviceDetail);

export const EMPTY_GOAT2_DEVICE_STATE: DeviceServiceState = decodeDeviceServiceState({
  hosts: [],
  hostStatus: "disabled",
  hostStatuses: {},
  devices: [],
  sessions: [],
  onboardingCompleted: false,
  agentAccessEnabled: false,
  hubBasePath: "/api/device-hub",
  revision: 0,
});

function isHttpUrl(url: string): boolean {
  return /^https?:\/\/[^/\s]+/iu.test(url.trim());
}

function isPenPlaceholderUrl(url: string): boolean {
  try {
    return new URL(url.trim()).hostname.toLowerCase() === "pen.invalid";
  } catch {
    return false;
  }
}

function resolveHttpEndpoint(
  wire: Wire,
  path: string,
): { readonly url: string; readonly headers: Record<string, string>; readonly fetchImpl: typeof fetch } | null {
  const ctx = deviceHttpContexts.get(wire);
  if (!ctx || !isHttpUrl(ctx.httpBaseUrl)) return null;
  if (isPenPlaceholderUrl(ctx.httpBaseUrl) && ctx.fetchImpl === undefined) return null;
  const base = ctx.httpBaseUrl.trim().replace(/\/+$/u, "");
  const headers: Record<string, string> = { accept: "application/json" };
  if (ctx.httpAuthorization?._tag === "Bearer" && ctx.httpAuthorization.token.length > 0) {
    headers.authorization = `Bearer ${ctx.httpAuthorization.token}`;
  }
  return {
    url: `${base}${path}`,
    headers,
    fetchImpl: ctx.fetchImpl ?? globalThis.fetch,
  };
}

async function readErrorText(response: Response): Promise<string> {
  const fallback = `${response.status} ${response.statusText}`.trim() || "Device request failed.";
  try {
    const text = await response.text();
    if (!text.trim()) return fallback;
    try {
      const parsed: unknown = JSON.parse(text);
      if (typeof parsed === "object" && parsed !== null && !Array.isArray(parsed)) {
        const rec = parsed as Record<string, unknown>;
        if (typeof rec.error === "string" && rec.error.trim().length > 0) return rec.error.trim();
        if (typeof rec.message === "string" && rec.message.trim().length > 0) {
          return rec.message.trim();
        }
      }
    } catch {
      // Plain text error body.
    }
    return text.trim();
  } catch {
    return fallback;
  }
}

function unavailablePhoneDeviceError(
  reason = "Device control is not yet available on this paired phone connection.",
): DeviceHostUnavailableError {
  return new DeviceHostUnavailableError({
    hostId: LOCAL_DEVICE_HOST_ID,
    reason,
  });
}

function normalizeDeviceServiceState(raw: unknown): DeviceServiceState {
  if (typeof raw !== "object" || raw === null || Array.isArray(raw)) {
    return EMPTY_GOAT2_DEVICE_STATE;
  }
  const rec = raw as Record<string, unknown>;
  const normalized = {
    hosts: Array.isArray(rec.hosts) ? rec.hosts : [],
    ...(Array.isArray(rec.easHosts) ? { easHosts: rec.easHosts } : {}),
    hostStatus: typeof rec.hostStatus === "string" ? rec.hostStatus : "disabled",
    ...(typeof rec.hostStatusDetail === "string" ? { hostStatusDetail: rec.hostStatusDetail } : {}),
    hostStatuses:
      typeof rec.hostStatuses === "object" && rec.hostStatuses !== null ? rec.hostStatuses : {},
    devices: Array.isArray(rec.devices) ? rec.devices : [],
    sessions: Array.isArray(rec.sessions) ? rec.sessions : [],
    ...(Array.isArray(rec.bootingDevices) ? { bootingDevices: rec.bootingDevices } : {}),
    ...(Array.isArray(rec.bootedBy) ? { bootedBy: rec.bootedBy } : {}),
    onboardingCompleted: rec.onboardingCompleted === true,
    agentAccessEnabled: rec.agentAccessEnabled === true,
    ...(typeof rec.blockSensitiveApps === "boolean"
      ? { blockSensitiveApps: rec.blockSensitiveApps }
      : {}),
    ...(typeof rec.phoneSecureScreenCurtain === "boolean"
      ? { phoneSecureScreenCurtain: rec.phoneSecureScreenCurtain }
      : {}),
    hubBasePath:
      typeof rec.hubBasePath === "string" && rec.hubBasePath.length > 0
        ? rec.hubBasePath
        : "/api/device-hub",
    revision:
      typeof rec.revision === "number" && Number.isInteger(rec.revision) ? rec.revision : 0,
    ...(typeof rec.supportsHostRetry === "boolean"
      ? { supportsHostRetry: rec.supportsHostRetry }
      : {}),
    ...(typeof rec.supportsToolUpdate === "boolean"
      ? { supportsToolUpdate: rec.supportsToolUpdate }
      : {}),
    ...(typeof rec.supportsToolInspection === "boolean"
      ? { supportsToolInspection: rec.supportsToolInspection }
      : {}),
    ...(typeof rec.supportsEasHosts === "boolean"
      ? { supportsEasHosts: rec.supportsEasHosts }
      : {}),
  };
  return decodeDeviceServiceState(normalized);
}

function requestDeviceJson<T>(
  wire: Wire,
  options: {
    readonly operation: string;
    readonly path: string;
    readonly method: "GET" | "POST";
    readonly body?: unknown;
    readonly deviceId?: DeviceId | undefined;
    readonly hostId?: DeviceHostId | undefined;
    readonly decode: (raw: unknown) => T;
  },
): Effect.Effect<T, DeviceError> {
  return Effect.gen(function* () {
    const endpoint = resolveHttpEndpoint(wire, options.path);
    if (endpoint === null || typeof endpoint.fetchImpl !== "function") {
      return yield* Effect.fail(unavailablePhoneDeviceError());
    }
    const headers: Record<string, string> = { ...endpoint.headers };
    let serializedBody: string | undefined;
    if (options.method === "POST") {
      headers["content-type"] = "application/json";
      serializedBody = JSON.stringify(options.body ?? {});
    }
    const response = yield* Effect.tryPromise({
      try: () =>
        endpoint.fetchImpl(endpoint.url, {
          method: options.method,
          headers,
          ...(serializedBody !== undefined ? { body: serializedBody } : {}),
        }),
      catch: (cause) =>
        new DeviceOperationError({
          operation: options.operation,
          reason: "request_failed",
          cause,
        }),
    });

    if (response.status === 404 || response.status === 501) {
      const detail = yield* Effect.promise(() => readErrorText(response));
      if (
        response.status === 404 &&
        options.deviceId !== undefined &&
        /device.*not found/iu.test(detail)
      ) {
        return yield* Effect.fail(
          new DeviceNotFoundError({
            hostId: options.hostId ?? LOCAL_DEVICE_HOST_ID,
            deviceId: options.deviceId,
          }),
        );
      }
      return yield* Effect.fail(
        unavailablePhoneDeviceError(
          detail || "Device control is not yet exposed on this paired phone connection.",
        ),
      );
    }

    if (!response.ok) {
      const detail = yield* Effect.promise(() => readErrorText(response));
      return yield* Effect.fail(
        new DeviceOperationError({
          operation: options.operation,
          reason: response.status >= 500 ? "hub_rejected" : "request_failed",
          cause: new Error(detail),
        }),
      );
    }

    const parsed = yield* Effect.tryPromise({
      try: async () => {
        const text = await response.text();
        return text.trim().length > 0 ? (JSON.parse(text) as unknown) : {};
      },
      catch: (cause) =>
        new DeviceOperationError({
          operation: options.operation,
          reason: "invalid_payload",
          cause,
        }),
    });

    return yield* Effect.try({
      try: () => options.decode(parsed),
      catch: (cause) =>
        new DeviceOperationError({
          operation: options.operation,
          reason: "invalid_payload",
          cause,
        }),
    });
  });
}

export function listGoat2Devices(
  wire: Wire,
  input: DeviceListInput = {},
): Effect.Effect<DeviceServiceState, DeviceError> {
  return requestDeviceJson(wire, {
    operation: "list",
    path: "/api/device/list",
    method: "POST",
    body: {
      ...(input.inspectOnly !== undefined ? { inspectOnly: input.inspectOnly } : {}),
      ...(input.retryHostId !== undefined ? { retryHostId: input.retryHostId } : {}),
      ...(input.updateTool !== undefined ? { updateTool: input.updateTool } : {}),
    },
    decode: normalizeDeviceServiceState,
  });
}

export function configureGoat2Devices(
  wire: Wire,
  input: DeviceConfigureInput & {
    readonly blockSensitiveApps?: boolean;
    readonly phoneSecureScreenCurtain?: boolean;
  } = {},
): Effect.Effect<DeviceServiceState, DeviceError> {
  return requestDeviceJson(wire, {
    operation: "configure",
    path: "/api/device/configure",
    method: "POST",
    body: {
      ...(input.enabled !== undefined ? { enableDeviceSupport: input.enabled } : {}),
      ...(input.agentAccessEnabled !== undefined
        ? { enableAgentDeviceAccess: input.agentAccessEnabled }
        : {}),
      ...(input.onboardingCompleted !== undefined
        ? { onboardingCompleted: input.onboardingCompleted }
        : {}),
      ...(input.blockSensitiveApps !== undefined
        ? { blockSensitiveApps: input.blockSensitiveApps }
        : {}),
      ...(input.phoneSecureScreenCurtain !== undefined
        ? { phoneSecureScreenCurtain: input.phoneSecureScreenCurtain }
        : {}),
    },
    decode: normalizeDeviceServiceState,
  });
}

export function openGoat2Device(
  wire: Wire,
  input: DeviceOpenInput,
): Effect.Effect<DeviceSession, DeviceError> {
  return requestDeviceJson(wire, {
    operation: "open",
    path: "/api/device/open",
    method: "POST",
    body: input,
    deviceId: input.deviceId,
    hostId: input.hostId,
    decode: decodeDeviceSession,
  });
}

export function closeGoat2Device(
  wire: Wire,
  input: DeviceCloseInput,
): Effect.Effect<void, DeviceError> {
  return requestDeviceJson(wire, {
    operation: "close",
    path: "/api/device/close",
    method: "POST",
    body: input,
    deviceId: input.deviceId,
    hostId: input.hostId,
    decode: () => undefined,
  });
}

export function shutdownGoat2Device(
  wire: Wire,
  input: DeviceShutdownInput,
): Effect.Effect<void, DeviceError> {
  return requestDeviceJson(wire, {
    operation: "shutdown",
    path: "/api/device/shutdown",
    method: "POST",
    body: input,
    deviceId: input.deviceId,
    hostId: input.hostId,
    decode: () => undefined,
  });
}

export function readGoat2DeviceDetail(
  wire: Wire,
  input: DeviceDetailInput,
): Effect.Effect<DeviceDetail, DeviceError> {
  return requestDeviceJson(wire, {
    operation: "detail",
    path: "/api/device/detail",
    method: "POST",
    body: input,
    deviceId: input.deviceId,
    hostId: input.hostId,
    decode: decodeDeviceDetail,
  });
}

export function runGoat2DeviceAction(
  wire: Wire,
  input: DeviceActionInput,
): Effect.Effect<DeviceDetail, DeviceError> {
  return requestDeviceJson(wire, {
    operation: "action",
    path: "/api/device/action",
    method: "POST",
    body: input,
    deviceId: input.deviceId,
    hostId: input.hostId,
    decode: decodeDeviceDetail,
  });
}

/**
 * Emits initial device state from `/api/device/state` (falling back gracefully to a disabled
 * snapshot with an explanatory `hostStatusDetail` when the phone tunnel has not exposed
 * `/api/device/*` yet so callers never crash with `"Method 'subscribeDeviceState' is not supported"`).
 */
export function subscribeGoat2DeviceState(wire: Wire): Stream.Stream<DeviceServiceState, never> {
  return Stream.fromEffect(
    requestDeviceJson(wire, {
      operation: "state",
      path: "/api/device/state",
      method: "GET",
      decode: normalizeDeviceServiceState,
    }).pipe(
      Effect.catch((error) =>
        Effect.succeed(
          decodeDeviceServiceState({
            ...EMPTY_GOAT2_DEVICE_STATE,
            hostStatusDetail: error.message,
          }),
        ),
      ),
    ),
  );
}

export const registerGoat2DeviceMethods = () => ({
  [WS_METHODS.subscribeDeviceState]: (wire: Wire) => subscribeGoat2DeviceState(wire),
  [WS_METHODS.deviceList]: (wire: Wire, input: unknown) =>
    listGoat2Devices(wire, (input ?? {}) as DeviceListInput),
  [WS_METHODS.deviceConfigure]: (wire: Wire, input: unknown) =>
    configureGoat2Devices(wire, (input ?? {}) as DeviceConfigureInput),
  [WS_METHODS.deviceOpen]: (wire: Wire, input: unknown) =>
    openGoat2Device(wire, input as DeviceOpenInput),
  [WS_METHODS.deviceClose]: (wire: Wire, input: unknown) =>
    closeGoat2Device(wire, input as DeviceCloseInput),
  [WS_METHODS.deviceShutdown]: (wire: Wire, input: unknown) =>
    shutdownGoat2Device(wire, input as DeviceShutdownInput),
  [WS_METHODS.deviceDetail]: (wire: Wire, input: unknown) =>
    readGoat2DeviceDetail(wire, input as DeviceDetailInput),
  [WS_METHODS.deviceAction]: (wire: Wire, input: unknown) =>
    runGoat2DeviceAction(wire, input as DeviceActionInput),
});

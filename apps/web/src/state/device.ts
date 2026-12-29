// Seam for v1 apps/web/src/state/device.ts @ 916b5ccc1b2: live GOAT 2 HTTP/SSE client for
// local iOS Simulator management (/api/device/*, /api/device/events, /api/device-hub/ticket).
import { useAtomValue } from "@effect/atom-react";
import type { DeviceHubAccess } from "@goat2/client/runtime/device/hubAccess";
import { type AtomCommand, runAtomCommand } from "~/lib/atomCommands.ts";
import type {
  DeviceActionInput,
  DeviceCloseInput,
  DeviceConfigureInput,
  DeviceDetail,
  DeviceDetailInput,
  DeviceHostId,
  DeviceId,
  DeviceListInput,
  DeviceOpenInput,
  DeviceServiceState,
  DeviceSummary,
  DeviceSession,
  DeviceShutdownInput,
  EnvironmentId,
} from "@goat2/contracts";
import type { DeviceSettings } from "@goat2/contracts-rs";
import * as Cause from "effect/Cause";
import * as Effect from "effect/Effect";
import { AsyncResult, Atom, AtomRegistry } from "effect/reactivity";
import { useSyncExternalStore } from "react";

import { subscribeDesktopHostEndpoint } from "../host/desktopHostEndpoint.ts";
import { hostAuthToken, hostHttpBase } from "../host/hostHttpBase.ts";
import { getActiveHostClient } from "../host/HostProvider.tsx";
import { cardsSubscribeOf } from "../lib/cardsSubscribe.ts";
import { appAtomRegistry } from "../rpc/atomRegistry";
import { formatEnvironmentQueryError } from "./query";
import { readDeviceRequestError } from "./deviceRequestError.ts";
import { isRecord } from "~/lib/records.ts";
import { retryUntilAnswered } from "./retryUntilAnswered.ts";

export interface HostHttpConfig {
  readonly httpBase: string;
  readonly token: string | null;
}

export interface DeviceHubTicketResponse {
  readonly ticket: string;
  readonly expiresAtMs: number;
  readonly expiresInSecs: number;
}

export interface DeviceEraseInput {
  readonly hostId?: DeviceHostId;
  readonly deviceId: DeviceId;
}

export interface DeviceConfigureRequest extends DeviceConfigureInput, Partial<DeviceSettings> {
  readonly enableDeviceSupport?: boolean;
  readonly enableAgentDeviceAccess?: boolean;
  readonly projectAgentAccess?: Readonly<Record<string, boolean | null>>;
}

const EMPTY_PROJECT_OVERRIDES: Readonly<Record<string, boolean>> = Object.freeze({});
const NOOP_UNSUB = () => () => {};

/** Read the opt-in sensitive-app blocking flag carried on `DeviceServiceState` (defaults to false). */
export function readBlockSensitiveApps(state: DeviceServiceState): boolean {
  const raw = (state as { readonly blockSensitiveApps?: unknown }).blockSensitiveApps;
  return raw === true;
}

/** Read the opt-in Android FLAG_SECURE privacy curtain flag on `DeviceServiceState` (defaults to false). */
export function readPhoneSecureScreenCurtain(state: DeviceServiceState): boolean {
  const raw = (state as { readonly phoneSecureScreenCurtain?: unknown }).phoneSecureScreenCurtain;
  return raw === true;
}

/** Read the host-persisted per-project agent access override map carried on `DeviceServiceState`. */
export function readProjectAgentAccess(
  state: DeviceServiceState,
): Readonly<Record<string, boolean>> {
  const raw = (state as { readonly projectAgentAccess?: Readonly<Record<string, boolean>> })
    .projectAgentAccess;
  return raw && typeof raw === "object" ? raw : EMPTY_PROJECT_OVERRIDES;
}

/** Reactive project id for `threadId` from the active HostClient (null when unbound or outside HostProvider). */
export function useThreadDeviceProjectId(threadId: string): string | null {
  const client = getActiveHostClient();
  const subscribe = client ? cardsSubscribeOf(client) : NOOP_UNSUB;
  const getSnapshot = () => {
    const active = getActiveHostClient();
    const card = active?.getSnapshot().state.cards[threadId];
    return card?.projectId ?? null;
  };
  return useSyncExternalStore(subscribe, getSnapshot, getSnapshot);
}

interface DeviceStateSnapshot {
  readonly state: DeviceServiceState;
  readonly loaded: boolean;
  readonly error: string | null;
}

const DEFAULT_HUB_BASE_PATH = "/api/device-hub";
const SSE_INITIAL_BACKOFF_MS = 1_000;
const SSE_MAX_BACKOFF_MS = 15_000;

export const EMPTY_DEVICE_STATE: DeviceServiceState = {
  hosts: [],
  hostStatus: "disabled",
  hostStatuses: {},
  devices: [],
  sessions: [],
  onboardingCompleted: false,
  agentAccessEnabled: false,
  hubBasePath: DEFAULT_HUB_BASE_PATH,
  revision: 0,
};

const INITIAL_SNAPSHOT: DeviceStateSnapshot = {
  state: EMPTY_DEVICE_STATE,
  loaded: false,
  error: null,
};

const NOOP_SUBSCRIBE = () => () => {};
const NOOP_REFRESH = () => {};

/** Resolves the active goat2-host HTTP origin and bearer token from preload or `?host=&token=`. */
export function getActiveHostHttpConfig(): HostHttpConfig | null {
  const httpBase = hostHttpBase();
  if (!httpBase) return null;
  return {
    httpBase: httpBase.replace(/\/+$/u, ""),
    token: hostAuthToken(),
  };
}

async function deviceHttpRequest<T>(
  path: string,
  options: {
    readonly method: "GET" | "POST";
    readonly body?: unknown;
    readonly signal?: AbortSignal;
  },
): Promise<T> {
  const config = getActiveHostHttpConfig();
  if (!config) {
    throw new Error("No live GOAT host is connected for devices.");
  }
  const headers: Record<string, string> = {};
  if (config.token) headers.Authorization = `Bearer ${config.token}`;
  if (options.body !== undefined) headers["Content-Type"] = "application/json";
  const response = await fetch(`${config.httpBase}${path}`, {
    method: options.method,
    headers,
    cache: "no-store",
    ...(options.body !== undefined ? { body: JSON.stringify(options.body) } : {}),
    ...(options.signal ? { signal: options.signal } : {}),
  });
  if (!response.ok) {
    throw await readDeviceRequestError(response);
  }
  if (response.status === 204) return {} as T;
  const text = await response.text();
  return (text.length > 0 ? JSON.parse(text) : {}) as T;
}

/** Mints a short-lived ticket for `/api/device/events` SSE and `/api/device-hub/*` WebSocket/HTTP proxy routes. */
export async function mintDeviceHubTicket(signal?: AbortSignal): Promise<DeviceHubTicketResponse> {
  const payload = await deviceHttpRequest<DeviceHubTicketResponse>("/api/device-hub/ticket", {
    method: "POST",
    ...(signal ? { signal } : {}),
  });
  if (typeof payload.ticket !== "string" || payload.ticket.length === 0) {
    throw new Error("Host returned an empty device hub ticket.");
  }
  return payload;
}

class DeviceStateStore {
  private snapshot: DeviceStateSnapshot = INITIAL_SNAPSHOT;
  private listeners = new Set<() => void>();
  private eventSource: EventSource | null = null;
  private reconnectTimer: ReturnType<typeof setTimeout> | null = null;
  private backoffMs = SSE_INITIAL_BACKOFF_MS;
  private connectGen = 0;
  private fetchSeq = 0;
  private abortController: AbortController | null = null;
  private stopEndpointWatch: (() => void) | null = null;

  getSnapshot = (): DeviceStateSnapshot => this.snapshot;

  subscribe = (listener: () => void): (() => void) => {
    this.listeners.add(listener);
    if (this.listeners.size === 1) {
      this.start();
    }
    return () => {
      this.listeners.delete(listener);
      if (this.listeners.size === 0) {
        this.stop();
      }
    };
  };

  applyState(next: DeviceServiceState): void {
    if (this.snapshot.loaded && next.revision < this.snapshot.state.revision) {
      return;
    }
    this.setSnapshot({ state: next, loaded: true, error: null });
  }

  refresh = (): void => {
    void this.fetchState();
    if (this.listeners.size > 0 && this.eventSource === null && this.reconnectTimer === null) {
      this.backoffMs = SSE_INITIAL_BACKOFF_MS;
      void this.connectEvents(this.connectGen);
    }
  };

  reset(): void {
    this.stop();
    this.snapshot = INITIAL_SNAPSHOT;
    this.emit();
  }

  private setSnapshot(next: DeviceStateSnapshot): void {
    this.snapshot = next;
    this.emit();
  }

  private emit(): void {
    for (const listener of this.listeners) {
      listener();
    }
  }

  private start(): void {
    const gen = ++this.connectGen;
    this.backoffMs = SSE_INITIAL_BACKOFF_MS;
    this.stopEndpointWatch?.();
    this.stopEndpointWatch = subscribeDesktopHostEndpoint((endpoint) => {
      if (endpoint.wsUrl && this.listeners.size > 0) this.refresh();
    });
    void this.fetchState();
    void this.connectEvents(gen);
  }

  private stop(): void {
    this.connectGen++;
    this.stopEndpointWatch?.();
    this.stopEndpointWatch = null;
    if (this.reconnectTimer !== null) {
      clearTimeout(this.reconnectTimer);
      this.reconnectTimer = null;
    }
    if (this.abortController !== null) {
      this.abortController.abort();
      this.abortController = null;
    }
    if (this.eventSource !== null) {
      this.eventSource.close();
      this.eventSource = null;
    }
  }

  async fetchState(): Promise<DeviceServiceState | null> {
    const seq = ++this.fetchSeq;
    try {
      const state = await deviceHttpRequest<DeviceServiceState>("/api/device/state", {
        method: "GET",
      });
      if (seq !== this.fetchSeq) return null;
      this.applyState(state);
      return state;
    } catch (cause) {
      if (seq !== this.fetchSeq) return null;
      const message = cause instanceof Error ? cause.message : "Failed to load device state.";
      this.setSnapshot({ ...this.snapshot, error: message });
      return null;
    }
  }

  private async connectEvents(gen: number): Promise<void> {
    if (gen !== this.connectGen || this.listeners.size === 0) return;
    if (typeof EventSource !== "function") return;
    const config = getActiveHostHttpConfig();
    if (!config) return;

    this.abortController?.abort();
    const abort = typeof AbortController === "function" ? new AbortController() : null;
    this.abortController = abort;

    let sseUrl = `${config.httpBase}/api/device/events`;
    if (config.token) {
      try {
        const { ticket } = await mintDeviceHubTicket(abort?.signal);
        if (gen !== this.connectGen || this.listeners.size === 0) return;
        sseUrl = `${sseUrl}?wsTicket=${encodeURIComponent(ticket)}`;
      } catch {
        if (gen !== this.connectGen || this.listeners.size === 0) return;
        this.scheduleReconnect(gen);
        return;
      }
    }

    if (gen !== this.connectGen || this.listeners.size === 0) return;
    const source = new EventSource(sseUrl);
    this.eventSource = source;

    const handleStateEvent = (event: MessageEvent) => {
      if (this.eventSource !== source) return;
      this.backoffMs = SSE_INITIAL_BACKOFF_MS;
      try {
        const parsed = JSON.parse(String(event.data)) as DeviceServiceState;
        this.applyState(parsed);
      } catch {
        // Ignore malformed SSE payloads.
      }
    };

    source.addEventListener("state", handleStateEvent);
    source.onerror = () => {
      if (this.eventSource !== source) return;
      source.close();
      this.eventSource = null;
      this.scheduleReconnect(gen);
    };
  }

  private scheduleReconnect(gen: number): void {
    if (gen !== this.connectGen || this.listeners.size === 0) return;
    if (this.reconnectTimer !== null) return;
    const delay = this.backoffMs;
    this.backoffMs = Math.min(this.backoffMs * 2, SSE_MAX_BACKOFF_MS);
    this.reconnectTimer = setTimeout(() => {
      this.reconnectTimer = null;
      void this.connectEvents(gen);
    }, delay);
  }
}

const storesByEnvironment = new Map<string, DeviceStateStore>();

function storeForEnvironment(environmentId: EnvironmentId): DeviceStateStore {
  let store = storesByEnvironment.get(environmentId);
  if (!store) {
    store = new DeviceStateStore();
    storesByEnvironment.set(environmentId, store);
  }
  return store;
}

const detailLanes = new Map<string, Promise<unknown>>();

function runSerialDetailLane<T>(environmentId: string, task: () => Promise<T>): Promise<T> {
  const previous = detailLanes.get(environmentId) ?? Promise.resolve();
  const next = previous.catch(() => undefined).then(task);
  detailLanes.set(environmentId, next);
  void next.finally(() => {
    if (detailLanes.get(environmentId) === next) detailLanes.delete(environmentId);
  }).catch(() => undefined);
  return next;
}

function toCommandError(cause: unknown): Error {
  return cause instanceof Error ? cause : new Error(String(cause));
}

function makeDeviceCommand<I, R>(
  label: string,
  execute: (environmentId: EnvironmentId, input: I) => Promise<R>,
): AtomCommand<{ readonly environmentId: EnvironmentId; readonly input: I }, R, Error> {
  return {
    label,
    run: async (_registry, arg) => {
      try {
        return AsyncResult.success(await execute(arg.environmentId, arg.input));
      } catch (cause) {
        return AsyncResult.failure(Cause.fail(toCommandError(cause)));
      }
    },
  };
}

export async function deviceList(
  input: DeviceListInput = {},
  environmentId?: EnvironmentId,
): Promise<DeviceServiceState> {
  const state = await deviceHttpRequest<DeviceServiceState>("/api/device/list", {
    method: "POST",
    body: {
      ...(input.inspectOnly !== undefined ? { inspectOnly: input.inspectOnly } : {}),
      ...(input.retryHostId !== undefined ? { retryHostId: input.retryHostId } : {}),
      ...(input.updateTool !== undefined ? { updateTool: input.updateTool } : {}),
    },
  });
  if (environmentId !== undefined) storeForEnvironment(environmentId).applyState(state);
  else for (const store of storesByEnvironment.values()) store.applyState(state);
  return state;
}

export async function deviceConfigure(
  input: DeviceConfigureRequest,
  environmentId?: EnvironmentId,
): Promise<DeviceServiceState> {
  const enableDeviceSupport = input.enableDeviceSupport ?? input.enabled;
  const enableAgentDeviceAccess = input.enableAgentDeviceAccess ?? input.agentAccessEnabled;
  const state = await deviceHttpRequest<DeviceServiceState>("/api/device/configure", {
    method: "POST",
    body: {
      ...(enableDeviceSupport !== undefined ? { enableDeviceSupport } : {}),
      ...(enableAgentDeviceAccess !== undefined ? { enableAgentDeviceAccess } : {}),
      ...(input.onboardingCompleted !== undefined
        ? { onboardingCompleted: input.onboardingCompleted }
        : {}),
      ...(input.projectAgentAccess !== undefined
        ? { projectAgentAccess: input.projectAgentAccess }
        : {}),
      ...(input.blockSensitiveApps !== undefined
        ? { blockSensitiveApps: input.blockSensitiveApps }
        : {}),
      ...(input.phoneSecureScreenCurtain !== undefined
        ? { phoneSecureScreenCurtain: input.phoneSecureScreenCurtain }
        : {}),
      ...(input.protectedApps !== undefined ? { protectedApps: input.protectedApps } : {}),
    },
  });
  if (environmentId !== undefined) storeForEnvironment(environmentId).applyState(state);
  else for (const store of storesByEnvironment.values()) store.applyState(state);
  return state;
}

export async function deviceOpen(
  input: DeviceOpenInput,
  environmentId?: EnvironmentId,
): Promise<DeviceSession> {
  const opening = openingDeviceKey(input.threadId, input.hostId ?? "local", input.deviceId);
  userOpeningDevices.set(opening, (userOpeningDevices.get(opening) ?? 0) + 1);
  let failed = false;
  try {
    const session = await deviceHttpRequest<DeviceSession>("/api/device/open", {
      method: "POST",
      body: input,
    });
    rememberUserOpenedSession(session);
    if (environmentId !== undefined) void storeForEnvironment(environmentId).fetchState();
    return session;
  } catch (cause) {
    failed = true;
    throw cause;
  } finally {
    const left = (userOpeningDevices.get(opening) ?? 1) - 1;
    if (left > 0) userOpeningDevices.set(opening, left);
    else userOpeningDevices.delete(opening);
    // Sessions held back while the request was open are judged again; one the person did not get is an agent's.
    if (failed && environmentId !== undefined) void storeForEnvironment(environmentId).fetchState();
  }
}

// Sessions this client's person opened through deviceOpen (the Device panel), so the agent-opened watcher
// (seam/goat2/device/agentOpenedDevices.ts) leaves them to the panel. A request in flight is keyed without
// openedAt because the host's state event can arrive before the open request answers.
const userOpeningDevices = new Map<string, number>();
const userOpenedSessions = new Set<string>();
const USER_OPENED_SESSIONS_MAX = 64;

const openingDeviceKey = (threadId: string, hostId: string, deviceId: string) =>
  `${threadId}\u0000${hostId}\u0000${deviceId}`;

/** One live session: `openedAt` tells it apart from an earlier one on the same device (v1 agentOpenedDevices.ts:15-17). */
export const deviceSessionKey = (session: DeviceSession) =>
  `${openingDeviceKey(session.threadId, session.hostId, session.deviceId)}\u0000${session.openedAt}`;

function rememberUserOpenedSession(session: DeviceSession): void {
  userOpenedSessions.add(deviceSessionKey(session));
  for (const key of userOpenedSessions) {
    if (userOpenedSessions.size <= USER_OPENED_SESSIONS_MAX) break;
    userOpenedSessions.delete(key);
  }
}

/**
 * "opened" when the person's open request from this client answered with `session` (the mark is then forgotten),
 * "opening" while such a request for its device is still in flight, null otherwise.
 */
export function consumeUserOpenedDeviceSession(session: DeviceSession): "opened" | "opening" | null {
  if (userOpenedSessions.delete(deviceSessionKey(session))) return "opened";
  return userOpeningDevices.has(openingDeviceKey(session.threadId, session.hostId, session.deviceId))
    ? "opening"
    : null;
}

/**
 * Calls `listener` with each loaded device state of `environmentId` while subscribed. The subscription keeps the
 * host's device SSE open, like a mounted Device panel does.
 */
export function subscribeDeviceState(
  environmentId: EnvironmentId,
  listener: (state: DeviceServiceState) => void,
): () => void {
  const store = storeForEnvironment(environmentId);
  let last: DeviceServiceState | null = null;
  const notify = () => {
    const snapshot = store.getSnapshot();
    if (!snapshot.loaded || snapshot.state === last) return;
    last = snapshot.state;
    listener(snapshot.state);
  };
  const unsubscribe = store.subscribe(notify);
  notify();
  return unsubscribe;
}

export async function deviceClose(
  input: DeviceCloseInput,
  environmentId?: EnvironmentId,
): Promise<Record<string, never>> {
  const result = await deviceHttpRequest<Record<string, never>>("/api/device/close", {
    method: "POST",
    body: input,
  });
  if (environmentId !== undefined) void storeForEnvironment(environmentId).fetchState();
  return result;
}

export async function deviceShutdown(
  input: DeviceShutdownInput,
  environmentId?: EnvironmentId,
): Promise<Record<string, never>> {
  const result = await deviceHttpRequest<Record<string, never>>("/api/device/shutdown", {
    method: "POST",
    body: input,
  });
  if (environmentId !== undefined) void storeForEnvironment(environmentId).fetchState();
  return result;
}

export async function deviceErase(
  input: DeviceEraseInput,
  environmentId?: EnvironmentId,
): Promise<Record<string, never>> {
  const result = await deviceHttpRequest<Record<string, never>>("/api/device/erase", {
    method: "POST",
    body: input,
  });
  if (environmentId !== undefined) void storeForEnvironment(environmentId).fetchState();
  return result;
}

export async function deviceDetail(input: DeviceDetailInput): Promise<DeviceDetail> {
  return deviceHttpRequest<DeviceDetail>("/api/device/detail", {
    method: "POST",
    body: input,
  });
}

export async function deviceAction(input: DeviceActionInput): Promise<DeviceDetail> {
  return deviceHttpRequest<DeviceDetail>("/api/device/action", {
    method: "POST",
    body: input,
  });
}

export interface PhysicalIosDeviceInfo {
  udid: string; name: string; productType: string | null; deviceClass: string | null;
  iosVersion: string | null; transport: "usb" | "wifi" | null; pairedWifi: boolean | null;
  locked: boolean | null; paused: boolean | null; allowControl: boolean | null;
}

export function readDevicePhysicalMeta(device: DeviceSummary) {
  const raw: Record<string, unknown> = isRecord(device) ? device : {};
  const transport: "usb" | "wifi" | null = raw.transport === "usb" || raw.transport === "wifi" ? raw.transport : null;
  const bool = (v: unknown) => typeof v === "boolean" ? v : null;
  const auth = raw.waitAuth ?? raw.wait_auth;
  const waitAuth = isRecord(auth) && typeof auth.reason === "string"
    ? { reason: auth.reason, ...(typeof auth.threadId === "string" ? { threadId: auth.threadId } : {}) } : null;
  return { transport, paused: bool(raw.paused), allowControl: bool(raw.allowControl ?? raw.allow_control), waitAuth,
    wirelessAdb: device.platform === "android" && device.physical === true && /(?:^[^\s:]+:\d+$|_adb-tls-connect)/u.test(device.id) };
}

function validAddress(address: string): string {
  const value = address.trim();
  const match = /^(?:\[[^\]\s]+\]|[^\s:]+):(\d{1,5})$/u.exec(value);
  const port = Number(match?.[1]);
  if (!match || port < 1 || port > 65535) throw new Error("Enter a valid host:port address.");
  return value;
}
async function deviceMutation<T>(path: string, body: unknown, environmentId?: EnvironmentId): Promise<T> {
  const result = await deviceHttpRequest<T>(path, { method: "POST", body });
  if (environmentId !== undefined) void storeForEnvironment(environmentId).fetchState();
  else for (const store of storesByEnvironment.values()) void store.fetchState();
  return result;
}
export async function deviceAdbPair(input: { address: string; pairingCode: string }, environmentId?: EnvironmentId) {
  const address = validAddress(input.address);
  if (!/^\d{4,12}$/u.test(input.pairingCode)) throw new Error("Enter a valid pairing code.");
  try { return await deviceMutation<Record<string, never>>("/api/device/adb/pair", { address, pairingCode: input.pairingCode }, environmentId); }
  catch (cause) {
    const raw = cause instanceof Error ? cause.message.trim() : "";
    const sanitized = raw ? raw.split(input.pairingCode).join("[redacted]") : "";
    throw new Error(
      sanitized && !sanitized.includes(input.pairingCode)
        ? sanitized
        : "Pairing failed. Check the address and code, then try again.",
    );
  }
}
export function deviceAdbConnect(input: { address: string }, environmentId?: EnvironmentId) {
  return deviceMutation<{ ok?: boolean; address?: string; duplicateTransport?: boolean }>("/api/device/adb/connect", { address: validAddress(input.address) }, environmentId);
}
export function deviceAdbDisconnect(input: { address: string }, environmentId?: EnvironmentId) {
  const serial = input.address.trim();
  const address = serial.includes("_adb-tls-connect") && !/[\s\p{Cc}]/u.test(serial) ? serial : validAddress(input.address);
  return deviceMutation<Record<string, never>>("/api/device/adb/disconnect", { address }, environmentId);
}
export async function devicePhysicalList(): Promise<PhysicalIosDeviceInfo[]> {
  return parsePhysicalIosList(await deviceHttpRequest<unknown>("/api/device/physical-ios/devices", { method: "GET" }));
}
/** The physical device list as the device service answers it (local route, or another machine's device_settings). */
export function parsePhysicalIosList(payload: unknown): PhysicalIosDeviceInfo[] {
  const records = Array.isArray(payload) ? payload : isRecord(payload) && Array.isArray(payload.devices) ? payload.devices : null;
  if (!records) throw new Error("Invalid physical device list response.");
  const str = (v: unknown) => typeof v === "string" ? v : null;
  const bool = (v: unknown) => typeof v === "boolean" ? v : null;
  return records.filter(isRecord).filter((r) => typeof r.udid === "string" && typeof r.name === "string").map((r) => ({
    udid: r.udid as string, name: r.name as string, productType: str(r.productType ?? r.product_type),
    deviceClass: str(r.deviceClass ?? r.device_class), iosVersion: str(r.iosVersion ?? r.ios_version),
    transport: r.transport === "usb" || r.transport === "wifi" ? r.transport : null,
    pairedWifi: bool(r.pairedWifi ?? r.paired_wifi), locked: bool(r.locked), paused: bool(r.paused),
    allowControl: bool(r.allowControl ?? r.allow_control),
  }));
}
function physicalMutation(udid: string, action: string, body: unknown, environmentId?: EnvironmentId) {
  if (!udid.trim()) throw new Error("Device ID is required.");
  return deviceMutation<Record<string, never>>(`/api/device/physical-ios/${encodeURIComponent(udid)}/${action}`, body, environmentId);
}
export type PhysicalIosOrientation =
  | "portrait"
  | "portrait_upside_down"
  | "landscape_left"
  | "landscape_right";

export type PhysicalIosInputCommand =
  | { readonly type: "tap"; readonly x: number; readonly y: number }
  | {
      readonly type: "swipe";
      readonly x1: number;
      readonly y1: number;
      readonly x2: number;
      readonly y2: number;
      readonly durationMs: number;
    }
  | { readonly type: "typeText"; readonly text: string }
  | { readonly type: "keyPress"; readonly key: string; readonly modifiers: ReadonlyArray<string> }
  | { readonly type: "button"; readonly name: string };

/** Mints a short-lived ticket for `/api/device/physical-ios/:udid/input` WebSocket sessions. */
export async function devicePhysicalInputTicket(
  udid: string,
  signal?: AbortSignal,
): Promise<DeviceHubTicketResponse> {
  const trimmed = udid.trim();
  if (!trimmed) throw new Error("Device ID is required.");
  const payload = await deviceHttpRequest<DeviceHubTicketResponse>(
    "/api/device/physical-ios/input-ticket",
    {
      body: { udid: trimmed },
      method: "POST",
      ...(signal ? { signal } : {}),
    },
  );
  if (typeof payload.ticket !== "string" || payload.ticket.length === 0) {
    throw new Error("Host returned an empty physical iOS input ticket.");
  }
  return payload;
}

export async function devicePhysicalAct(input: {
  readonly udid: string;
  readonly command: PhysicalIosInputCommand;
  readonly orientation?: PhysicalIosOrientation;
}): Promise<unknown> {
  if (!input.udid.trim()) throw new Error("Device ID is required.");
  return deviceHttpRequest<unknown>(
    `/api/device/physical-ios/${encodeURIComponent(input.udid)}/act`,
    {
      method: "POST",
      body: {
        command: input.command,
        callGuard: true,
        bannerGuard: true,
        observeAfter: false,
        settleBeforeObserve: false,
        ...(input.orientation !== undefined ? { orientation: input.orientation } : {}),
      },
    },
  );
}

export const devicePhysicalPairWifi = (input: { udid: string; enabled?: boolean }, env?: EnvironmentId) => physicalMutation(input.udid, "pair-wifi", { enabled: input.enabled ?? true }, env);
export const devicePhysicalControlMode = (input: { udid: string; allowControl: boolean }, env?: EnvironmentId) => physicalMutation(input.udid, "control-mode", { allowControl: input.allowControl }, env);
export const devicePhysicalPause = (input: { udid: string }, env?: EnvironmentId) => physicalMutation(input.udid, "pause", {}, env);
export const devicePhysicalResume = (input: { udid: string }, env?: EnvironmentId) => physicalMutation(input.udid, "resume", {}, env);
export const devicePhysicalStopAllStreams = (input: { udid: string }, env?: EnvironmentId) => physicalMutation(input.udid, "stop-all-streams", {}, env);
/** Operator-only pause of any device session (simulator, emulator, or physical) without closing its card (`POST /api/device/pause`). */
export async function devicePause(
  input: { readonly deviceId: string; readonly hostId?: string },
  environmentId?: EnvironmentId,
): Promise<DeviceServiceState> {
  const deviceId = input.deviceId.trim();
  if (!deviceId) throw new Error("Device ID is required.");
  const state = await deviceHttpRequest<DeviceServiceState>("/api/device/pause", {
    method: "POST",
    body: { deviceId, ...(input.hostId ? { hostId: input.hostId } : {}) },
  });
  if (isRecord(state) && Array.isArray(state.devices)) {
    if (environmentId !== undefined) storeForEnvironment(environmentId).applyState(state);
    else for (const store of storesByEnvironment.values()) store.applyState(state);
  } else if (environmentId !== undefined) {
    void storeForEnvironment(environmentId).fetchState();
  } else {
    for (const store of storesByEnvironment.values()) void store.fetchState();
  }
  return state;
}

/** Operator-only resume of any paused device session (`POST /api/device/resume`). */
export async function deviceResume(
  input: { readonly deviceId: string; readonly hostId?: string },
  environmentId?: EnvironmentId,
): Promise<DeviceServiceState> {
  const deviceId = input.deviceId.trim();
  if (!deviceId) throw new Error("Device ID is required.");
  const state = await deviceHttpRequest<DeviceServiceState>("/api/device/resume", {
    method: "POST",
    body: { deviceId, ...(input.hostId ? { hostId: input.hostId } : {}) },
  });
  if (isRecord(state) && Array.isArray(state.devices)) {
    if (environmentId !== undefined) storeForEnvironment(environmentId).applyState(state);
    else for (const store of storesByEnvironment.values()) store.applyState(state);
  } else if (environmentId !== undefined) {
    void storeForEnvironment(environmentId).fetchState();
  } else {
    for (const store of storesByEnvironment.values()) void store.fetchState();
  }
  return state;
}

/** Operator-only resume of a physical Android phone that emergency stop paused (`POST /api/device/android/resume`). */
export async function deviceAndroidResume(input: { serial: string; hostId?: string }, environmentId?: EnvironmentId) {
  const serial = input.serial.trim();
  if (!serial) throw new Error("Device serial is required.");
  const result = await deviceMutation<{ ok?: boolean; serial?: string; message?: unknown }>(
    "/api/device/android/resume",
    { serial, ...(input.hostId ? { hostId: input.hostId } : {}) },
    environmentId,
  );
  if (result.ok === false) {
    throw new Error(typeof result.message === "string" && result.message.trim() ? result.message : "The host did not resume the device.");
  }
  return result;
}

/** Operator grant or revoke of agent control on a physical Android phone (`POST /api/device/android/control-mode`). */
export async function deviceAndroidControlMode(
  input: { serial: string; allowControl: boolean; hostId?: string },
  environmentId?: EnvironmentId,
) {
  const serial = input.serial.trim();
  if (!serial) throw new Error("Device serial is required.");
  const result = await deviceMutation<{ ok?: boolean; serial?: string; allowControl?: boolean; message?: unknown }>(
    "/api/device/android/control-mode",
    { serial, allowControl: input.allowControl, ...(input.hostId ? { hostId: input.hostId } : {}) },
    environmentId,
  );
  if (result.ok === false) {
    throw new Error(typeof result.message === "string" && result.message.trim() ? result.message : "The host did not change control of the device.");
  }
  return result;
}

export const deviceEnvironment = {
  adbPair: makeDeviceCommand("device.adbPair", (env, input: { address: string; pairingCode: string }) => deviceAdbPair(input, env)),
  adbConnect: makeDeviceCommand("device.adbConnect", (env, input: { address: string }) => deviceAdbConnect(input, env)),
  adbDisconnect: makeDeviceCommand("device.adbDisconnect", (env, input: { address: string }) => deviceAdbDisconnect(input, env)),
  physicalList: makeDeviceCommand("device.physicalList", () => devicePhysicalList()),
  physicalPairWifi: makeDeviceCommand("device.physicalPairWifi", (env, input: { udid: string; enabled?: boolean }) => devicePhysicalPairWifi(input, env)),
  physicalControlMode: makeDeviceCommand("device.physicalControlMode", (env, input: { udid: string; allowControl: boolean }) => devicePhysicalControlMode(input, env)),
  physicalPause: makeDeviceCommand("device.physicalPause", (env, input: { udid: string }) => devicePhysicalPause(input, env)),
  physicalResume: makeDeviceCommand("device.physicalResume", (env, input: { udid: string }) => devicePhysicalResume(input, env)),
  pause: makeDeviceCommand("device.pause", (env, input: { deviceId: string; hostId?: string }) => devicePause(input, env)),
  resume: makeDeviceCommand("device.resume", (env, input: { deviceId: string; hostId?: string }) => deviceResume(input, env)),
  androidResume: makeDeviceCommand("device.androidResume", (env, input: { serial: string; hostId?: string }) => deviceAndroidResume(input, env)),
  androidControlMode: makeDeviceCommand("device.androidControlMode", (env, input: { serial: string; allowControl: boolean; hostId?: string }) => deviceAndroidControlMode(input, env)),
  list: makeDeviceCommand<DeviceListInput, DeviceServiceState>("device.list", (envId, input) =>
    deviceList(input, envId),
  ),
  configure: makeDeviceCommand<DeviceConfigureRequest, DeviceServiceState>(
    "device.configure",
    (envId, input) => deviceConfigure(input, envId),
  ),
  open: makeDeviceCommand<DeviceOpenInput, DeviceSession>("device.open", (envId, input) =>
    deviceOpen(input, envId),
  ),
  close: makeDeviceCommand<DeviceCloseInput, Record<string, never>>(
    "device.close",
    (envId, input) => deviceClose(input, envId),
  ),
  shutdown: makeDeviceCommand<DeviceShutdownInput, Record<string, never>>(
    "device.shutdown",
    (envId, input) => deviceShutdown(input, envId),
  ),
  erase: makeDeviceCommand<DeviceEraseInput, Record<string, never>>(
    "device.erase",
    (envId, input) => deviceErase(input, envId),
  ),
  detail: makeDeviceCommand<DeviceDetailInput, DeviceDetail>("device.detail", (envId, input) =>
    runSerialDetailLane(envId, () => deviceDetail(input)),
  ),
  action: makeDeviceCommand<DeviceActionInput, DeviceDetail>("device.action", (envId, input) =>
    runSerialDetailLane(envId, () => deviceAction(input)),
  ),
} as const;

export function useDeviceState(environmentId: EnvironmentId | null): {
  readonly state: DeviceServiceState;
  readonly loaded: boolean;
  readonly error: string | null;
  readonly refresh: () => void;
} {
  const store = environmentId === null ? null : storeForEnvironment(environmentId);
  const snapshot = useSyncExternalStore(
    store ? store.subscribe : NOOP_SUBSCRIBE,
    store ? store.getSnapshot : () => INITIAL_SNAPSHOT,
    () => INITIAL_SNAPSHOT,
  );
  return {
    state: snapshot.state,
    loaded: snapshot.loaded,
    error: snapshot.error,
    refresh: store ? store.refresh : NOOP_REFRESH,
  };
}

async function resolveHostDeviceHubAccess(
  environmentId: EnvironmentId,
  signal: AbortSignal,
): Promise<DeviceHubAccess> {
  const config = getActiveHostHttpConfig();
  if (!config) {
    throw new Error("No live GOAT host is connected for device hub streaming.");
  }
  const store = storesByEnvironment.get(environmentId);
  const basePath = (store?.getSnapshot().state.hubBasePath || DEFAULT_HUB_BASE_PATH).replace(
    /\/+$/u,
    "",
  );
  const httpBase = `${config.httpBase}${basePath.startsWith("/") ? basePath : `/${basePath}`}`;
  const wsBase = httpBase.replace(/^http/u, "ws");
  if (!config.token) {
    return { httpBase, wsBase, query: {}, credentials: true };
  }
  const { ticket } = await mintDeviceHubTicket(signal);
  return { httpBase, wsBase, query: { wsTicket: ticket }, credentials: false };
}

export const deviceHubAccessAtom = Atom.family((environmentId: EnvironmentId) =>
  Atom.make(() => {
    if (!getActiveHostHttpConfig()) return Effect.never;
    return Effect.tryPromise({
      try: (signal) => retryUntilAnswered(() => resolveHostDeviceHubAccess(environmentId, signal), signal),
      catch: toCommandError,
    });
  }).pipe(Atom.setIdleTTL(60_000), Atom.withLabel(`device-hub-access:${environmentId}`)),
);

const EMPTY_ACCESS_ATOM = Atom.make(AsyncResult.initial<DeviceHubAccess, never>()).pipe(
  Atom.withLabel("device-hub-access:empty"),
);

export function useDeviceHubAccess(
  environmentId: EnvironmentId | null,
  hostId = "local",
): DeviceHubAccess | null {
  const result = useAtomValue(
    environmentId === null ? EMPTY_ACCESS_ATOM : deviceHubAccessAtom(environmentId),
  );
  return AsyncResult.isSuccess(result)
    ? { ...result.value, query: { ...result.value.query, hostId } }
    : null;
}

export function refreshDeviceHubAccess(environmentId: EnvironmentId): void {
  appAtomRegistry.refresh(deviceHubAccessAtom(environmentId));
}

/** Mints a fresh hub ticket for a one-off request that failed with 401. Resolves null on failure. */
export function renewDeviceHubAccess(
  environmentId: EnvironmentId,
  hostId = "local",
): Promise<DeviceHubAccess | null> {
  const atom = deviceHubAccessAtom(environmentId);
  appAtomRegistry.refresh(atom);
  return Effect.runPromise(
    AtomRegistry.getResult(appAtomRegistry, atom, { suspendOnWaiting: true }).pipe(
      Effect.map((access) => ({ ...access, query: { ...access.query, hostId } })),
      Effect.timeout("10 seconds"),
      Effect.orElseSucceed(() => null),
    ),
  );
}

export interface DeviceDetailKey {
  readonly environmentId: EnvironmentId;
  readonly hostId: string;
  readonly deviceId: string;
}

export interface DeviceDetailView {
  /** Settings the host last confirmed, by a read or by an action's answer. */
  readonly detail: DeviceDetail | null;
  readonly error: string | null;
}

export const deviceDetailAtom = Atom.family((key: DeviceDetailKey) =>
  Atom.make<DeviceDetailView>({ detail: null, error: null }).pipe(
    Atom.withLabel(`device-detail:${key.hostId}:${key.deviceId}`),
  ),
);

/**
 * Reads a device's settings into its detail view while mounted. Reads and
 * actions share one serial lane per environment, so a read never answers
 * before an action that was sent ahead of it.
 */
export const deviceDetailReadAtom = Atom.family((key: DeviceDetailKey) =>
  Atom.make((get) =>
    Effect.promise(() =>
      runAtomCommand(
        get.registry,
        deviceEnvironment.detail,
        { environmentId: key.environmentId, input: { hostId: key.hostId, deviceId: key.deviceId } },
        { reportFailure: false },
      ),
    ).pipe(
      Effect.map((result) =>
        get.set(
          deviceDetailAtom(key),
          result._tag === "Success"
            ? { detail: result.value, error: null }
            : { detail: null, error: formatEnvironmentQueryError(result.cause) },
        ),
      ),
    ),
  ).pipe(Atom.withLabel(`device-detail-read:${key.hostId}:${key.deviceId}`)),
);

/**
 * Probes the environment's device hosts while mounted. Probing never installs or starts helpers.
 */
export const deviceHostProbeAtom = Atom.family((environmentId: EnvironmentId) =>
  Atom.make((get) =>
    Effect.promise(() =>
      runAtomCommand(
        get.registry,
        deviceEnvironment.list,
        { environmentId, input: { inspectOnly: true } },
        { reportFailure: false },
      ),
    ).pipe(Effect.asVoid),
  ).pipe(Atom.withLabel(`device-host-probe:${environmentId}`)),
);

export const NO_DEVICE_PROBE_ATOM = Atom.make(AsyncResult.initial<void, never>()).pipe(
  Atom.withLabel("device-host-probe:none"),
);

/** Clears all per-environment device stores (unit tests only). */
export function resetDeviceStateStoreForTests(): void {
  for (const store of storesByEnvironment.values()) {
    store.reset();
  }
  storesByEnvironment.clear();
  detailLanes.clear();
  userOpeningDevices.clear();
  userOpenedSessions.clear();
}

// Local-UI HTTP client & external store for Fleet Routing + Runtime Tiers (`/api/fleet/runtime-status` &
// `/api/fleet/routing-settings`, frozen contract #264). Strictly enforces managed relay `allowProxy=false`,
// Tailscale-only opt-in proxy routing, OpenCodex 1st-class env isolation, and fail-closed CLI Proxy validation.
import { useSyncExternalStore } from "react";
import { resolveHostHttpConfig, type FleetHostHttpConfig } from "./fleetControlClient.ts";

export type TailscaleProbeState = "running" | "stopped" | "missing";
export type TailscaleStatusReason =
  | "running"
  | "not_installed"
  | "not_running"
  | "not_logged_in"
  | "permission_denied"
  | "timeout";
export type CliProxyRouteClass = "none" | "loopback" | "tailnet" | "blocked_tailnet_down";

export interface FleetRuntimeStatusPayload {
  readonly managedRelay: {
    readonly allowProxy: false;
    readonly endpoint: string;
  };
  readonly tailscale: {
    readonly state: TailscaleProbeState;
    readonly statusReason: TailscaleStatusReason;
    readonly tailnetIpv4: string | null;
    readonly magicDnsName: string | null;
    readonly httpsServeEnabled: boolean;
    readonly proxyRoutingEnabled: boolean;
  };
  readonly openCodex: {
    readonly tier: "primary";
    readonly role: "home" | "child" | "standalone";
    readonly healthy: boolean;
    readonly envIsolated: true;
  };
  readonly cliProxy: {
    readonly tier: "secondary";
    readonly enabled: boolean;
    readonly configured: boolean;
    readonly endpoint: string | null;
    readonly routeClass: CliProxyRouteClass;
    readonly healthy: boolean | null;
  };
}

export interface FleetRoutingSettingsUpdate {
  readonly tailscaleProxyRouting?: boolean;
  readonly cliProxyEnabled?: boolean;
  readonly cliProxyEndpoint?: string | null;
}

export interface FleetRuntimeStoreSnapshot {
  readonly phase: "idle" | "loading" | "ready" | "error";
  readonly data: FleetRuntimeStatusPayload | null;
  readonly error: string | null;
  readonly saving: boolean;
  readonly fakeMode: boolean;
}

export type CliProxyEndpointValidationError =
  | "invalid_url"
  | "unsupported_scheme"
  | "userinfo_or_query_disallowed"
  | "too_long"
  | "host_not_allowed"
  | "tailscale_required";

export type CliProxyEndpointValidation =
  | { readonly ok: true; readonly normalized: string; readonly routeClass: "loopback" | "tailnet" }
  | { readonly ok: false; readonly reason: CliProxyEndpointValidationError };

type FetchLike = typeof fetch;

const MAX_ENDPOINT_LEN = 256;
const TS_NET_HOST_RE = /^[a-z0-9](?:[a-z0-9-]{0,61}[a-z0-9])?(?:\.[a-z0-9](?:[a-z0-9-]{0,61}[a-z0-9])?)*\.ts\.net$/i;

export function isTailscaleIpv4(hostname: string): boolean {
  const parts = hostname.split(".");
  if (parts.length !== 4) return false;
  const nums: number[] = [];
  for (const part of parts) {
    if (!/^\d{1,3}$/.test(part)) return false;
    const n = Number.parseInt(part, 10);
    if (!Number.isFinite(n) || n < 0 || n > 255) return false;
    nums.push(n);
  }
  const first = nums[0];
  const second = nums[1];
  return first === 100 && second !== undefined && second >= 64 && second <= 127;
}

export function isLoopbackHost(hostname: string): boolean {
  const lower = hostname.toLowerCase();
  return lower === "127.0.0.1" || lower === "localhost" || lower === "::1" || lower === "[::1]";
}

/**
 * Mirrors B2 fail-closed validation (#264):
 * - http/https only, <= 256 chars, no control chars, no userinfo/query/fragment
 * - host strictly loopback (127.0.0.1, ::1, localhost) OR Tailscale CGNAT 100.64.0.0/10 OR *.ts.net
 * - Tailscale hosts require tailscaleProxyRouting === true AND tailnet running (fail-closed)
 */
export function validateCliProxyEndpoint(
  raw: string,
  opts: { readonly tailscaleProxyRouting: boolean; readonly tailscaleRunning: boolean },
): CliProxyEndpointValidation {
  const trimmed = raw.trim();
  if (trimmed.length === 0) return { ok: false, reason: "invalid_url" };
  if (trimmed.length > MAX_ENDPOINT_LEN) return { ok: false, reason: "too_long" };
  for (let i = 0; i < trimmed.length; i++) {
    const code = trimmed.charCodeAt(i);
    if (code < 0x20 || code === 0x7f) return { ok: false, reason: "invalid_url" };
  }
  let parsed: URL;
  try {
    parsed = new URL(trimmed);
  } catch {
    return { ok: false, reason: "invalid_url" };
  }
  if (parsed.protocol !== "http:" && parsed.protocol !== "https:") {
    return { ok: false, reason: "unsupported_scheme" };
  }
  if (
    trimmed.includes("?") ||
    trimmed.includes("#") ||
    parsed.username !== "" ||
    parsed.password !== "" ||
    parsed.search !== "" ||
    parsed.hash !== ""
  ) {
    return { ok: false, reason: "userinfo_or_query_disallowed" };
  }
  const host = parsed.hostname.toLowerCase();
  if (isLoopbackHost(host)) {
    return { ok: true, normalized: parsed.toString().replace(/\/+$/, ""), routeClass: "loopback" };
  }
  if (isTailscaleIpv4(host) || TS_NET_HOST_RE.test(host)) {
    if (!opts.tailscaleProxyRouting || !opts.tailscaleRunning) {
      return { ok: false, reason: "tailscale_required" };
    }
    return { ok: true, normalized: parsed.toString().replace(/\/+$/, ""), routeClass: "tailnet" };
  }
  return { ok: false, reason: "host_not_allowed" };
}

function authHeaders(token: string, jsonBody = false): Record<string, string> {
  const headers: Record<string, string> = {};
  if (token.length > 0) headers.Authorization = `Bearer ${token}`;
  if (jsonBody) headers["Content-Type"] = "application/json";
  return headers;
}

function asRecord(value: unknown): Record<string, unknown> | null {
  return typeof value === "object" && value !== null && !Array.isArray(value)
    ? (value as Record<string, unknown>)
    : null;
}

function asString(value: unknown): string | null {
  return typeof value === "string" && value.trim().length > 0 ? value.trim() : null;
}

export function parseFleetRuntimeStatus(raw: unknown): FleetRuntimeStatusPayload | null {
  const rec = asRecord(raw);
  if (!rec) return null;
  const managedRec = asRecord(rec.managedRelay);
  const tsRec = asRecord(rec.tailscale);
  const ocRec = asRecord(rec.openCodex);
  const cpRec = asRecord(rec.cliProxy);
  if (!tsRec || !ocRec || !cpRec) return null;

  const tsState: TailscaleProbeState =
    tsRec.state === "running" ? "running" : tsRec.state === "stopped" ? "stopped" : "missing";
  const reasonRaw = asString(tsRec.statusReason);
  const statusReason: TailscaleStatusReason =
    reasonRaw === "running" ||
    reasonRaw === "not_installed" ||
    reasonRaw === "not_running" ||
    reasonRaw === "not_logged_in" ||
    reasonRaw === "permission_denied" ||
    reasonRaw === "timeout"
      ? reasonRaw
      : tsState === "running"
        ? "running"
        : tsState === "stopped"
          ? "not_running"
          : "not_installed";

  const roleRaw = asString(ocRec.role);
  const role: "home" | "child" | "standalone" =
    roleRaw === "home" ? "home" : roleRaw === "child" ? "child" : "standalone";

  const routeRaw = asString(cpRec.routeClass);
  const routeClass: CliProxyRouteClass =
    routeRaw === "loopback" || routeRaw === "tailnet" || routeRaw === "blocked_tailnet_down"
      ? routeRaw
      : "none";

  return {
    managedRelay: {
      allowProxy: false,
      endpoint: asString(managedRec?.endpoint) ?? "https://relay.trygoat.ai",
    },
    tailscale: {
      state: tsState,
      statusReason,
      tailnetIpv4: asString(tsRec.tailnetIpv4),
      magicDnsName: asString(tsRec.magicDnsName),
      httpsServeEnabled: tsRec.httpsServeEnabled === true,
      proxyRoutingEnabled: tsRec.proxyRoutingEnabled === true,
    },
    openCodex: {
      tier: "primary",
      role,
      healthy: ocRec.healthy !== false,
      envIsolated: true,
    },
    cliProxy: {
      tier: "secondary",
      enabled: cpRec.enabled === true,
      configured: cpRec.configured === true,
      endpoint: asString(cpRec.endpoint),
      routeClass,
      healthy: typeof cpRec.healthy === "boolean" ? cpRec.healthy : null,
    },
  };
}

export async function fetchFleetRuntimeStatus(
  config: FleetHostHttpConfig,
  fetchImpl: FetchLike = globalThis.fetch,
): Promise<FleetRuntimeStatusPayload> {
  const res = await fetchImpl(`${config.baseUrl}/api/fleet/runtime-status`, {
    method: "GET",
    cache: "no-store",
    headers: authHeaders(config.token),
  });
  if (!res.ok) throw new Error(`runtime status failed (${res.status})`);
  const parsed = parseFleetRuntimeStatus(await res.json());
  if (!parsed) throw new Error("malformed runtime status payload");
  return parsed;
}

export async function saveFleetRoutingSettings(
  config: FleetHostHttpConfig,
  update: FleetRoutingSettingsUpdate,
  fetchImpl: FetchLike = globalThis.fetch,
): Promise<FleetRuntimeStatusPayload> {
  const res = await fetchImpl(`${config.baseUrl}/api/fleet/routing-settings`, {
    method: "POST",
    cache: "no-store",
    headers: authHeaders(config.token, true),
    body: JSON.stringify(update),
  });
  if (!res.ok) {
    let detail = `routing update failed (${res.status})`;
    try {
      const body = asRecord(await res.json());
      detail = asString(body?.message) ?? asString(body?.error) ?? detail;
    } catch {
      // Ignore non-JSON error payloads safely.
    }
    throw new Error(detail);
  }
  const parsed = parseFleetRuntimeStatus(await res.json());
  if (!parsed) throw new Error("malformed routing settings response");
  return parsed;
}

export function buildFakeFleetRuntimeStatus(
  variant: "ready" | "unavailable" | "blocked" = "ready",
): FleetRuntimeStatusPayload {
  if (variant === "unavailable") {
    return {
      managedRelay: { allowProxy: false, endpoint: "https://relay.trygoat.ai" },
      tailscale: {
        state: "missing",
        statusReason: "not_installed",
        tailnetIpv4: null,
        magicDnsName: null,
        httpsServeEnabled: false,
        proxyRoutingEnabled: false,
      },
      openCodex: { tier: "primary", role: "home", healthy: true, envIsolated: true },
      cliProxy: {
        tier: "secondary",
        enabled: false,
        configured: false,
        endpoint: null,
        routeClass: "none",
        healthy: null,
      },
    };
  }
  if (variant === "blocked") {
    return {
      managedRelay: { allowProxy: false, endpoint: "https://relay.trygoat.ai" },
      tailscale: {
        state: "stopped",
        statusReason: "not_running",
        tailnetIpv4: null,
        magicDnsName: "mac-studio.tailnet.ts.net",
        httpsServeEnabled: false,
        proxyRoutingEnabled: true,
      },
      openCodex: { tier: "primary", role: "home", healthy: true, envIsolated: true },
      cliProxy: {
        tier: "secondary",
        enabled: true,
        configured: true,
        endpoint: "http://100.88.12.4:8317",
        routeClass: "blocked_tailnet_down",
        healthy: false,
      },
    };
  }
  return {
    managedRelay: { allowProxy: false, endpoint: "https://relay.trygoat.ai" },
    tailscale: {
      state: "running",
      statusReason: "running",
      tailnetIpv4: "100.88.12.4",
      magicDnsName: "mbp-hub.tailnet.ts.net",
      httpsServeEnabled: true,
      proxyRoutingEnabled: true,
    },
    openCodex: { tier: "primary", role: "home", healthy: true, envIsolated: true },
    cliProxy: {
      tier: "secondary",
      enabled: false,
      configured: false,
      endpoint: null,
      routeClass: "none",
      healthy: null,
    },
  };
}

// ---------- Shared Reactive External Store (zero component useEffects) ----------

const INITIAL_STATE: FleetRuntimeStoreSnapshot = {
  phase: "idle",
  data: null,
  error: null,
  saving: false,
  fakeMode: false,
};

let storeState: FleetRuntimeStoreSnapshot = INITIAL_STATE;
const storeListeners = new Set<() => void>();
let hydratedBase: string | null = null;
let testConfigOverride: FleetHostHttpConfig | null | undefined;
let testFetchOverride: FetchLike | undefined;

function emit(next: FleetRuntimeStoreSnapshot): void {
  storeState = next;
  for (const listener of storeListeners) listener();
}

/** Another machine whose routing this store reads and changes (Fleet > Routing scoped to it); null: this host. */
let targetOverride: { readonly config: FleetHostHttpConfig; readonly fetchImpl: FetchLike } | null = null;
/** Bumped on every target switch: an answer from an earlier target never lands in the current view. */
let targetGeneration = 0;

/** Point the store at another machine (or back at this host with null); the next read starts fresh. */
export function setFleetRuntimeTarget(target: { readonly config: FleetHostHttpConfig; readonly fetchImpl: FetchLike } | null): void {
  if ((target?.config.baseUrl ?? null) === (targetOverride?.config.baseUrl ?? null)) return;
  targetOverride = target;
  targetGeneration += 1;
  hydratedBase = null;
  emit(INITIAL_STATE);
  if (storeListeners.size > 0) void refreshFleetRuntimeStatus();
}

function activeConfig(): FleetHostHttpConfig | null {
  if (targetOverride) return targetOverride.config;
  if (testConfigOverride !== undefined) return testConfigOverride;
  return resolveHostHttpConfig();
}

function activeFetch(): FetchLike {
  return targetOverride?.fetchImpl ?? testFetchOverride ?? globalThis.fetch;
}

export function configureFleetRuntimeFakeMode(enabled: boolean, variant: "ready" | "unavailable" | "blocked" = "ready"): void {
  if (!enabled) {
    if (storeState.fakeMode) {
      hydratedBase = null;
      emit(INITIAL_STATE);
    }
    return;
  }
  if (storeState.fakeMode && hydratedBase === `fake:${variant}`) return;
  hydratedBase = `fake:${variant}`;
  emit({
    phase: "ready",
    data: buildFakeFleetRuntimeStatus(variant),
    error: null,
    saving: false,
    fakeMode: true,
  });
}

export async function refreshFleetRuntimeStatus(): Promise<FleetRuntimeStatusPayload | null> {
  if (storeState.fakeMode) return storeState.data;
  const config = activeConfig();
  if (!config) return null;
  const gen = targetGeneration;
  const fetchImpl = activeFetch();
  hydratedBase = config.baseUrl;
  emit({ ...storeState, phase: storeState.data ? storeState.phase : "loading", error: null });
  try {
    const data = await fetchFleetRuntimeStatus(config, fetchImpl);
    if (gen !== targetGeneration) return null;
    emit({ ...storeState, phase: "ready", data, error: null });
    return data;
  } catch (err) {
    if (gen !== targetGeneration) return null;
    const message = err instanceof Error ? err.message : "Could not read host runtime status";
    emit({ ...storeState, phase: "error", error: message });
    return null;
  }
}

export async function updateFleetRoutingSettings(
  update: FleetRoutingSettingsUpdate,
): Promise<FleetRuntimeStatusPayload | null> {
  if (storeState.fakeMode && storeState.data) {
    const nextTsProxy = update.tailscaleProxyRouting ?? storeState.data.tailscale.proxyRoutingEnabled;
    const nextCliEnabled = update.cliProxyEnabled ?? storeState.data.cliProxy.enabled;
    const nextCliEndpoint =
      update.cliProxyEndpoint !== undefined ? update.cliProxyEndpoint : storeState.data.cliProxy.endpoint;
    let routeClass: CliProxyRouteClass = "none";
    if (nextCliEnabled && nextCliEndpoint) {
      const check = validateCliProxyEndpoint(nextCliEndpoint, {
        tailscaleProxyRouting: nextTsProxy,
        tailscaleRunning: storeState.data.tailscale.state === "running",
      });
      if (!check.ok) {
        routeClass = check.reason === "tailscale_required" ? "blocked_tailnet_down" : "none";
      } else {
        routeClass = check.routeClass;
      }
    }
    const nextData: FleetRuntimeStatusPayload = {
      ...storeState.data,
      tailscale: { ...storeState.data.tailscale, proxyRoutingEnabled: nextTsProxy },
      cliProxy: {
        ...storeState.data.cliProxy,
        enabled: nextCliEnabled,
        configured: Boolean(nextCliEndpoint),
        endpoint: nextCliEndpoint,
        routeClass,
      },
    };
    emit({ ...storeState, phase: "ready", data: nextData, error: null, saving: false });
    return nextData;
  }
  const config = activeConfig();
  if (!config) throw new Error("Local host is not connected.");
  const gen = targetGeneration;
  const fetchImpl = activeFetch();
  emit({ ...storeState, saving: true, error: null });
  try {
    const data = await saveFleetRoutingSettings(config, update, fetchImpl);
    if (gen !== targetGeneration) return null;
    emit({ ...storeState, phase: "ready", data, error: null, saving: false });
    return data;
  } catch (err) {
    if (gen !== targetGeneration) return null;
    const msg = err instanceof Error ? err.message : "Could not save routing settings";
    emit({ ...storeState, saving: false, error: msg });
    throw err;
  }
}

function subscribe(listener: () => void): () => void {
  storeListeners.add(listener);
  if (!storeState.fakeMode) {
    const config = activeConfig();
    if (config && hydratedBase !== config.baseUrl) {
      void refreshFleetRuntimeStatus();
    }
  }
  return () => {
    storeListeners.delete(listener);
  };
}

function getSnapshot(): FleetRuntimeStoreSnapshot {
  return storeState;
}

export function useFleetRuntimeStatus(): FleetRuntimeStoreSnapshot {
  return useSyncExternalStore(subscribe, getSnapshot, getSnapshot);
}

/** Test-only store reset & dependency injection hook. */
export function __resetFleetRuntimeStoreForTests(opts?: {
  readonly snapshot?: FleetRuntimeStoreSnapshot;
  readonly config?: FleetHostHttpConfig | null;
  readonly fetchImpl?: FetchLike;
}): void {
  hydratedBase = null;
  testConfigOverride = opts?.config;
  testFetchOverride = opts?.fetchImpl;
  emit(opts?.snapshot ?? INITIAL_STATE);
}

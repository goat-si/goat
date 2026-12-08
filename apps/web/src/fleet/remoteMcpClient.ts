// Host HTTP client + reactive external store for M5 Remote MCP Connect (#363 frozen contract).
// Talks to local goat2-host endpoints /api/fleet/remote-mcp/{status,settings,grants,revoke,revoke-all}.
// Never persists minted g2mcp_ tokens to disk, localStorage, or URLs.
import { useSyncExternalStore } from "react";
import { resolveHostHttpConfig, type FleetHostHttpConfig } from "./fleetControlClient.ts";

export type RemoteMcpScope = "mcp:read" | "mcp:read mcp:act" | "mcp:full";
export type RemoteMcpState = "off" | "connecting" | "connected" | "error";
export type RemoteMcpTtlDays = 7 | 30 | 90;

export interface RemoteMcpGrantRow {
  readonly grantId: string;
  readonly nodeId: string;
  readonly label: string;
  readonly scope: RemoteMcpScope;
  readonly tokenPrefix: string;
  readonly createdAtMs: number;
  readonly expiresAtMs: number;
  readonly lastSeenAtMs: number | null;
  readonly callCount: number;
}

export interface RemoteMcpStatusPayload {
  readonly enabled: boolean;
  readonly state: RemoteMcpState;
  readonly gatewayUrl: string;
  readonly mcpEndpoint: string | null;
  readonly defaultScope: RemoteMcpScope;
  readonly encryptionNotice: "tls_not_e2ee";
  readonly grants: ReadonlyArray<RemoteMcpGrantRow>;
}

export interface RemoteMcpMintResult {
  readonly grant: RemoteMcpGrantRow;
  readonly token: string;
}

export interface RemoteMcpStoreSnapshot {
  readonly phase: "idle" | "loading" | "ready" | "error";
  readonly data: RemoteMcpStatusPayload | null;
  readonly error: string | null;
  readonly saving: boolean;
  readonly fakeMode: boolean;
}

export type RemoteMcpFakeVariant = "off" | "active" | "remote_locked";

type FetchLike = (input: RequestInfo | URL, init?: RequestInit) => Promise<Response>;

const DEFAULT_GATEWAY_URL = "https://mcp.trygoat.ai";

function asRecord(v: unknown): Record<string, unknown> | null {
  return v !== null && typeof v === "object" && !Array.isArray(v) ? (v as Record<string, unknown>) : null;
}

function asString(v: unknown): string | null {
  return typeof v === "string" && v.trim().length > 0 ? v.trim() : null;
}

function asNumber(v: unknown): number | null {
  return typeof v === "number" && Number.isFinite(v) ? v : null;
}

function parseScope(raw: unknown): RemoteMcpScope {
  if (raw === "mcp:full") return "mcp:full";
  if (raw === "mcp:read mcp:act") return "mcp:read mcp:act";
  return "mcp:read";
}

function parseState(raw: unknown): RemoteMcpState {
  if (raw === "connecting" || raw === "connected" || raw === "error" || raw === "off") return raw;
  return "off";
}

export function parseRemoteMcpGrant(raw: unknown): RemoteMcpGrantRow | null {
  const rec = asRecord(raw);
  if (!rec) return null;
  const grantId = asString(rec.grantId);
  const label = asString(rec.label);
  if (!grantId || !label) return null;
  return {
    grantId,
    nodeId: asString(rec.nodeId) ?? "",
    label,
    scope: parseScope(rec.scope),
    tokenPrefix: asString(rec.tokenPrefix) ?? "g2mcp_",
    createdAtMs: asNumber(rec.createdAtMs) ?? 0,
    expiresAtMs: asNumber(rec.expiresAtMs) ?? 0,
    lastSeenAtMs: asNumber(rec.lastSeenAtMs),
    callCount: Math.max(0, Math.floor(asNumber(rec.callCount) ?? 0)),
  };
}

export function parseRemoteMcpStatus(raw: unknown): RemoteMcpStatusPayload | null {
  const rec = asRecord(raw);
  if (!rec) return null;
  const rawGrants = Array.isArray(rec.grants) ? rec.grants : [];
  const grants: RemoteMcpGrantRow[] = [];
  for (const item of rawGrants) {
    const parsed = parseRemoteMcpGrant(item);
    if (parsed) grants.push(parsed);
  }
  return {
    enabled: rec.enabled === true,
    state: parseState(rec.state),
    gatewayUrl: asString(rec.gatewayUrl) ?? DEFAULT_GATEWAY_URL,
    mcpEndpoint: asString(rec.mcpEndpoint),
    defaultScope: parseScope(rec.defaultScope),
    encryptionNotice: "tls_not_e2ee",
    grants,
  };
}

function authHeaders(token: string, json = false): Record<string, string> {
  const headers: Record<string, string> = { Authorization: `Bearer ${token}` };
  if (json) headers["Content-Type"] = "application/json";
  return headers;
}

async function readError(res: Response, fallback: string): Promise<string> {
  try {
    const body = asRecord(await res.json());
    const msg = asString(body?.message) ?? asString(body?.error);
    if (msg) return msg;
  } catch {
    // Ignore non-JSON error payloads safely.
  }
  return fallback;
}

export async function fetchRemoteMcpStatus(
  config: FleetHostHttpConfig,
  fetchImpl: FetchLike = globalThis.fetch,
): Promise<RemoteMcpStatusPayload> {
  const res = await fetchImpl(`${config.baseUrl}/api/fleet/remote-mcp/status`, {
    method: "GET",
    cache: "no-store",
    headers: authHeaders(config.token),
  });
  if (!res.ok) throw new Error(await readError(res, `remote mcp status failed (${res.status})`));
  const parsed = parseRemoteMcpStatus(await res.json());
  if (!parsed) throw new Error("malformed remote mcp status response");
  return parsed;
}

export async function saveRemoteMcpSettings(
  config: FleetHostHttpConfig,
  update: { readonly enabled?: boolean; readonly defaultScope?: RemoteMcpScope },
  fetchImpl: FetchLike = globalThis.fetch,
): Promise<RemoteMcpStatusPayload> {
  const res = await fetchImpl(`${config.baseUrl}/api/fleet/remote-mcp/settings`, {
    method: "POST",
    cache: "no-store",
    headers: authHeaders(config.token, true),
    body: JSON.stringify(update),
  });
  if (!res.ok) throw new Error(await readError(res, `remote mcp settings failed (${res.status})`));
  const parsed = parseRemoteMcpStatus(await res.json());
  if (!parsed) throw new Error("malformed remote mcp settings response");
  return parsed;
}

export async function mintRemoteMcpGrant(
  config: FleetHostHttpConfig,
  input: {
    readonly label: string;
    readonly scope: RemoteMcpScope;
    readonly ttlDays: RemoteMcpTtlDays;
    readonly confirmAutonomous?: boolean;
  },
  fetchImpl: FetchLike = globalThis.fetch,
): Promise<RemoteMcpMintResult> {
  const res = await fetchImpl(`${config.baseUrl}/api/fleet/remote-mcp/grants`, {
    method: "POST",
    cache: "no-store",
    headers: authHeaders(config.token, true),
    body: JSON.stringify(input),
  });
  if (!res.ok) throw new Error(await readError(res, `client token creation failed (${res.status})`));
  const rec = asRecord(await res.json());
  const grant = parseRemoteMcpGrant(rec?.grant);
  const token = asString(rec?.token);
  if (!grant || !token) throw new Error("malformed client token response");
  return { grant, token };
}

export async function revokeRemoteMcpGrant(
  config: FleetHostHttpConfig,
  grantId: string,
  fetchImpl: FetchLike = globalThis.fetch,
): Promise<void> {
  const res = await fetchImpl(`${config.baseUrl}/api/fleet/remote-mcp/revoke`, {
    method: "POST",
    cache: "no-store",
    headers: authHeaders(config.token, true),
    body: JSON.stringify({ grantId }),
  });
  if (!res.ok) throw new Error(await readError(res, `revoke failed (${res.status})`));
}

export async function revokeAllRemoteMcpGrants(
  config: FleetHostHttpConfig,
  fetchImpl: FetchLike = globalThis.fetch,
): Promise<void> {
  const res = await fetchImpl(`${config.baseUrl}/api/fleet/remote-mcp/revoke-all`, {
    method: "POST",
    cache: "no-store",
    headers: authHeaders(config.token, true),
    body: JSON.stringify({}),
  });
  if (!res.ok) throw new Error(await readError(res, `revoke-all failed (${res.status})`));
}

export function buildMcpClientJsonSnippet(endpoint: string, token: string): string {
  return JSON.stringify(
    {
      mcpServers: {
        goat2: {
          url: endpoint,
          headers: {
            Authorization: `Bearer ${token}`,
          },
        },
      },
    },
    null,
    2,
  );
}

export function buildFakeRemoteMcpStatus(variant: RemoteMcpFakeVariant = "active"): RemoteMcpStatusPayload {
  const now = Date.UTC(2026, 11, 6, 12, 0, 0);
  if (variant === "off") {
    return {
      enabled: false,
      state: "off",
      gatewayUrl: DEFAULT_GATEWAY_URL,
      mcpEndpoint: null,
      defaultScope: "mcp:read",
      encryptionNotice: "tls_not_e2ee",
      grants: [],
    };
  }
  return {
    enabled: true,
    state: "connected",
    gatewayUrl: DEFAULT_GATEWAY_URL,
    mcpEndpoint: "https://mcp.trygoat.ai/m/node-mbp-hub/mcp",
    defaultScope: "mcp:read",
    encryptionNotice: "tls_not_e2ee",
    grants: [
      {
        grantId: "gr_01_grokbot",
        nodeId: "node-mbp-hub",
        label: "Grok Bot",
        scope: "mcp:full",
        tokenPrefix: "g2mcp_01gr",
        createdAtMs: now - 3 * 86_400_000,
        expiresAtMs: now + 27 * 86_400_000,
        lastSeenAtMs: now - 2 * 60_000,
        callCount: 142,
      },
      {
        grantId: "gr_02_claude",
        nodeId: "node-mbp-hub",
        label: "Claude Code",
        scope: "mcp:read mcp:act",
        tokenPrefix: "g2mcp_02cl",
        createdAtMs: now - 7 * 86_400_000,
        expiresAtMs: now + 83 * 86_400_000,
        lastSeenAtMs: now - 45 * 60_000,
        callCount: 28,
      },
    ],
  };
}

// ---------- Shared External Store (zero component useEffects) ----------

const INITIAL_SNAPSHOT: RemoteMcpStoreSnapshot = {
  phase: "idle",
  data: null,
  error: null,
  saving: false,
  fakeMode: false,
};

let storeState: RemoteMcpStoreSnapshot = INITIAL_SNAPSHOT;
const listeners = new Set<() => void>();
let hydratedBase: string | null = null;
let testConfigOverride: FleetHostHttpConfig | null | undefined;
let testFetchOverride: FetchLike | undefined;
/** Another machine whose Remote MCP Connect this store reads and changes (Fleet > Routing scoped to it); null: this host. */
let targetOverride: { readonly config: FleetHostHttpConfig; readonly fetchImpl: FetchLike } | null = null;
/** Bumped on every target switch: an answer from an earlier target never lands in the current view. */
let targetGeneration = 0;

/** Which target the store reads now: an action confirmed after a switch compares it and stops. */
export function remoteMcpTargetGeneration(): number {
  return targetGeneration;
}

/** Point the store at another machine (or back at this host with null); the next read starts fresh. */
export function setRemoteMcpTarget(target: { readonly config: FleetHostHttpConfig; readonly fetchImpl: FetchLike } | null): void {
  if ((target?.config.baseUrl ?? null) === (targetOverride?.config.baseUrl ?? null)) return;
  targetOverride = target;
  targetGeneration += 1;
  hydratedBase = null;
  emit(INITIAL_SNAPSHOT);
  // The band is already open: read the new machine now.
  if (listeners.size > 0) void refreshRemoteMcpStatus();
}

function emit(next: RemoteMcpStoreSnapshot): void {
  storeState = next;
  for (const listener of listeners) listener();
}

function activeConfig(): FleetHostHttpConfig | null {
  if (targetOverride) return targetOverride.config;
  if (testConfigOverride !== undefined) return testConfigOverride;
  return resolveHostHttpConfig();
}

function activeFetch(): FetchLike {
  return targetOverride?.fetchImpl ?? testFetchOverride ?? globalThis.fetch;
}

export function configureRemoteMcpFakeMode(enabled: boolean, variant: RemoteMcpFakeVariant = "active"): void {
  if (!enabled) {
    if (storeState.fakeMode) {
      hydratedBase = null;
      emit(INITIAL_SNAPSHOT);
    }
    return;
  }
  if (storeState.fakeMode && hydratedBase === `fake:${variant}`) return;
  hydratedBase = `fake:${variant}`;
  emit({
    phase: "ready",
    data: buildFakeRemoteMcpStatus(variant),
    error: null,
    saving: false,
    fakeMode: true,
  });
}

export async function refreshRemoteMcpStatus(): Promise<RemoteMcpStatusPayload | null> {
  if (storeState.fakeMode) return storeState.data;
  const config = activeConfig();
  if (!config) return null;
  const gen = targetGeneration;
  const fetchImpl = activeFetch();
  hydratedBase = config.baseUrl;
  emit({ ...storeState, phase: storeState.data ? storeState.phase : "loading", error: null });
  try {
    const data = await fetchRemoteMcpStatus(config, fetchImpl);
    if (gen !== targetGeneration) return null;
    emit({ ...storeState, phase: "ready", data, error: null });
    return data;
  } catch (err) {
    if (gen !== targetGeneration) return null;
    const msg = err instanceof Error ? err.message : "Could not read Remote MCP status";
    emit({ ...storeState, phase: "error", error: msg });
    return null;
  }
}

export async function updateRemoteMcpSettings(update: {
  readonly enabled?: boolean;
  readonly defaultScope?: RemoteMcpScope;
}): Promise<RemoteMcpStatusPayload | null> {
  if (storeState.fakeMode && storeState.data) {
    const nextEnabled = update.enabled ?? storeState.data.enabled;
    const next: RemoteMcpStatusPayload = {
      ...storeState.data,
      enabled: nextEnabled,
      state: nextEnabled ? "connected" : "off",
      mcpEndpoint: nextEnabled ? (storeState.data.mcpEndpoint ?? "https://mcp.trygoat.ai/m/node-mbp-hub/mcp") : null,
      defaultScope: update.defaultScope ?? storeState.data.defaultScope,
    };
    emit({ ...storeState, data: next, saving: false, error: null });
    return next;
  }
  const config = activeConfig();
  if (!config) return null;
  const gen = targetGeneration;
  const fetchImpl = activeFetch();
  emit({ ...storeState, saving: true, error: null });
  try {
    const data = await saveRemoteMcpSettings(config, update, fetchImpl);
    if (gen !== targetGeneration) return null;
    emit({ ...storeState, phase: "ready", data, saving: false, error: null });
    return data;
  } catch (err) {
    if (gen !== targetGeneration) return null;
    const msg = err instanceof Error ? err.message : "Could not update Remote MCP settings";
    emit({ ...storeState, saving: false, error: msg });
    throw err;
  }
}

export async function createRemoteMcpClientToken(input: {
  readonly label: string;
  readonly scope: RemoteMcpScope;
  readonly ttlDays: RemoteMcpTtlDays;
  readonly confirmAutonomous?: boolean;
}): Promise<RemoteMcpMintResult | null> {
  if (storeState.fakeMode && storeState.data) {
    const now = Date.now();
    const id = `gr_demo_${now.toString(36)}`;
    const grant: RemoteMcpGrantRow = {
      grantId: id,
      nodeId: "node-mbp-hub",
      label: input.label.trim(),
      scope: input.scope,
      tokenPrefix: "g2mcp_demo",
      createdAtMs: now,
      expiresAtMs: now + input.ttlDays * 86_400_000,
      lastSeenAtMs: null,
      callCount: 0,
    };
    emit({
      ...storeState,
      data: { ...storeState.data, grants: [grant, ...storeState.data.grants] },
      saving: false,
      error: null,
    });
    return { grant, token: `g2mcp_${id}.demo_preview_secret_token_shown_once` };
  }
  const config = activeConfig();
  if (!config) return null;
  const gen = targetGeneration;
  const fetchImpl = activeFetch();
  emit({ ...storeState, saving: true, error: null });
  try {
    const minted = await mintRemoteMcpGrant(config, input, fetchImpl);
    // Another machine was chosen meanwhile: its view never shows this token.
    if (gen !== targetGeneration) return null;
    const current = storeState.data;
    emit({
      ...storeState,
      phase: "ready",
      data: current ? { ...current, grants: [minted.grant, ...current.grants] } : current,
      saving: false,
      error: null,
    });
    return minted;
  } catch (err) {
    if (gen !== targetGeneration) return null;
    const msg = err instanceof Error ? err.message : "Could not create client token";
    emit({ ...storeState, saving: false, error: msg });
    throw err;
  }
}

export async function revokeRemoteMcpClientToken(grantId: string): Promise<void> {
  if (storeState.fakeMode && storeState.data) {
    emit({
      ...storeState,
      data: {
        ...storeState.data,
        grants: storeState.data.grants.filter((g) => g.grantId !== grantId),
      },
      saving: false,
    });
    return;
  }
  const config = activeConfig();
  if (!config) return;
  const gen = targetGeneration;
  const fetchImpl = activeFetch();
  emit({ ...storeState, saving: true, error: null });
  try {
    await revokeRemoteMcpGrant(config, grantId, fetchImpl);
    if (gen !== targetGeneration) return;
    const current = storeState.data;
    emit({
      ...storeState,
      data: current
        ? { ...current, grants: current.grants.filter((g) => g.grantId !== grantId) }
        : current,
      saving: false,
    });
  } catch (err) {
    if (gen !== targetGeneration) return;
    const msg = err instanceof Error ? err.message : "Could not revoke client token";
    emit({ ...storeState, saving: false, error: msg });
    throw err;
  }
}

export async function disconnectAndRevokeAllRemoteMcp(): Promise<void> {
  if (storeState.fakeMode && storeState.data) {
    emit({
      ...storeState,
      data: {
        ...storeState.data,
        enabled: false,
        state: "off",
        mcpEndpoint: null,
        grants: [],
      },
      saving: false,
    });
    return;
  }
  const config = activeConfig();
  if (!config) return;
  const gen = targetGeneration;
  const fetchImpl = activeFetch();
  emit({ ...storeState, saving: true, error: null });
  try {
    await revokeAllRemoteMcpGrants(config, fetchImpl);
    const refreshed = await fetchRemoteMcpStatus(config, fetchImpl);
    if (gen !== targetGeneration) return;
    emit({ ...storeState, phase: "ready", data: refreshed, saving: false, error: null });
  } catch (err) {
    if (gen !== targetGeneration) return;
    const msg = err instanceof Error ? err.message : "Could not revoke all client tokens";
    emit({ ...storeState, saving: false, error: msg });
    throw err;
  }
}

function subscribe(listener: () => void): () => void {
  listeners.add(listener);
  if (!storeState.fakeMode) {
    const config = activeConfig();
    if (config && hydratedBase !== config.baseUrl) {
      void refreshRemoteMcpStatus();
    }
  }
  return () => {
    listeners.delete(listener);
  };
}

function getSnapshot(): RemoteMcpStoreSnapshot {
  return storeState;
}

export function useRemoteMcpStatus(): RemoteMcpStoreSnapshot {
  return useSyncExternalStore(subscribe, getSnapshot, getSnapshot);
}

export function __resetRemoteMcpStoreForTests(opts?: {
  readonly snapshot?: RemoteMcpStoreSnapshot;
  readonly config?: FleetHostHttpConfig | null;
  readonly fetchImpl?: FetchLike;
}): void {
  hydratedBase = null;
  testConfigOverride = opts?.config;
  testFetchOverride = opts?.fetchImpl;
  emit(opts?.snapshot ?? INITIAL_SNAPSHOT);
}

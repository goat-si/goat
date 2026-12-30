// Never persists minted g2mcp_ tokens to disk, localStorage, or URLs.
import { authHeaders } from "../host/authHeaders.ts";
import { useSyncExternalStore } from "react";
import type { FleetHostHttpConfig } from "./fleetControlClient.ts";
import { createFleetStatusStore, type FleetStatusSnapshot } from "./fleetStatusStore.ts";
import { asRecord, asNonEmptyString as asString } from "~/lib/records.ts";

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

export type RemoteMcpStoreSnapshot = FleetStatusSnapshot<RemoteMcpStatusPayload>;

export type RemoteMcpFakeVariant = "off" | "active" | "remote_locked";

type FetchLike = (input: RequestInfo | URL, init?: RequestInit) => Promise<Response>;

const DEFAULT_GATEWAY_URL = "https://mcp.trygoat.ai";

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

async function remoteMcpRequest(
  config: FleetHostHttpConfig,
  fetchImpl: FetchLike,
  path: string,
  failure: string,
  body?: object,
): Promise<Response> {
  const res = await fetchImpl(`${config.baseUrl}/api/fleet/remote-mcp/${path}`, {
    method: body ? "POST" : "GET",
    cache: "no-store",
    headers: authHeaders(config.token, body !== undefined, "include"),
    ...(body ? { body: JSON.stringify(body) } : {}),
  });
  if (!res.ok) throw new Error(await readError(res, `${failure} (${res.status})`));
  return res;
}

export async function fetchRemoteMcpStatus(
  config: FleetHostHttpConfig,
  fetchImpl: FetchLike = globalThis.fetch,
): Promise<RemoteMcpStatusPayload> {
  const res = await remoteMcpRequest(config, fetchImpl, "status", "remote mcp status failed");
  const parsed = parseRemoteMcpStatus(await res.json());
  if (!parsed) throw new Error("malformed remote mcp status response");
  return parsed;
}

export async function saveRemoteMcpSettings(
  config: FleetHostHttpConfig,
  update: { readonly enabled?: boolean; readonly defaultScope?: RemoteMcpScope },
  fetchImpl: FetchLike = globalThis.fetch,
): Promise<RemoteMcpStatusPayload> {
  const res = await remoteMcpRequest(config, fetchImpl, "settings", "remote mcp settings failed", update);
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
  const res = await remoteMcpRequest(config, fetchImpl, "grants", "client token creation failed", input);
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
  await remoteMcpRequest(config, fetchImpl, "revoke", "revoke failed", { grantId });
}

export async function revokeAllRemoteMcpGrants(
  config: FleetHostHttpConfig,
  fetchImpl: FetchLike = globalThis.fetch,
): Promise<void> {
  await remoteMcpRequest(config, fetchImpl, "revoke-all", "revoke-all failed", {});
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

const store = createFleetStatusStore<RemoteMcpStatusPayload, RemoteMcpFakeVariant>(
  fetchRemoteMcpStatus,
  "Could not read Remote MCP status",
  buildFakeRemoteMcpStatus,
  "active",
);

export const setRemoteMcpTarget = store.setTarget;
export const configureRemoteMcpFakeMode = store.configureFakeMode;
export const refreshRemoteMcpStatus = store.refresh;
export const __resetRemoteMcpStoreForTests = store.resetForTests;
export const remoteMcpTargetGeneration = store.targetGeneration;

export function useRemoteMcpStatus(): RemoteMcpStoreSnapshot {
  return useSyncExternalStore(store.subscribe, store.getSnapshot, store.getSnapshot);
}

export async function updateRemoteMcpSettings(update: {
  readonly enabled?: boolean;
  readonly defaultScope?: RemoteMcpScope;
}): Promise<RemoteMcpStatusPayload | null> {
  const storeState = store.getSnapshot();
  if (storeState.fakeMode && storeState.data) {
    const nextEnabled = update.enabled ?? storeState.data.enabled;
    const next: RemoteMcpStatusPayload = {
      ...storeState.data,
      enabled: nextEnabled,
      state: nextEnabled ? "connected" : "off",
      mcpEndpoint: nextEnabled ? (storeState.data.mcpEndpoint ?? "https://mcp.trygoat.ai/m/node-mbp-hub/mcp") : null,
      defaultScope: update.defaultScope ?? storeState.data.defaultScope,
    };
    store.emit({ ...storeState, data: next, saving: false, error: null });
    return next;
  }
  return store.save(
    (config, fetchImpl) => saveRemoteMcpSettings(config, update, fetchImpl),
    (data) => ({ phase: "ready", data, error: null }),
    "Could not update Remote MCP settings",
  );
}

export async function createRemoteMcpClientToken(input: {
  readonly label: string;
  readonly scope: RemoteMcpScope;
  readonly ttlDays: RemoteMcpTtlDays;
  readonly confirmAutonomous?: boolean;
}): Promise<RemoteMcpMintResult | null> {
  const storeState = store.getSnapshot();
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
    store.emit({
      ...storeState,
      data: { ...storeState.data, grants: [grant, ...storeState.data.grants] },
      saving: false,
      error: null,
    });
    return { grant, token: `g2mcp_${id}.demo_preview_secret_token_shown_once` };
  }
  return store.save(
    (config, fetchImpl) => mintRemoteMcpGrant(config, input, fetchImpl),
    (minted, current) => ({
      phase: "ready",
      data: current ? { ...current, grants: [minted.grant, ...current.grants] } : current,
      error: null,
    }),
    "Could not create client token",
  );
}

export async function revokeRemoteMcpClientToken(grantId: string): Promise<void> {
  const storeState = store.getSnapshot();
  if (storeState.fakeMode && storeState.data) {
    store.emit({
      ...storeState,
      data: {
        ...storeState.data,
        grants: storeState.data.grants.filter((g) => g.grantId !== grantId),
      },
      saving: false,
    });
    return;
  }
  await store.save(
    (config, fetchImpl) => revokeRemoteMcpGrant(config, grantId, fetchImpl),
    (_, current) => ({
      data: current ? { ...current, grants: current.grants.filter((g) => g.grantId !== grantId) } : current,
    }),
    "Could not revoke client token",
  );
}

export async function disconnectAndRevokeAllRemoteMcp(): Promise<void> {
  const storeState = store.getSnapshot();
  if (storeState.fakeMode && storeState.data) {
    store.emit({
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
  await store.save(
    async (config, fetchImpl) => {
      await revokeAllRemoteMcpGrants(config, fetchImpl);
      return fetchRemoteMcpStatus(config, fetchImpl);
    },
    (data) => ({ phase: "ready", data, error: null }),
    "Could not revoke all client tokens",
  );
}

// External store for Settings -> Skills & MCP -> Connectors Hub (`/api/connectors/*`).
// Zero useEffect hooks: initial snapshot fetch runs from the useSyncExternalStore subscribe
// callback and cancels stale requests automatically when the selected machine scope changes.
import type {
  BotReadOnlyAllowRecord,
  ConnectorApprovalDecisionRequest,
  ConnectorToolTierUpdateRequest,
  ConnectorsSnapshot,
  ToolApprovalTier,
} from "@goat2/contracts-rs";
import { useSyncExternalStore } from "react";
import { hasDesktopOpener, openInDesktopBrowser } from "../../auth/browserTab.ts";
import { subscribeDesktopHostEndpoint } from "../../host/desktopHostEndpoint.ts";
import { hostAuthToken, hostHttpBase } from "../../host/hostHttpBase.ts";
import { hostedHttp } from "../../hosted/hostedHttp.ts";
import "../../i18n/groups/providerSetup.ts";
import { webT } from "../../i18n/index.ts";

export type ConnectorsFetchState = "idle" | "loading" | "ready" | "error";

export interface ConnectorsScopeSnapshot {
  readonly status: ConnectorsFetchState;
  readonly data: ConnectorsSnapshot | null;
  readonly busyKey: string | null;
  readonly errorCode: string | null;
  readonly errorMessage: string | null;
}

export interface ConnectorMutationOutcome {
  readonly ok: boolean;
  readonly code?: string;
  readonly message?: string;
}

const INITIAL_SNAPSHOT: ConnectorsScopeSnapshot = {
  status: "idle",
  data: null,
  busyKey: null,
  errorCode: null,
  errorMessage: null,
};

interface ScopeEntry {
  snapshot: ConnectorsScopeSnapshot;
  listeners: Set<() => void>;
  controller: AbortController | null;
  generation: number;
}

const entries = new Map<string, ScopeEntry>();
const subscribeCache = new Map<string, (listener: () => void) => () => void>();
const snapshotCache = new Map<string, () => ConnectorsScopeSnapshot>();

export function connectorsScopeKey(remoteMachineId: string | null): string {
  return remoteMachineId ?? "local";
}

function getOrCreateEntry(key: string): ScopeEntry {
  let entry = entries.get(key);
  if (!entry) {
    entry = {
      snapshot: INITIAL_SNAPSHOT,
      listeners: new Set(),
      controller: null,
      generation: 0,
    };
    entries.set(key, entry);
  }
  return entry;
}

function emit(entry: ScopeEntry, next: ConnectorsScopeSnapshot) {
  entry.snapshot = next;
  for (const listener of entry.listeners) {
    listener();
  }
}

interface ResolvedEndpoint {
  readonly base: string;
  readonly fetchFn: typeof fetch;
  readonly token: string | null;
}

export function resolveEndpoint(): ResolvedEndpoint | null {
  const hosted = hostedHttp();
  if (hosted) {
    return { base: hosted.base.replace(/\/$/, ""), fetchFn: hosted.fetch, token: null };
  }
  const base =
    hostHttpBase() ??
    (typeof window !== "undefined" && window.location?.origin ? window.location.origin : null);
  if (!base) return null;
  return { base: base.replace(/\/$/, ""), fetchFn: fetch.bind(globalThis), token: hostAuthToken() };
}

function buildUrl(base: string, path: string, remoteMachineId: string | null): string {
  const query = remoteMachineId ? `?machine=${encodeURIComponent(remoteMachineId)}` : "";
  return `${base}${path}${query}`;
}

export function buildHeaders(token: string | null, withJsonBody: boolean): Record<string, string> {
  const headers: Record<string, string> = {};
  if (token) headers.Authorization = `Bearer ${token}`;
  if (withJsonBody) headers["Content-Type"] = "application/json";
  return headers;
}

interface ErrorBody {
  readonly code?: string;
  /** The sign-in routes name their reason here (McpOAuthErrorBody). */
  readonly error?: string;
  readonly message?: string;
}

/** GitHub is signed in to under Source Control, so it is no app to connect. Older hosts still list it. */
function withoutSourceControl(snapshot: ConnectorsSnapshot): ConnectorsSnapshot {
  return {
    ...snapshot,
    catalog: (snapshot.catalog ?? []).filter((entry) => entry.channelPlatform !== "github"),
    channels: (snapshot.channels ?? []).filter((channel) => channel.platform !== "github"),
  };
}

export async function refreshConnectors(
  remoteMachineId: string | null,
): Promise<void> {
  const key = connectorsScopeKey(remoteMachineId);
  const entry = getOrCreateEntry(key);
  entry.controller?.abort();
  const controller = new AbortController();
  entry.controller = controller;
  const reqGen = ++entry.generation;

  const endpoint = resolveEndpoint();
  if (!endpoint) {
    emit(entry, {
      ...entry.snapshot,
      status: "error",
      errorCode: "host_offline",
      errorMessage: null,
    });
    return;
  }

  emit(entry, {
    ...entry.snapshot,
    status: entry.snapshot.data ? "ready" : "loading",
    errorCode: null,
    errorMessage: null,
  });

  try {
    const response = await endpoint.fetchFn(
      buildUrl(endpoint.base, "/api/connectors/snapshot", remoteMachineId),
      {
        method: "GET",
        headers: buildHeaders(endpoint.token, false),
        cache: "no-store",
        signal: controller.signal,
      },
    );
    if (entry.generation !== reqGen) return;
    const raw = (await response.json().catch(() => null)) as
      | ConnectorsSnapshot
      | ErrorBody
      | null;
    if (entry.generation !== reqGen) return;
    if (!response.ok || !raw || !("connectors" in raw)) {
      const err = raw as ErrorBody | null;
      emit(entry, {
        ...entry.snapshot,
        status: "error",
        errorCode: err?.code ?? `http_${response.status}`,
        errorMessage: err?.message ?? webT("providerSetup.requestFailed", { status: response.status }),
      });
      return;
    }
    emit(entry, {
      status: "ready",
      data: withoutSourceControl(raw),
      busyKey: null,
      errorCode: null,
      errorMessage: null,
    });
  } catch (caught) {
    if (controller.signal.aborted || entry.generation !== reqGen) return;
    emit(entry, {
      ...entry.snapshot,
      status: "error",
      errorCode: "network_error",
      errorMessage: caught instanceof Error ? caught.message : webT("providerSetup.hostUnreachable"),
    });
  }
}

/** One request to this computer's host outside the snapshot. A GET without a payload. */
export async function connectorsRequest<T>(path: string, payload?: Record<string, unknown>): Promise<{ readonly ok: boolean; readonly body: T | null }> {
  const endpoint = resolveEndpoint();
  if (!endpoint) return { ok: false, body: null };
  try {
    const response = await endpoint.fetchFn(buildUrl(endpoint.base, path, null), {
      method: payload ? "POST" : "GET",
      headers: buildHeaders(endpoint.token, payload !== undefined),
      cache: "no-store",
      ...(payload ? { body: JSON.stringify(payload) } : {}),
    });
    return { ok: response.ok, body: (await response.json().catch(() => null)) as T | null };
  } catch {
    return { ok: false, body: null };
  }
}

async function runConnectorPost(
  remoteMachineId: string | null,
  busyKey: string,
  path: string,
  payload: Record<string, unknown>,
): Promise<ConnectorMutationOutcome> {
  const key = connectorsScopeKey(remoteMachineId);
  const entry = getOrCreateEntry(key);
  const endpoint = resolveEndpoint();
  if (!endpoint) {
    return { ok: false, code: "host_offline", message: webT("providerSetup.hostOffline") };
  }
  emit(entry, {
    ...entry.snapshot,
    busyKey,
    errorCode: null,
    errorMessage: null,
  });
  try {
    const response = await endpoint.fetchFn(
      buildUrl(endpoint.base, path, remoteMachineId),
      {
        method: "POST",
        headers: buildHeaders(endpoint.token, true),
        cache: "no-store",
        body: JSON.stringify(payload),
      },
    );
    const raw = (await response.json().catch(() => null)) as ErrorBody | null;
    if (!response.ok) {
      const code = raw?.code ?? raw?.error ?? `http_${response.status}`;
      const message = raw?.message ?? webT("providerSetup.requestFailed", { status: response.status });
      emit(entry, {
        ...entry.snapshot,
        busyKey: null,
        errorCode: code,
        errorMessage: message,
      });
      return { ok: false, code, message };
    }
    await refreshConnectors(remoteMachineId);
    return { ok: true };
  } catch (caught) {
    const message = caught instanceof Error ? caught.message : webT("appError.networkError");
    emit(entry, {
      ...entry.snapshot,
      busyKey: null,
      errorCode: "network_error",
      errorMessage: message,
    });
    return { ok: false, code: "network_error", message };
  }
}

export function installCatalogConnector(
  remoteMachineId: string | null,
  presetId: string,
  machineId?: string,
): Promise<ConnectorMutationOutcome> {
  return runConnectorPost(remoteMachineId, `install:${presetId}`, "/api/connectors/install", {
    presetId,
    ...(machineId ? { machineId } : {}),
  });
}

export function updateConnector(
  remoteMachineId: string | null,
  payload: {
    readonly connectorId: string;
    readonly enabled?: boolean;
    readonly reconsent?: boolean;
    readonly expectedSurfaceHash?: string;
    readonly customInstructions?: string;
    readonly accountAction?:
      | { readonly action: "add_or_rename"; readonly accountId: string; readonly label: string }
      | { readonly action: "set_default"; readonly accountId: string }
      | { readonly action: "remove"; readonly accountId: string };
  },
): Promise<ConnectorMutationOutcome> {
  return runConnectorPost(
    remoteMachineId,
    `update:${payload.connectorId}`,
    "/api/connectors/update",
    payload,
  );
}

export function uninstallConnector(
  remoteMachineId: string | null,
  connectorId: string,
): Promise<ConnectorMutationOutcome> {
  return runConnectorPost(remoteMachineId, `uninstall:${connectorId}`, "/api/connectors/uninstall", {
    connectorId,
  });
}

export function restartConnector(
  remoteMachineId: string | null,
  connectorId: string,
): Promise<ConnectorMutationOutcome> {
  return runConnectorPost(remoteMachineId, `restart:${connectorId}`, "/api/connectors/restart", {
    connectorId,
  });
}

export function revokeStandingGrant(
  remoteMachineId: string | null,
  grantId: string,
): Promise<ConnectorMutationOutcome> {
  return runConnectorPost(
    remoteMachineId,
    `revoke:${grantId}`,
    "/api/connectors/standing-grants/revoke",
    { grantId },
  );
}

export function decideConnectorApproval(
  remoteMachineId: string | null,
  req: ConnectorApprovalDecisionRequest,
): Promise<ConnectorMutationOutcome> {
  return runConnectorPost(
    remoteMachineId,
    `approve:${req.approvalId}`,
    "/api/connectors/approvals/approve",
    {
      approvalId: req.approvalId,
      approvalHash: req.approvalHash,
      approve: req.approve,
      ...(req.scope ? { scope: req.scope } : {}),
    },
  );
}

export function setConnectorToolTier(
  remoteMachineId: string | null,
  req: ConnectorToolTierUpdateRequest,
): Promise<ConnectorMutationOutcome> {
  return runConnectorPost(
    remoteMachineId,
    `tool-tier:${req.connectorId}:${req.toolName}`,
    "/api/connectors/tool-tiers",
    { connectorId: req.connectorId, toolName: req.toolName, tier: req.tier },
  );
}

export function setConnectorDefaultWriteTier(
  remoteMachineId: string | null,
  tier: Extract<ToolApprovalTier, "needs_approval" | "auto_review"> | null,
): Promise<ConnectorMutationOutcome> {
  return runConnectorPost(
    remoteMachineId,
    "default-write-tier",
    "/api/connectors/default-write-tier",
    { tier },
  );
}

export function revokeBotReadOnlyAllow(
  remoteMachineId: string | null,
  record: BotReadOnlyAllowRecord,
): Promise<ConnectorMutationOutcome> {
  return runConnectorPost(
    remoteMachineId,
    `bot-readonly-allow:${record.botId}:${record.connectorId}:${record.accountId}:${record.toolName}`,
    "/api/connectors/bot-readonly-allows/revoke",
    {
      botId: record.botId,
      connectorId: record.connectorId,
      accountId: record.accountId,
      toolName: record.toolName,
    },
  );
}

/**
 * Records on the host that the person agreed (or no longer agrees) to send this Google app's content to the AI with this
 * fingerprint. Only for a host that sends googleAiTransfer: an older one has no such route.
 */
export function saveGoogleAiConsent(connectorId: string, fingerprint: string, consented: boolean): Promise<ConnectorMutationOutcome> {
  return runConnectorPost(null, `google-ai:${connectorId}`, "/api/connectors/google-ai-transfer/consent", { connectorId, fingerprint, consented });
}

/** The person's word that this exact Gemini key is on a paid plan. The host drops it when the key changes. */
export function attestPaidGeminiKey(providerInstanceId: string, fingerprint: string, attested: boolean): Promise<ConnectorMutationOutcome> {
  return runConnectorPost(null, `gemini-key:${providerInstanceId}`, "/api/connectors/google-ai-transfer/paid-gemini-key", { providerInstanceId, fingerprint, attested });
}

export function saveConnectorVaultSecret(
  remoteMachineId: string | null,
  connectorId: string,
  slotName: string,
  value: string,
): Promise<ConnectorMutationOutcome> {
  return runConnectorPost(
    remoteMachineId,
    `vault:${connectorId}`,
    "/api/connectors/vault-secret",
    { connectorId, slotName, value },
  );
}

function isSafeOAuthLaunchUrl(raw: string): boolean {
  try {
    const parsed = new URL(raw);
    return (
      parsed.protocol === "https:" ||
      (parsed.protocol === "http:" &&
        (parsed.hostname === "127.0.0.1" || parsed.hostname === "localhost"))
    );
  } catch {
    return false;
  }
}

export async function startConnectorOAuthLogin(
  remoteMachineId: string | null,
  server: string,
  accountId?: string,
): Promise<ConnectorMutationOutcome> {
  if (remoteMachineId !== null) {
    return {
      ok: false,
      code: "remote_mutation_unsupported",
      message: webT("providerSetup.connectorsReadOnly"),
    };
  }
  const key = connectorsScopeKey(remoteMachineId);
  const entry = getOrCreateEntry(key);
  const endpoint = resolveEndpoint();
  if (!endpoint) {
    return { ok: false, code: "host_offline", message: webT("providerSetup.hostOffline") };
  }
  emit(entry, {
    ...entry.snapshot,
    busyKey: `oauth:${server}`,
    errorCode: null,
    errorMessage: null,
  });
  try {
    const response = await endpoint.fetchFn(`${endpoint.base}/api/mcp/oauth/login`, {
      method: "POST",
      headers: buildHeaders(endpoint.token, true),
      cache: "no-store",
      body: JSON.stringify({
        server,
        ...(accountId ? { accountId } : {}),
      }),
    });
    const raw = (await response.json().catch(() => null)) as
      | ({ readonly authorizationUrl?: string } & ErrorBody)
      | null;
    if (!response.ok || !raw?.authorizationUrl || !isSafeOAuthLaunchUrl(raw.authorizationUrl)) {
      const code = raw?.code ?? raw?.error ?? `http_${response.status}`;
      const message = raw?.message ?? webT("providerSetup.oauthFailed", { status: response.status });
      emit(entry, {
        ...entry.snapshot,
        busyKey: null,
        errorCode: code,
        errorMessage: message,
      });
      return { ok: false, code, message };
    }
    if (hasDesktopOpener()) {
      await openInDesktopBrowser(raw.authorizationUrl);
    } else if (typeof window !== "undefined") {
      window.open(raw.authorizationUrl, "_blank", "noopener,noreferrer");
    }
    await refreshConnectors(remoteMachineId);
    return { ok: true };
  } catch (caught) {
    const message = caught instanceof Error ? caught.message : webT("appError.networkError");
    emit(entry, {
      ...entry.snapshot,
      busyKey: null,
      errorCode: "network_error",
      errorMessage: message,
    });
    return { ok: false, code: "network_error", message };
  }
}

export async function revokeConnectorOAuth(
  remoteMachineId: string | null,
  server: string,
): Promise<ConnectorMutationOutcome> {
  if (remoteMachineId !== null) {
    return {
      ok: false,
      code: "remote_mutation_unsupported",
      message: webT("providerSetup.connectorsReadOnly"),
    };
  }
  return runConnectorPost(remoteMachineId, `oauth-revoke:${server}`, "/api/mcp/oauth/revoke", {
    server,
  });
}

const noopSubscribe = () => () => undefined;
const noopSnapshot = () => INITIAL_SNAPSHOT;

function getStableSubscribe(
  key: string,
  remoteMachineId: string | null,
): (listener: () => void) => () => void {
  let fn = subscribeCache.get(key);
  if (!fn) {
    const subscribe = (listener: () => void) => {
      subscribeCache.set(key, subscribe);
      const entry = getOrCreateEntry(key);
      entry.listeners.add(listener);
      if (entry.snapshot.status === "idle") {
        void refreshConnectors(remoteMachineId);
      }
      const unsubEndpoint = subscribeDesktopHostEndpoint(() => {
        if (entry.listeners.size > 0 && resolveEndpoint() !== null) {
          void refreshConnectors(remoteMachineId);
        }
      });
      return () => {
        unsubEndpoint();
        entry.listeners.delete(listener);
        if (entry.listeners.size === 0) {
          entry.controller?.abort();
          entry.controller = null;
          entries.delete(key);
          if (subscribeCache.get(key) === subscribe) {
            subscribeCache.delete(key);
          }
        }
      };
    };
    fn = subscribe;
    subscribeCache.set(key, fn);
  }
  return fn;
}

function getStableSnapshot(key: string): () => ConnectorsScopeSnapshot {
  let fn = snapshotCache.get(key);
  if (!fn) {
    fn = () => entries.get(key)?.snapshot ?? INITIAL_SNAPSHOT;
    snapshotCache.set(key, fn);
  }
  return fn;
}

export function useConnectorsSnapshot(
  remoteMachineId: string | null,
  enabled: boolean,
): ConnectorsScopeSnapshot {
  const key = connectorsScopeKey(remoteMachineId);
  const subscribe = enabled ? getStableSubscribe(key, remoteMachineId) : noopSubscribe;
  const getSnapshot = enabled ? getStableSnapshot(key) : noopSnapshot;
  return useSyncExternalStore(subscribe, getSnapshot, noopSnapshot);
}

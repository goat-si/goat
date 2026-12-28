// External store for Settings > Providers > Aside diagnostics, read-only CLI discovery, and
// Remote Control folder grants (`/api/providers/aside/*`).
// Zero useEffect hooks: subscribe-driven fetch with AbortController cleanup and scope isolation.
import { useSyncExternalStore } from "react";
import { subscribeDesktopHostEndpoint } from "../host/desktopHostEndpoint.ts";
import { hostAuthToken, hostHttpBase } from "../host/hostHttpBase.ts";
import { hostedHttp } from "../hosted/hostedHttp.ts";
import { webT } from "../i18n/index.ts";

export interface AsideConfigDiagnostics {
  readonly apiUrl: string;
  readonly customApiUrl: boolean;
  readonly hasApiToken: boolean;
  readonly account?: string;
  readonly accountSelectorActive: boolean;
  readonly profile?: string;
  readonly host?: string;
  readonly onThisMachine: boolean;
  readonly preferredTransport: "remote_control" | "cli_fallback" | (string & {});
}

export interface AsideDiscoveredAccount {
  readonly selector: string;
  readonly label: string;
  readonly active: boolean;
  readonly subscriptionPlan?: string;
  readonly hasSession: boolean;
  readonly profileIds?: readonly string[];
}

export interface AsideDiscoveredHost {
  readonly id: string;
  readonly label: string;
  readonly online: boolean;
  readonly remoteControlEnabled: boolean;
  readonly isDefault: boolean;
  readonly isLocal: boolean;
}

export interface AsideDiscoveredProfile {
  readonly profileId: string;
  readonly label: string;
  readonly connected: boolean;
}

export interface AsideFolderGrant {
  readonly path: string;
  readonly grantId?: string;
  readonly label?: string;
  readonly scope?: string;
  readonly grantedAt?: string;
}

export interface AsideDiscoveryError {
  readonly scope: string;
  readonly kind: string;
  readonly message: string;
}

export interface AsideDiagnosticsReport {
  readonly config: AsideConfigDiagnostics;
  readonly accounts: readonly AsideDiscoveredAccount[];
  readonly hosts: readonly AsideDiscoveredHost[];
  readonly profiles: readonly AsideDiscoveredProfile[];
  readonly folderGrants: readonly AsideFolderGrant[];
  readonly remoteHostId?: string;
  readonly grantsAvailable: boolean;
  readonly grantsError?: string;
  readonly discoveryErrors?: readonly AsideDiscoveryError[];
}

export interface AsideDiagnosticsSnapshot {
  readonly status: "idle" | "loading" | "ready" | "error";
  readonly data: AsideDiagnosticsReport | null;
  readonly revokingPath: string | null;
  readonly errorMessage: string | null;
  readonly revokeError: string | null;
}

const INITIAL_SNAPSHOT: AsideDiagnosticsSnapshot = {
  status: "idle",
  data: null,
  revokingPath: null,
  errorMessage: null,
  revokeError: null,
};

interface ScopeEntry {
  snapshot: AsideDiagnosticsSnapshot;
  listeners: Set<() => void>;
  controller: AbortController | null;
  generation: number;
}

const entries = new Map<string, ScopeEntry>();
const demoRevokedPaths = new Map<string, Set<string>>();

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

function emit(entry: ScopeEntry, next: AsideDiagnosticsSnapshot) {
  entry.snapshot = next;
  for (const listener of [...entry.listeners]) {
    listener();
  }
}

interface ResolvedEndpoint {
  readonly base: string;
  readonly fetchFn: typeof fetch;
  readonly token: string | null;
}

function resolveEndpoint(): ResolvedEndpoint | null {
  const hosted = hostedHttp();
  if (hosted) {
    return { base: hosted.base.replace(/\/$/, ""), fetchFn: hosted.fetch, token: null };
  }
  const base = hostHttpBase();
  if (!base) return null;
  return { base: base.replace(/\/$/, ""), fetchFn: fetch.bind(globalThis), token: hostAuthToken() };
}

function isDemoAsideScene(): boolean {
  if (typeof window === "undefined") return false;
  const params = new URLSearchParams(window.location.search);
  return params.get("fake") === "aside-picker";
}

function demoDiagnosticsFor(instanceId: string): AsideDiagnosticsReport {
  const revoked = demoRevokedPaths.get(instanceId) ?? new Set<string>();
  const allGrants: readonly AsideFolderGrant[] = [
    { path: "~/Developer/goat2", grantId: "grant-goat2", scope: "read-write" },
    { path: "~/Documents/design-specs", grantId: "grant-specs", scope: "read-only" },
  ];
  return {
    config: {
      apiUrl: "https://api.aside.com",
      customApiUrl: false,
      hasApiToken: true,
      account: "u0",
      accountSelectorActive: false,
      profile: "default",
      host: "mac-studio",
      onThisMachine: false,
      preferredTransport: "remote_control",
    },
    accounts: [
      { selector: "u0", label: "Work Space", active: true, subscriptionPlan: "Pro", hasSession: true, profileIds: ["default", "qa"] },
      { selector: "u1", label: "Personal", active: false, subscriptionPlan: "Free", hasSession: false, profileIds: ["default"] },
    ],
    hosts: [
      { id: "mac-studio", label: "Mac Studio", online: true, remoteControlEnabled: true, isDefault: true, isLocal: false },
      { id: "local", label: "This Mac", online: true, remoteControlEnabled: true, isDefault: false, isLocal: true },
    ],
    profiles: [
      { profileId: "default", label: "Default", connected: true },
      { profileId: "qa", label: "QA Browser", connected: false },
    ],
    folderGrants: allGrants.filter((g) => !revoked.has(g.path)),
    remoteHostId: "mac-studio",
    grantsAvailable: true,
  };
}

function buildDiagnosticsUrl(base: string, instanceId: string, remoteMachineId: string | null): string {
  const params = new URLSearchParams({ instanceId });
  if (remoteMachineId) params.set("machine", remoteMachineId);
  return `${base}/api/providers/aside/diagnostics?${params.toString()}`;
}

function buildRevokeUrl(base: string, remoteMachineId: string | null): string {
  if (!remoteMachineId) return `${base}/api/providers/aside/folder-grants/revoke`;
  return `${base}/api/providers/aside/folder-grants/revoke?machine=${encodeURIComponent(remoteMachineId)}`;
}

function buildAuthHeaders(token: string | null, jsonBody: boolean): Record<string, string> {
  const headers: Record<string, string> = {};
  if (token) headers.Authorization = `Bearer ${token}`;
  if (jsonBody) headers["Content-Type"] = "application/json";
  return headers;
}

async function readErrorMessage(res: Response, fallback: string): Promise<string> {
  try {
    const body = (await res.json()) as { error?: { message?: unknown }; message?: unknown };
    if (typeof body?.error?.message === "string" && body.error.message.trim()) {
      return body.error.message.trim();
    }
    if (typeof body?.message === "string" && body.message.trim()) {
      return body.message.trim();
    }
  } catch {
    // Non-JSON error body; keep fallback.
  }
  return fallback;
}

function asideDiagnosticsKey(
  instanceId: string,
  remoteMachineId: string | null,
  configSignature: string,
): string {
  return `${instanceId}::${remoteMachineId ?? "local"}::${configSignature}`;
}

export async function refreshAsideDiagnostics(
  key: string,
  instanceId: string,
  remoteMachineId: string | null,
): Promise<void> {
  const entry = getOrCreateEntry(key);
  entry.controller?.abort();

  if (isDemoAsideScene()) {
    emit(entry, {
      status: "ready",
      data: demoDiagnosticsFor(instanceId),
      revokingPath: null,
      errorMessage: null,
      revokeError: null,
    });
    return;
  }

  const endpoint = resolveEndpoint();
  if (!endpoint) {
    emit(entry, {
      ...entry.snapshot,
      status: "error",
      errorMessage: webT("providers.aside.diagnostics.unavailable"),
      revokeError: null,
    });
    return;
  }

  const controller = new AbortController();
  entry.controller = controller;
  const reqGen = ++entry.generation;
  emit(entry, {
    ...entry.snapshot,
    status: "loading",
    errorMessage: null,
    revokeError: null,
  });

  try {
    const res = await endpoint.fetchFn(
      buildDiagnosticsUrl(endpoint.base, instanceId, remoteMachineId),
      {
        method: "GET",
        headers: buildAuthHeaders(endpoint.token, false),
        signal: controller.signal,
      },
    );
    if (entry.generation !== reqGen) return;
    if (!res.ok) {
      const msg = await readErrorMessage(res, webT("providers.aside.diagnostics.unavailable"));
      if (entry.generation !== reqGen) return;
      emit(entry, {
        ...entry.snapshot,
        status: "error",
        errorMessage: msg,
      });
      return;
    }
    const payload = (await res.json()) as { diagnostics?: AsideDiagnosticsReport };
    if (entry.generation !== reqGen) return;
    emit(entry, {
      status: "ready",
      data: payload.diagnostics ?? null,
      revokingPath: null,
      errorMessage: null,
      revokeError: null,
    });
  } catch (err) {
    if (controller.signal.aborted || entry.generation !== reqGen) return;
    emit(entry, {
      ...entry.snapshot,
      status: "error",
      errorMessage: err instanceof Error && err.message ? err.message : webT("providers.aside.diagnostics.unavailable"),
    });
  }
}

export async function revokeAsideFolderGrant(
  key: string,
  instanceId: string,
  remoteMachineId: string | null,
  grant: AsideFolderGrant,
  hostId?: string,
): Promise<boolean> {
  const entry = getOrCreateEntry(key);
  if (isDemoAsideScene()) {
    let set = demoRevokedPaths.get(instanceId);
    if (!set) {
      set = new Set<string>();
      demoRevokedPaths.set(instanceId, set);
    }
    set.add(grant.path);
    emit(entry, {
      status: "ready",
      data: demoDiagnosticsFor(instanceId),
      revokingPath: null,
      errorMessage: null,
      revokeError: null,
    });
    return true;
  }

  const endpoint = resolveEndpoint();
  if (!endpoint) {
    emit(entry, {
      ...entry.snapshot,
      revokingPath: null,
      revokeError: webT("providers.aside.diagnostics.unavailable"),
    });
    return false;
  }

  emit(entry, {
    ...entry.snapshot,
    revokingPath: grant.path,
    revokeError: null,
  });

  try {
    const res = await endpoint.fetchFn(buildRevokeUrl(endpoint.base, remoteMachineId), {
      method: "POST",
      headers: buildAuthHeaders(endpoint.token, true),
      body: JSON.stringify({
        instanceId,
        path: grant.path,
        ...(grant.grantId ? { grantId: grant.grantId } : {}),
        ...(hostId ? { hostId } : {}),
      }),
    });
    if (!res.ok) {
      const msg = await readErrorMessage(res, webT("providers.aside.folderGrants.revokeFailed"));
      emit(entry, {
        ...entry.snapshot,
        revokingPath: null,
        revokeError: msg,
      });
      return false;
    }
    await refreshAsideDiagnostics(key, instanceId, remoteMachineId);
    return true;
  } catch (err) {
    emit(entry, {
      ...entry.snapshot,
      revokingPath: null,
      revokeError: err instanceof Error && err.message ? err.message : webT("providers.aside.folderGrants.revokeFailed"),
    });
    return false;
  }
}

export function useAsideDiagnostics(
  instanceId: string,
  remoteMachineId: string | null,
  configSignature: string,
  enabled: boolean,
): { readonly key: string; readonly snapshot: AsideDiagnosticsSnapshot } {
  const key = asideDiagnosticsKey(instanceId, remoteMachineId, configSignature);
  const snapshot = useSyncExternalStore(
    (onStoreChange) => {
      if (!enabled) return () => {};
      const entry = getOrCreateEntry(key);
      entry.listeners.add(onStoreChange);
      if (entry.snapshot.status === "idle") {
        void refreshAsideDiagnostics(key, instanceId, remoteMachineId);
      }
      const stopDesktop = subscribeDesktopHostEndpoint(() => {
        void refreshAsideDiagnostics(key, instanceId, remoteMachineId);
      });
      return () => {
        entry.listeners.delete(onStoreChange);
        stopDesktop();
        if (entry.listeners.size === 0) {
          entry.controller?.abort();
          entry.controller = null;
        }
      };
    },
    () => (enabled ? getOrCreateEntry(key).snapshot : INITIAL_SNAPSHOT),
    () => INITIAL_SNAPSHOT,
  );
  return { key, snapshot };
}

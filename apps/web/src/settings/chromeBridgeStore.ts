// External store for Settings -> Browser -> Chrome Extension Bridge (`/api/browser/chrome-bridge/*`).
// Zero useEffect hooks: initial status fetch runs from the useSyncExternalStore subscribe callback
// and cancels stale requests automatically when the selected machine scope changes.
import { useSyncExternalStore } from "react";
import { subscribeDesktopHostEndpoint } from "../host/desktopHostEndpoint.ts";
import { hostAuthToken, hostHttpBase } from "../host/hostHttpBase.ts";
import { hostedHttp } from "../hosted/hostedHttp.ts";
import "../i18n/groups/providerSetup.ts";
import { webT } from "../i18n/index.ts";

export interface ChromeBridgeBrowserItem {
  readonly browserId: string;
  readonly displayName: string;
  readonly detected: boolean;
  readonly installed: boolean;
  readonly wrapperMatches: boolean;
  readonly ownedByOtherInstall: boolean;
  readonly needsRepair: boolean;
  readonly manifestPath: string;
  readonly extensionIds: readonly string[];
}

export interface ChromeBridgeProfileItem {
  readonly profileKey: string;
  readonly profileLabel: string;
  readonly browserFamily: string;
  readonly chromeVersion: string;
  readonly extensionId: string;
  readonly extensionVersion: string;
  readonly attachedTabCount: number;
}

export interface ChromeBridgeDoctorCheckItem {
  readonly id: string;
  readonly status: "ok" | "warn" | "error" | (string & {});
}

export interface ChromeBridgeStatusPayload {
  readonly channel: "stable" | "dev" | (string & {});
  readonly hostName: string;
  readonly os: "macos" | "linux" | "windows" | (string & {});
  readonly brokerState: "running" | "disabled" | "unavailable" | (string & {});
  readonly wrapperExists: boolean;
  readonly wrapperPath: string;
  readonly defaultExtensionId: string | null;
  readonly allowedExtensionIds: readonly string[];
  readonly connectedProfiles: readonly ChromeBridgeProfileItem[];
  readonly browsers: readonly ChromeBridgeBrowserItem[];
  readonly doctorChecks: readonly ChromeBridgeDoctorCheckItem[];
}

export type ChromeBridgeFetchState = "idle" | "loading" | "ready" | "error";

export interface ChromeBridgeScopeSnapshot {
  readonly status: ChromeBridgeFetchState;
  readonly data: ChromeBridgeStatusPayload | null;
  readonly busyAction: "install" | "uninstall" | null;
  readonly errorCode: string | null;
  readonly errorMessage: string | null;
  readonly conflictBrowsers: readonly string[] | null;
}

export interface InstallChromeBridgeInput {
  readonly extensionId?: string;
  readonly browsers?: readonly string[];
  readonly allBrowsers?: boolean;
  readonly takeOver?: boolean;
}

const INITIAL_SNAPSHOT: ChromeBridgeScopeSnapshot = {
  status: "idle",
  data: null,
  busyAction: null,
  errorCode: null,
  errorMessage: null,
  conflictBrowsers: null,
};

interface ScopeEntry {
  snapshot: ChromeBridgeScopeSnapshot;
  listeners: Set<() => void>;
  controller: AbortController | null;
  generation: number;
}

const entries = new Map<string, ScopeEntry>();

export function chromeBridgeScopeKey(
  remoteMachineId: string | null,
  scopeGeneration: number,
): string {
  return `${remoteMachineId ?? "local"}@${scopeGeneration}`;
}

export function isValidChromeExtensionId(raw: string): boolean {
  return /^[a-p]{32}$/.test(raw.trim());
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

function emit(entry: ScopeEntry, next: ChromeBridgeScopeSnapshot) {
  entry.snapshot = next;
  for (const listener of entry.listeners) {
    listener();
  }
}

interface ResolvedBridgeEndpoint {
  readonly base: string;
  readonly fetchFn: typeof fetch;
  readonly token: string | null;
}

function resolveBridgeEndpoint(): ResolvedBridgeEndpoint | null {
  const hosted = hostedHttp();
  if (hosted) {
    return { base: hosted.base.replace(/\/$/, ""), fetchFn: hosted.fetch, token: null };
  }
  const base = hostHttpBase();
  if (!base) return null;
  return { base: base.replace(/\/$/, ""), fetchFn: fetch.bind(globalThis), token: hostAuthToken() };
}

function buildBridgeUrl(
  base: string,
  path: "/api/browser/chrome-bridge/status" | "/api/browser/chrome-bridge/install" | "/api/browser/chrome-bridge/uninstall",
  remoteMachineId: string | null,
): string {
  const query = remoteMachineId ? `?machine=${encodeURIComponent(remoteMachineId)}` : "";
  return `${base}${path}${query}`;
}

function buildAuthHeaders(token: string | null, withJsonBody: boolean): Record<string, string> {
  const headers: Record<string, string> = {};
  if (token) {
    headers.Authorization = `Bearer ${token}`;
  }
  if (withJsonBody) {
    headers["Content-Type"] = "application/json";
  }
  return headers;
}

interface ErrorEnvelope {
  readonly error?: {
    readonly code?: string;
    readonly message?: string;
    readonly browsers?: readonly string[];
  };
}

export async function refreshChromeBridge(
  key: string,
  remoteMachineId: string | null,
): Promise<void> {
  const entry = getOrCreateEntry(key);
  entry.controller?.abort();
  const controller = new AbortController();
  entry.controller = controller;
  const reqGen = ++entry.generation;

  const endpoint = resolveBridgeEndpoint();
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
      buildBridgeUrl(endpoint.base, "/api/browser/chrome-bridge/status", remoteMachineId),
      {
        method: "GET",
        headers: buildAuthHeaders(endpoint.token, false),
        cache: "no-store",
        signal: controller.signal,
      },
    );
    if (entry.generation !== reqGen) return;
    const raw = (await response.json().catch(() => null)) as
      | ChromeBridgeStatusPayload
      | ErrorEnvelope
      | null;
    if (entry.generation !== reqGen) return;
    if (!response.ok || !raw || !("browsers" in raw)) {
      const err = (raw as ErrorEnvelope | null)?.error;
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
      data: raw,
      busyAction: null,
      errorCode: null,
      errorMessage: null,
      conflictBrowsers: null,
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

export async function installChromeBridge(
  key: string,
  remoteMachineId: string | null,
  input: InstallChromeBridgeInput = {},
): Promise<{ readonly ok: boolean; readonly code?: string }> {
  const entry = getOrCreateEntry(key);
  if (entry.snapshot.busyAction !== null) return { ok: false, code: "busy" };
  const endpoint = resolveBridgeEndpoint();
  if (!endpoint) {
    return { ok: false, code: "host_offline" };
  }
  const reqGen = ++entry.generation;

  emit(entry, {
    ...entry.snapshot,
    busyAction: "install",
    errorCode: null,
    errorMessage: null,
    conflictBrowsers: null,
  });

  try {
    const response = await endpoint.fetchFn(
      buildBridgeUrl(endpoint.base, "/api/browser/chrome-bridge/install", remoteMachineId),
      {
        method: "POST",
        headers: buildAuthHeaders(endpoint.token, true),
        cache: "no-store",
        body: JSON.stringify({
          extensionId: input.extensionId?.trim() || undefined,
          browsers: input.browsers && input.browsers.length > 0 ? input.browsers : undefined,
          allBrowsers: input.allBrowsers ?? false,
          takeOver: input.takeOver ?? false,
        }),
      },
    );
    if (entry.generation !== reqGen) return { ok: false, code: "stale" };
    const raw = (await response.json().catch(() => null)) as
      | ChromeBridgeStatusPayload
      | ErrorEnvelope
      | null;
    if (entry.generation !== reqGen) return { ok: false, code: "stale" };

    if (response.status === 409) {
      const err = (raw as ErrorEnvelope | null)?.error;
      emit(entry, {
        ...entry.snapshot,
        busyAction: null,
        errorCode: err?.code ?? "owned_by_other_install",
        errorMessage: err?.message ?? null,
        conflictBrowsers: Array.isArray(err?.browsers) ? err.browsers : [],
      });
      return { ok: false, code: err?.code ?? "owned_by_other_install" };
    }
    if (!response.ok || !raw || !("browsers" in raw)) {
      const err = (raw as ErrorEnvelope | null)?.error;
      const code = err?.code ?? `http_${response.status}`;
      emit(entry, {
        ...entry.snapshot,
        busyAction: null,
        errorCode: code,
        errorMessage: err?.message ?? webT("providerSetup.bridgeInstallFailed", { status: response.status }),
        conflictBrowsers: null,
      });
      return { ok: false, code };
    }
    emit(entry, {
      status: "ready",
      data: raw,
      busyAction: null,
      errorCode: null,
      errorMessage: null,
      conflictBrowsers: null,
    });
    return { ok: true };
  } catch (caught) {
    if (entry.generation !== reqGen) return { ok: false, code: "stale" };
    emit(entry, {
      ...entry.snapshot,
      busyAction: null,
      errorCode: "network_error",
      errorMessage: caught instanceof Error ? caught.message : webT("providerSetup.hostUnreachable"),
      conflictBrowsers: null,
    });
    return { ok: false, code: "network_error" };
  }
}

export async function uninstallChromeBridge(
  key: string,
  remoteMachineId: string | null,
): Promise<{ readonly ok: boolean; readonly code?: string }> {
  const entry = getOrCreateEntry(key);
  if (entry.snapshot.busyAction !== null) return { ok: false, code: "busy" };
  const endpoint = resolveBridgeEndpoint();
  if (!endpoint) {
    return { ok: false, code: "host_offline" };
  }
  const reqGen = ++entry.generation;

  emit(entry, {
    ...entry.snapshot,
    busyAction: "uninstall",
    errorCode: null,
    errorMessage: null,
    conflictBrowsers: null,
  });

  try {
    const response = await endpoint.fetchFn(
      buildBridgeUrl(endpoint.base, "/api/browser/chrome-bridge/uninstall", remoteMachineId),
      {
        method: "POST",
        headers: buildAuthHeaders(endpoint.token, true),
        cache: "no-store",
        body: "{}",
      },
    );
    if (entry.generation !== reqGen) return { ok: false, code: "stale" };
    const raw = (await response.json().catch(() => null)) as
      | ChromeBridgeStatusPayload
      | ErrorEnvelope
      | null;
    if (entry.generation !== reqGen) return { ok: false, code: "stale" };

    if (!response.ok || !raw || !("browsers" in raw)) {
      const err = (raw as ErrorEnvelope | null)?.error;
      const code = err?.code ?? `http_${response.status}`;
      emit(entry, {
        ...entry.snapshot,
        busyAction: null,
        errorCode: code,
        errorMessage: err?.message ?? webT("providerSetup.bridgeUninstallFailed", { status: response.status }),
      });
      return { ok: false, code };
    }
    emit(entry, {
      status: "ready",
      data: raw,
      busyAction: null,
      errorCode: null,
      errorMessage: null,
      conflictBrowsers: null,
    });
    return { ok: true };
  } catch (caught) {
    if (entry.generation !== reqGen) return { ok: false, code: "stale" };
    emit(entry, {
      ...entry.snapshot,
      busyAction: null,
      errorCode: "network_error",
      errorMessage: caught instanceof Error ? caught.message : webT("providerSetup.hostUnreachable"),
    });
    return { ok: false, code: "network_error" };
  }
}

export function clearChromeBridgeConflict(key: string): void {
  const entry = entries.get(key);
  if (!entry) return;
  emit(entry, {
    ...entry.snapshot,
    conflictBrowsers: null,
    errorCode: entry.snapshot.errorCode === "owned_by_other_install" ? null : entry.snapshot.errorCode,
    errorMessage: entry.snapshot.errorCode === "owned_by_other_install" ? null : entry.snapshot.errorMessage,
  });
}

const noopSubscribe = () => () => undefined;
const noopSnapshot = () => INITIAL_SNAPSHOT;
const subscribeCache = new Map<string, (listener: () => void) => () => void>();
const snapshotCache = new Map<string, () => ChromeBridgeScopeSnapshot>();

function getStableSubscribe(
  key: string,
  remoteMachineId: string | null,
): (listener: () => void) => () => void {
  let fn = subscribeCache.get(key);
  if (!fn) {
    if (subscribeCache.size >= 64) {
      for (const cachedKey of subscribeCache.keys()) {
        if (!entries.has(cachedKey)) subscribeCache.delete(cachedKey);
      }
    }
    const subscribe = (listener: () => void) => {
      // Re-pin so React <StrictMode> mount -> cleanup -> remount keeps the exact same subscribe ref.
      subscribeCache.set(key, subscribe);
      const entry = getOrCreateEntry(key);
      entry.listeners.add(listener);
      if (entry.snapshot.status === "idle") {
        void refreshChromeBridge(key, remoteMachineId);
      }
      const unsubEndpoint = subscribeDesktopHostEndpoint(() => {
        if (entry.listeners.size > 0 && resolveBridgeEndpoint() !== null) {
          void refreshChromeBridge(key, remoteMachineId);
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

function getStableSnapshot(key: string): () => ChromeBridgeScopeSnapshot {
  let fn = snapshotCache.get(key);
  if (!fn) {
    if (snapshotCache.size >= 64) {
      for (const cachedKey of snapshotCache.keys()) {
        if (!entries.has(cachedKey)) snapshotCache.delete(cachedKey);
      }
    }
    fn = () => entries.get(key)?.snapshot ?? INITIAL_SNAPSHOT;
    snapshotCache.set(key, fn);
  }
  return fn;
}

export function useChromeBridgeStatus(
  remoteMachineId: string | null,
  scopeGeneration: number,
  enabled: boolean,
): ChromeBridgeScopeSnapshot {
  const key = chromeBridgeScopeKey(remoteMachineId, scopeGeneration);
  const subscribe = enabled ? getStableSubscribe(key, remoteMachineId) : noopSubscribe;
  const getSnapshot = enabled ? getStableSnapshot(key) : noopSnapshot;
  return useSyncExternalStore(subscribe, getSnapshot, noopSnapshot);
}

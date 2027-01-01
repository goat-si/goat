// Read bridge status on subscription and cancel stale requests when the selected machine changes.
import { useSyncExternalStore } from "react";
import { subscribeDesktopHostEndpoint } from "../host/desktopHostEndpoint.ts";
import { hostAuthToken, hostHttpBase } from "../host/hostHttpBase.ts";
import { hostedHttp } from "../hosted/hostedHttp.ts";
import "../i18n/groups/providerSetup.ts";
import { webT } from "../i18n/index.ts";
import { createScopedStore } from "../lib/scopedStore.ts";
import { visibleInterval } from "../lib/visibleInterval.ts";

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
  /** Absent when the extension, or an older host, does not say. */
  readonly fileSchemeAccess?: boolean;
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
  /** Null for a development build of the extension, absent on an older host. */
  readonly chromeWebStoreUrl?: string | null;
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

const store = createScopedStore<ChromeBridgeScopeSnapshot>({
  initialSnapshot: INITIAL_SNAPSHOT,
});
const { entries, emit, getOrCreateEntry, noopSnapshot, noopSubscribe } = store;

export function chromeBridgeScopeKey(
  remoteMachineId: string | null,
  scopeGeneration: number,
): string {
  return `${remoteMachineId ?? "local"}@${scopeGeneration}`;
}

export function isValidChromeExtensionId(raw: string): boolean {
  return /^[a-p]{32}$/.test(raw.trim());
}

interface ResolvedBridgeEndpoint {
  readonly base: string;
  readonly fetchFn: typeof fetch;
  readonly token: string | null;
}

export function resolveBridgeEndpoint(): ResolvedBridgeEndpoint | null {
  const hosted = hostedHttp();
  if (hosted) {
    return { base: hosted.base.replace(/\/$/, ""), fetchFn: hosted.fetch, token: null };
  }
  const base = hostHttpBase();
  if (!base) return null;
  return { base: base.replace(/\/$/, ""), fetchFn: fetch.bind(globalThis), token: hostAuthToken() };
}

export function buildBridgeUrl(
  base: string,
  path: `/api/browser/chrome-bridge/${"status" | "install" | "uninstall" | "ws" | "download-extension" | "extension.zip"}`,
  remoteMachineId: string | null,
): string {
  const query = remoteMachineId ? `?machine=${encodeURIComponent(remoteMachineId)}` : "";
  return `${base}${path}${query}`;
}

export function buildAuthHeaders(token: string | null, withJsonBody: boolean): Record<string, string> {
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
  /** A reading nobody asked for: what the card shows, an error included, stays until the answer is there. */
  background = false,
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

  if (!background) {
    emit(entry, {
      ...entry.snapshot,
      status: entry.snapshot.data ? "ready" : "loading",
      errorCode: null,
      errorMessage: null,
    });
  }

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

const LIVE_REFRESH_MS = 5_000;

/** Reads the status again while the card is on screen, but never over an action, its error or an open question. */
function startLiveRefresh(key: string, remoteMachineId: string | null): () => void {
  let reading = false;
  return visibleInterval(() => {
    const { status, data, busyAction, conflictBrowsers, errorCode } = getOrCreateEntry(key).snapshot;
    const answered = data !== null && busyAction === null && conflictBrowsers === null && (status === "error" || errorCode === null);
    if (reading || !answered) return;
    reading = true;
    void refreshChromeBridge(key, remoteMachineId, true).finally(() => {
      reading = false;
    });
  }, LIVE_REFRESH_MS);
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

export function useChromeBridgeStatus(
  remoteMachineId: string | null,
  scopeGeneration: number,
  enabled: boolean,
): ChromeBridgeScopeSnapshot {
  const key = chromeBridgeScopeKey(remoteMachineId, scopeGeneration);
  const subscribe = enabled
    ? store.getStableSubscribe(key, undefined, (entry) => {
        if (entry.snapshot.status === "idle") {
          void refreshChromeBridge(key, remoteMachineId);
        }
        // One for all the cards that show this machine, as each reading ends the one before it.
        const stopLiveRefresh = entry.listeners.size > 1 ? () => {} : startLiveRefresh(key, remoteMachineId);
        const unsubscribe = subscribeDesktopHostEndpoint(() => {
          if (entry.listeners.size > 0 && resolveBridgeEndpoint() !== null) {
            void refreshChromeBridge(key, remoteMachineId);
          }
        });
        return () => {
          stopLiveRefresh();
          unsubscribe();
        };
      })
    : noopSubscribe;
  const getSnapshot = enabled ? store.getStableSnapshot(key) : noopSnapshot;
  return useSyncExternalStore(subscribe, getSnapshot, noopSnapshot);
}

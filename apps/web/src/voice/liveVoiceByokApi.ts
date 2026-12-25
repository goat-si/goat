// External store and authenticated HTTP client for Live Voice BYOK providers:
// ElevenLabs, OpenAI, Gemini, and Grok (xAI).
// API keys are sent write-only to the host encrypted vault and never stored in browser state.
import { useSyncExternalStore } from "react";
import type {
  LiveVoiceByokConfigSnapshot,
  LiveVoiceByokProvider,
  LiveVoiceSettings,
  LiveVoiceVoiceOption,
} from "@goat2/contracts-rs";
import { subscribeDesktopHostEndpoint } from "../host/desktopHostEndpoint.ts";
import { hostAuthToken, hostHttpBase } from "../host/hostHttpBase.ts";
import { refreshLiveVoiceCapabilities } from "./liveVoiceCapabilities.ts";
import "../i18n/groups/composerView.ts";
import { webT } from "../i18n/index.ts";

export type LiveVoiceByokStoreState =
  | { readonly phase: "idle" }
  | { readonly phase: "loading"; readonly previous: LiveVoiceByokConfigSnapshot | null }
  | { readonly phase: "offline" }
  | { readonly phase: "loaded"; readonly config: LiveVoiceByokConfigSnapshot }
  | { readonly phase: "error"; readonly message: string; readonly previous: LiveVoiceByokConfigSnapshot | null };

let snapshot: LiveVoiceByokStoreState = { phase: "idle" };
let inFlight: Promise<void> | null = null;
const listeners = new Set<() => void>();
let stopEndpointWatch: (() => void) | null = null;

function notify(): void {
  for (const listener of listeners) listener();
}

function authHeaders(withJson = false): Record<string, string> {
  const headers: Record<string, string> = { Accept: "application/json" };
  if (withJson) headers["Content-Type"] = "application/json";
  const token = hostAuthToken();
  if (token) headers["Authorization"] = `Bearer ${token}`;
  return headers;
}

function isConfigSnapshot(value: unknown): value is LiveVoiceByokConfigSnapshot {
  if (typeof value !== "object" || value === null || Array.isArray(value)) return false;
  const r = value as Record<string, unknown>;
  return (
    r["consumerOauthProxyingAllowed"] === false &&
    Array.isArray(r["providers"]) &&
    typeof r["settings"] === "object" &&
    r["settings"] !== null
  );
}

async function readErrorMessage(response: Response, fallback: string): Promise<string> {
  try {
    const body = (await response.json()) as { message?: unknown };
    if (typeof body.message === "string" && body.message.trim().length > 0) {
      return body.message.trim();
    }
  } catch {
    // Ignore unreadable error bodies.
  }
  return fallback;
}

export async function fetchLiveVoiceByokConfig(
  fetchImpl: typeof fetch = fetch,
): Promise<{ readonly kind: "offline" } | { readonly kind: "ok"; readonly config: LiveVoiceByokConfigSnapshot }> {
  const base = hostHttpBase();
  if (!base) return { kind: "offline" };
  const response = await fetchImpl(`${base}/api/speech/live/providers`, {
    method: "GET",
    headers: authHeaders(false),
  });
  if (!response.ok) {
    throw new Error(await readErrorMessage(response, `Request failed (${response.status})`));
  }
  const json: unknown = await response.json();
  if (!isConfigSnapshot(json)) {
    throw new Error("Invalid Live Voice provider configuration payload");
  }
  return { kind: "ok", config: json };
}

export function refreshLiveVoiceByokConfig(fetchImpl: typeof fetch = fetch): Promise<void> {
  if (inFlight !== null) return inFlight;
  const previous =
    snapshot.phase === "loaded"
      ? snapshot.config
      : snapshot.phase === "loading" || snapshot.phase === "error"
        ? snapshot.previous
        : null;
  snapshot = { phase: "loading", previous };
  notify();

  inFlight = fetchLiveVoiceByokConfig(fetchImpl)
    .then((result) => {
      snapshot =
        result.kind === "offline"
          ? { phase: "offline" }
          : { phase: "loaded", config: result.config };
    })
    .catch((err: unknown) => {
      snapshot = {
        phase: "error",
        message: err instanceof Error ? err.message : "Failed to load Live Voice providers",
        previous,
      };
    })
    .finally(() => {
      inFlight = null;
      notify();
    });
  return inFlight;
}

export async function saveLiveVoiceProviderKey(
  provider: LiveVoiceByokProvider,
  apiKey: string,
  fetchImpl: typeof fetch = fetch,
): Promise<LiveVoiceByokConfigSnapshot> {
  const base = hostHttpBase();
  if (!base) throw new Error(webT("composerView.voiceHostOffline"));
  const response = await fetchImpl(`${base}/api/speech/live/providers/${encodeURIComponent(provider)}/key`, {
    method: "PUT",
    headers: authHeaders(true),
    body: JSON.stringify({ apiKey }),
  });
  if (!response.ok) {
    throw new Error(await readErrorMessage(response, webT("composerView.voiceKeySaveFailed", { status: response.status })));
  }
  const json: unknown = await response.json();
  if (!isConfigSnapshot(json)) throw new Error(webT("composerView.voiceBadStatus"));
  snapshot = { phase: "loaded", config: json };
  notify();
  void refreshLiveVoiceCapabilities(fetchImpl);
  return json;
}

export async function removeLiveVoiceProviderKey(
  provider: LiveVoiceByokProvider,
  fetchImpl: typeof fetch = fetch,
): Promise<LiveVoiceByokConfigSnapshot> {
  const base = hostHttpBase();
  if (!base) throw new Error(webT("composerView.voiceHostOffline"));
  const response = await fetchImpl(`${base}/api/speech/live/providers/${encodeURIComponent(provider)}/key`, {
    method: "DELETE",
    headers: authHeaders(false),
  });
  if (!response.ok) {
    throw new Error(await readErrorMessage(response, webT("composerView.voiceKeyRemoveFailed", { status: response.status })));
  }
  const json: unknown = await response.json();
  if (!isConfigSnapshot(json)) throw new Error(webT("composerView.voiceBadStatus"));
  snapshot = { phase: "loaded", config: json };
  notify();
  void refreshLiveVoiceCapabilities(fetchImpl);
  return json;
}

export async function updateLiveVoiceHostSettings(
  settings: LiveVoiceSettings,
  fetchImpl: typeof fetch = fetch,
): Promise<LiveVoiceByokConfigSnapshot> {
  const base = hostHttpBase();
  if (!base) throw new Error(webT("composerView.voiceHostOffline"));
  const response = await fetchImpl(`${base}/api/speech/live/settings`, {
    method: "PUT",
    headers: authHeaders(true),
    body: JSON.stringify(settings),
  });
  if (!response.ok) {
    throw new Error(await readErrorMessage(response, webT("composerView.voiceSettingsFailed", { status: response.status })));
  }
  const json: unknown = await response.json();
  if (!isConfigSnapshot(json)) throw new Error(webT("composerView.voiceBadStatus"));
  snapshot = { phase: "loaded", config: json };
  notify();
  void refreshLiveVoiceCapabilities(fetchImpl);
  return json;
}

export async function fetchLiveVoiceProviderVoices(
  provider: LiveVoiceByokProvider,
  fetchImpl: typeof fetch = fetch,
): Promise<readonly LiveVoiceVoiceOption[]> {
  const base = hostHttpBase();
  if (!base) return [];
  const response = await fetchImpl(`${base}/api/speech/live/providers/${encodeURIComponent(provider)}/voices`, {
    method: "GET",
    headers: authHeaders(false),
  });
  if (!response.ok) return [];
  const json: unknown = await response.json();
  if (!Array.isArray(json)) return [];
  return json.filter(
    (item): item is LiveVoiceVoiceOption =>
      typeof item === "object" &&
      item !== null &&
      typeof (item as Record<string, unknown>)["id"] === "string" &&
      typeof (item as Record<string, unknown>)["name"] === "string",
  );
}

export function getLiveVoiceByokConfigSnapshot(): LiveVoiceByokStoreState {
  return snapshot;
}

function subscribe(listener: () => void): () => void {
  listeners.add(listener);
  if (stopEndpointWatch === null) {
    stopEndpointWatch = subscribeDesktopHostEndpoint(() => {
      snapshot = { phase: "idle" };
      void refreshLiveVoiceByokConfig();
    });
  }
  return () => {
    listeners.delete(listener);
    if (listeners.size === 0 && stopEndpointWatch !== null) {
      stopEndpointWatch();
      stopEndpointWatch = null;
    }
  };
}

export function useLiveVoiceByokConfig(): LiveVoiceByokStoreState {
  return useSyncExternalStore(subscribe, () => snapshot, () => ({ phase: "idle" }));
}

export function resetLiveVoiceByokConfigForTest(): void {
  snapshot = { phase: "idle" };
  inFlight = null;
  listeners.clear();
  if (stopEndpointWatch !== null) {
    stopEndpointWatch();
    stopEndpointWatch = null;
  }
}

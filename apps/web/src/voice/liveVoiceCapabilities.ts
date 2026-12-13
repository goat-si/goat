// External store and preference resolver for `GET /api/speech/live/capabilities`.
// Separated from `liveVoiceSession.ts` so capability polling and endpoint invalidation stay focused.
import { useSyncExternalStore } from "react";
import type { LiveVoiceCapabilitiesSnapshot, LiveVoiceTransportKind } from "@goat2/contracts-rs";
import { subscribeDesktopHostEndpoint } from "../host/desktopHostEndpoint.ts";
import { hostAuthToken, hostHttpBase } from "../host/hostHttpBase.ts";
import type { LiveVoiceTransportPreference } from "./liveVoicePreferences.ts";
import { setLiveVoiceNoTransportAvailable } from "./liveVoiceStore.ts";

export type LiveVoiceCapabilitiesStoreState =
  | { readonly phase: "idle" }
  | { readonly phase: "loading"; readonly previous: LiveVoiceCapabilitiesSnapshot | null }
  | { readonly phase: "offline" }
  | { readonly phase: "loaded"; readonly capabilities: LiveVoiceCapabilitiesSnapshot }
  | { readonly phase: "error"; readonly message: string; readonly previous: LiveVoiceCapabilitiesSnapshot | null };

let capSnapshot: LiveVoiceCapabilitiesStoreState = { phase: "idle" };
let capRefreshInFlight: Promise<void> | null = null;
const capListeners = new Set<() => void>();
let stopCapEndpointWatch: (() => void) | null = null;
const endpointResetHooks = new Set<() => void>();

export function registerLiveVoiceEndpointResetHook(hook: () => void): () => void {
  endpointResetHooks.add(hook);
  return () => {
    endpointResetHooks.delete(hook);
  };
}

function notifyCapListeners(): void {
  const unavailable =
    capSnapshot.phase === "loaded" &&
    !capSnapshot.capabilities.transports.some((entry) => entry.available);
  setLiveVoiceNoTransportAvailable(unavailable);
  for (const listener of capListeners) listener();
}

function isLiveCapabilitiesPayload(value: unknown): value is LiveVoiceCapabilitiesSnapshot {
  if (typeof value !== "object" || value === null || Array.isArray(value)) return false;
  const r = value as Record<string, unknown>;
  return (
    r["consumerOauthProxyingAllowed"] === false &&
    Array.isArray(r["modes"]) &&
    Array.isArray(r["transports"]) &&
    typeof r["activeSessionCount"] === "number"
  );
}

export function getLiveVoiceCapabilitiesSnapshot(): LiveVoiceCapabilitiesStoreState {
  return capSnapshot;
}

export async function fetchLiveVoiceCapabilities(
  fetchImpl: typeof fetch = fetch,
): Promise<{ readonly kind: "offline" } | { readonly kind: "ok"; readonly capabilities: LiveVoiceCapabilitiesSnapshot }> {
  const base = hostHttpBase();
  if (!base) return { kind: "offline" };
  const token = hostAuthToken();
  const headers: Record<string, string> = { Accept: "application/json" };
  if (token) headers["Authorization"] = `Bearer ${token}`;
  const response = await fetchImpl(`${base}/api/speech/live/capabilities`, {
    method: "GET",
    headers,
  });
  if (!response.ok) {
    throw new Error(`Live voice capabilities request failed (${response.status})`);
  }
  const json: unknown = await response.json();
  if (!isLiveCapabilitiesPayload(json)) {
    throw new Error("Invalid live voice capabilities payload");
  }
  return { kind: "ok", capabilities: json };
}

export function refreshLiveVoiceCapabilities(fetchImpl: typeof fetch = fetch): Promise<void> {
  if (capRefreshInFlight !== null) return capRefreshInFlight;
  const previous =
    capSnapshot.phase === "loaded"
      ? capSnapshot.capabilities
      : capSnapshot.phase === "loading" || capSnapshot.phase === "error"
        ? capSnapshot.previous
        : null;
  capSnapshot = { phase: "loading", previous };
  notifyCapListeners();

  capRefreshInFlight = fetchLiveVoiceCapabilities(fetchImpl)
    .then((result) => {
      capSnapshot =
        result.kind === "offline"
          ? { phase: "offline" }
          : { phase: "loaded", capabilities: result.capabilities };
    })
    .catch((err: unknown) => {
      capSnapshot = {
        phase: "error",
        message: err instanceof Error ? err.message : String(err),
        previous,
      };
    })
    .finally(() => {
      capRefreshInFlight = null;
      notifyCapListeners();
    });
  return capRefreshInFlight;
}

export function resetLiveVoiceCapabilitiesForTest(): void {
  capSnapshot = { phase: "idle" };
  capRefreshInFlight = null;
  stopCapEndpointWatch?.();
  stopCapEndpointWatch = null;
  notifyCapListeners();
}

function subscribeLiveCapabilities(listener: () => void): () => void {
  if (stopCapEndpointWatch === null) {
    stopCapEndpointWatch = subscribeDesktopHostEndpoint(() => {
      capSnapshot = { phase: "idle" };
      notifyCapListeners();
      for (const hook of endpointResetHooks) hook();
    });
  }
  capListeners.add(listener);
  return () => {
    capListeners.delete(listener);
  };
}

export function useLiveVoiceCapabilities(): LiveVoiceCapabilitiesStoreState {
  return useSyncExternalStore(
    subscribeLiveCapabilities,
    () => capSnapshot,
    () => ({ phase: "idle" }),
  );
}

/** Picks the best available transport respecting user preference (never proxies consumer OAuth). */
export function resolvePreferredLiveTransport(
  preference: LiveVoiceTransportPreference,
  capabilities: LiveVoiceCapabilitiesSnapshot | null,
): LiveVoiceTransportKind {
  if (preference !== "auto") return preference;
  const order: readonly LiveVoiceTransportKind[] = [
    "codex_webrtc_v3_byos",
    "byok_realtime",
    "composable_pipeline",
  ];
  if (capabilities) {
    for (const candidate of order) {
      const entry = capabilities.transports.find((t) => t.transport === candidate);
      if (entry?.available) return candidate;
    }
  }
  return "composable_pipeline";
}

export function cancelBrowserSpeechPlayback(): void {
  if (typeof window === "undefined") return;
  try {
    window.speechSynthesis?.cancel();
  } catch {
    // Ignore environments where SpeechSynthesis is unavailable or restricted.
  }
}

/**
 * Client-side monotonic turn-ID guard mirroring the host's `MonotonicTurnGate`.
 * Any delayed audio chunk or transcript delta tagged with `turnId < activeTurnId`
 * is strictly dropped so cancelled responses never leak after barge-in.
 */
export class LiveVoiceTurnGuard {
  #activeTurnId = 1;

  get activeTurnId(): number {
    return this.#activeTurnId;
  }

  reset(initialTurnId = 1): void {
    this.#activeTurnId = Math.max(1, initialTurnId);
  }

  sync(serverTurnId: number): void {
    if (serverTurnId > this.#activeTurnId) {
      this.#activeTurnId = serverTurnId;
    }
  }

  bargeIn(): { readonly cancelledTurnId: number; readonly activeTurnId: number } {
    const cancelledTurnId = this.#activeTurnId;
    this.#activeTurnId = cancelledTurnId + 1;
    cancelBrowserSpeechPlayback();
    return { cancelledTurnId, activeTurnId: this.#activeTurnId };
  }

  shouldAccept(turnId: number): boolean {
    return turnId >= this.#activeTurnId;
  }
}

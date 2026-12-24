// External store and preference resolver for `GET /api/speech/live/capabilities`.
// Separated from `liveVoiceSession.ts` so capability polling and endpoint invalidation stay focused.
import { useSyncExternalStore } from "react";
import type { LiveV2Capabilities, LiveVoiceBargeInResponse, LiveVoiceCapabilitiesSnapshot, LiveVoiceTransportKind } from "@goat2/contracts-rs";
import { subscribeDesktopHostEndpoint } from "../host/desktopHostEndpoint.ts";
import { hostAuthToken, hostHttpBase } from "../host/hostHttpBase.ts";
import { isLiveV2Enabled, type LiveVoiceTransportPreference } from "./liveVoicePreferences.ts";
import { LiveVoiceStartError } from "./liveVoiceRecovery.ts";
import "../i18n/groups/composerView.ts";
import { webT } from "../i18n/index.ts";
import { setLiveVoiceNoTransportAvailable } from "./liveVoiceStore.ts";
import { isLiveV2TransportAllowed, parseLiveV2Capabilities } from "./liveVoiceV2.ts";

export type LiveVoiceCapabilitiesStoreState =
  | { readonly phase: "idle" }
  | { readonly phase: "loading"; readonly previous: LiveVoiceCapabilitiesSnapshot | null; readonly previousLiveV2?: LiveV2Capabilities | null | undefined }
  | { readonly phase: "offline" }
  | {
      readonly phase: "loaded";
      readonly capabilities: LiveVoiceCapabilitiesSnapshot;
      /** The host's validated Live v2 descriptor, or null on a host that speaks only v1. */
      readonly liveV2?: LiveV2Capabilities | null | undefined;
    }
  | {
      readonly phase: "error";
      readonly message: string;
      readonly previous: LiveVoiceCapabilitiesSnapshot | null;
      readonly previousLiveV2?: LiveV2Capabilities | null | undefined;
    };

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
  // A host that offers Live only on the v2 wire still has a way to start a call.
  const unavailable =
    capSnapshot.phase === "loaded" &&
    !capSnapshot.capabilities.transports.some((entry) => entry.available) &&
    !liveV2Usable(liveV2DescriptorOf(capSnapshot));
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

/** The descriptor offers a route this browser may use on v2 (the Codex and OpenAI routes only when opted in). */
export function liveV2Usable(descriptor: LiveV2Capabilities | null): boolean {
  return descriptor !== null && descriptor.unavailableReason === undefined && descriptor.transports.some(isLiveV2TransportAllowed);
}

export function getLiveVoiceCapabilitiesSnapshot(): LiveVoiceCapabilitiesStoreState {
  return capSnapshot;
}

/**
 * The v2 descriptor to act on right now: the loaded one, or the last one while a refresh runs. The rollout
 * switch is read here, where the descriptor is used, so a descriptor that was loaded (or is still loading)
 * while the switch was on cannot start a v2 session or offer a v2 connection once it is off.
 */
export function liveV2DescriptorOf(state: LiveVoiceCapabilitiesStoreState): LiveV2Capabilities | null {
  if (!isLiveV2Enabled()) return null;
  if (state.phase === "loaded") return state.liveV2 ?? null;
  return state.phase === "loading" || state.phase === "error" ? (state.previousLiveV2 ?? null) : null;
}

/**
 * Live v2 is negotiated on its own route, GET /api/speech/live/v2/capabilities. A host without that route
 * (404), a refusal, a network error or a malformed answer all mean the same thing: this host speaks v1 only.
 */
async function fetchLiveV2Descriptor(base: string, headers: Record<string, string>, fetchImpl: typeof fetch): Promise<LiveV2Capabilities | null> {
  try {
    const response = await fetchImpl(`${base}/api/speech/live/v2/capabilities`, { method: "GET", headers });
    return response.ok ? parseLiveV2Capabilities(await response.json()) : null;
  } catch {
    return null;
  }
}

export async function fetchLiveVoiceCapabilities(
  fetchImpl: typeof fetch = fetch,
): Promise<
  | { readonly kind: "offline" }
  | { readonly kind: "ok"; readonly capabilities: LiveVoiceCapabilitiesSnapshot; readonly liveV2: LiveV2Capabilities | null }
> {
  const base = hostHttpBase();
  if (!base) return { kind: "offline" };
  const token = hostAuthToken();
  const headers: Record<string, string> = { Accept: "application/json" };
  if (token) headers["Authorization"] = `Bearer ${token}`;
  const [response, liveV2] = await Promise.all([
    fetchImpl(`${base}/api/speech/live/capabilities`, { method: "GET", headers }),
    // With the rollout switch off the v2 route is not even asked: the host is a v1 host to this browser.
    isLiveV2Enabled() ? fetchLiveV2Descriptor(base, headers, fetchImpl) : null,
  ]);
  if (!response.ok) {
    throw new Error(`Live voice capabilities request failed (${response.status})`);
  }
  const json: unknown = await response.json();
  if (!isLiveCapabilitiesPayload(json)) {
    throw new Error("Invalid live voice capabilities payload");
  }
  return { kind: "ok", capabilities: json, liveV2 };
}

export function refreshLiveVoiceCapabilities(fetchImpl: typeof fetch = fetch): Promise<void> {
  if (capRefreshInFlight !== null) return capRefreshInFlight;
  const previousLiveV2 = liveV2DescriptorOf(capSnapshot);
  const previous =
    capSnapshot.phase === "loaded"
      ? capSnapshot.capabilities
      : capSnapshot.phase === "loading" || capSnapshot.phase === "error"
        ? capSnapshot.previous
        : null;
  capSnapshot = { phase: "loading", previous, previousLiveV2 };
  notifyCapListeners();

  capRefreshInFlight = fetchLiveVoiceCapabilities(fetchImpl)
    .then((result) => {
      capSnapshot =
        result.kind === "offline"
          ? { phase: "offline" }
          : { phase: "loaded", capabilities: result.capabilities, liveV2: result.liveV2 };
    })
    .catch((err: unknown) => {
      capSnapshot = {
        phase: "error",
        message: err instanceof Error ? err.message : String(err),
        previous,
        previousLiveV2,
      };
    })
    .finally(() => {
      capRefreshInFlight = null;
      notifyCapListeners();
    });
  return capRefreshInFlight;
}

/** Capabilities for a start: loads them when they were never asked for and waits for a load in flight. */
export async function awaitLiveVoiceCapabilities(): Promise<LiveVoiceCapabilitiesStoreState> {
  if (capSnapshot.phase === "idle") await refreshLiveVoiceCapabilities();
  else if (capRefreshInFlight !== null) await capRefreshInFlight;
  return capSnapshot;
}

export function resetLiveVoiceCapabilitiesForTest(): void {
  capSnapshot = { phase: "idle" };
  capRefreshInFlight = null;
  pendingHostWork.clear();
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
  // Gemini has no v1 route; the caller refuses it before asking for a v1 transport.
  if (preference !== "auto" && preference !== "gemini_live" && preference !== "grok_live") {
    return preference;
  }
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

// ---------------------------------------------------------------------------
// Host HTTP helpers shared by the v1 and v2 Live session paths
// ---------------------------------------------------------------------------

export function liveVoiceAuthHeaders(): Record<string, string> {
  const token = hostAuthToken();
  const headers: Record<string, string> = {
    Accept: "application/json",
    "Content-Type": "application/json",
  };
  if (token) headers["Authorization"] = `Bearer ${token}`;
  return headers;
}

/** The query string that authenticates a Live event socket: a one-use ticket, or the token on hosts without tickets. */
export async function fetchLiveVoiceWsAuthQuery(httpBase: string): Promise<string | null> {
  const token = hostAuthToken();
  if (!token) return null;
  const response = await fetch(`${httpBase}/auth/ws-ticket`, {
    method: "POST",
    headers: { Authorization: `Bearer ${token}` },
  });
  if (response.ok) {
    const payload = (await response.json().catch(() => null)) as { ticket?: unknown } | null;
    return typeof payload?.ticket === "string" && payload.ticket
      ? `ticket=${encodeURIComponent(payload.ticket)}`
      : null;
  }
  if (response.status === 404 || response.status === 405 || response.status === 501) {
    return `token=${encodeURIComponent(token)}`;
  }
  return null;
}

export function liveVoiceSessionsPath(protocol: 1 | 2): string {
  return protocol === 2 ? "/api/speech/live/v2/sessions" : "/api/speech/live/sessions";
}

const LIVE_START_BUSY_RETRY_MS = 500;
/**
 * How long the host may take to let go of a session this page ended. Its teardown is bounded (a pending context
 * update, then the provider bridge: 3 s and 5 s in crates/goat2-host-speech realtime/mod.rs), and no answer
 * marks its end: a stop sent over the socket removes the session first, so the HTTP stop that follows answers
 * "not found" while the microphone is still held.
 */
const LIVE_TEARDOWN_WAIT_MS = 10_000;
const LIVE_START_BUSY_WAIT_MS = 20_000;

/**
 * Start requests and stops this page is still waiting on. The host keeps one microphone lock: it takes it when a
 * start arrives and lets go when that session has been stopped, which can take seconds (a provider bridge
 * shuts down first). While one of these is pending, a refused start knows what it is waiting for.
 */
const pendingHostWork = new Set<Promise<unknown>>();
function trackHostWork<T>(work: Promise<T>): Promise<T> {
  pendingHostWork.add(work);
  const done = () => {
    pendingHostWork.delete(work);
  };
  work.then(done, done);
  return work;
}

/** Resolves when the work has settled or the time is up, whichever comes first. */
function settledWithin(work: readonly Promise<unknown>[], ms: number): Promise<void> {
  return new Promise<void>((resolve) => {
    const timer = setTimeout(resolve, Math.max(0, ms));
    if (work.length > 0) {
      void Promise.allSettled(work).then(() => {
        clearTimeout(timer);
        resolve();
      });
    }
  });
}

/**
 * POSTs a session start. A start is never cancelled: a start the host already admitted must answer, so that
 * its session can be stopped by id. When the host refuses a start as busy (409) while this page is still
 * waiting on an earlier start or on a stop, that is the reason: the start waits for them (their own answers,
 * not a guess at how long they take) and asks again, for as long as it is still wanted and within the bound.
 * With nothing pending, a start keeps asking until the last teardown of this page (releasedAtMs) is as old as
 * a teardown can take on the host, however long the start itself took to get here (opening the microphone and
 * the peer comes first). After that another capture holds the microphone and the refusal is returned as it is,
 * like any other answer.
 */
export async function postLiveVoiceStart(
  url: string,
  headers: Readonly<Record<string, string>>,
  body: string,
  options: { readonly releasedAtMs: number; readonly isCurrent: () => boolean },
): Promise<Response> {
  const deadline = Date.now() + LIVE_START_BUSY_WAIT_MS;
  const teardownOverAt = options.releasedAtMs + LIVE_TEARDOWN_WAIT_MS;
  for (;;) {
    const response = await trackHostWork(fetch(url, { method: "POST", headers, body }));
    if (response.status !== 409 || !options.isCurrent()) return response;
    const pending = [...pendingHostWork];
    if (pending.length > 0) await settledWithin(pending, deadline - Date.now());
    else if (Date.now() >= teardownOverAt) return response;
    // Work that just answered may issue its stop only now: give it the moment it needs to be seen.
    await settledWithin([], LIVE_START_BUSY_RETRY_MS);
    if (!options.isCurrent() || Date.now() >= deadline) return response;
  }
}

/**
 * Asks the host to stop a session. Resolves when the host answered or could not be reached. The v2 wire has no
 * stop route: a v2 session ends with its event socket, which the caller closes.
 */
export function postLiveVoiceStop(base: string, sessionId: string, protocol: 1 | 2): Promise<void> {
  if (protocol === 2) return Promise.resolve();
  return trackHostWork(
    fetch(`${base}${liveVoiceSessionsPath(protocol)}/${encodeURIComponent(sessionId)}/stop`, {
      method: "POST",
      headers: liveVoiceAuthHeaders(),
    }).then(
      () => undefined,
      () => undefined, // The host also stops a session whose socket closes or never attaches.
    ),
  );
}

/** Counts work that lets go of a host session (the v2 attach-and-close) among what a refused start waits for. */
export function trackLiveVoiceRelease(work: Promise<void>): Promise<void> {
  return trackHostWork(work);
}

/** The HTTP form of "stop speaking", for a session whose event socket cannot carry it. Null when the host did not confirm. */
export async function postLiveVoiceBargeIn(base: string, sessionId: string, expectedTurnId: number, reason: string): Promise<LiveVoiceBargeInResponse | null> {
  try {
    const resp = await fetch(`${base}/api/speech/live/sessions/${encodeURIComponent(sessionId)}/barge-in`, {
      method: "POST",
      headers: liveVoiceAuthHeaders(),
      body: JSON.stringify({ expectedTurnId, reason }),
    });
    return resp.ok ? ((await resp.json()) as LiveVoiceBargeInResponse) : null;
  } catch {
    return null; // Local playback is already cut.
  }
}

/** The host gave no ticket for the call's event socket. */
export const eventSocketAuthError = () => new LiveVoiceStartError("not_allowed", webT("composerView.liveSocketAuth"));

/**
 * Opens a Live event socket and resolves once it is open. A call is connected only then: a socket that closes,
 * errors or stays connecting past the deadline is a failed attempt, and is closed.
 */
export function openLiveVoiceSocket(base: string, path: string, authQuery: string, timeoutMs = 10_000): Promise<WebSocket> {
  const wsUrl = new URL(base);
  wsUrl.protocol = wsUrl.protocol === "https:" ? "wss:" : "ws:";
  wsUrl.pathname = path;
  const socket = new WebSocket(`${wsUrl.toString().replace(/\?$/, "")}?${authQuery}`);
  socket.binaryType = "arraybuffer";
  return new Promise<WebSocket>((resolve, reject) => {
    const fail = () => {
      clearTimeout(timer);
      socket.onopen = null;
      socket.onclose = null;
      socket.onerror = null;
      try {
        socket.close();
      } catch {
        // Closing anyway.
      }
      reject(new LiveVoiceStartError("disconnected", webT("composerView.liveSocketClosed")));
    };
    const timer = setTimeout(fail, timeoutMs);
    socket.onclose = fail;
    socket.onerror = fail;
    socket.onopen = () => {
      clearTimeout(timer);
      socket.onopen = null;
      socket.onclose = null;
      socket.onerror = null;
      resolve(socket);
    };
  });
}

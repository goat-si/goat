// External store and runtime controller for Unified Realtime Live Voice (`Thread Live` vs `Bot Live`).
// Uses `useSyncExternalStore` + imperative lifecycle cleanup (zero React `useEffect` hooks).
import { useSyncExternalStore } from "react";
import type {
  LiveVoiceBargeInResponse,
  LiveVoiceCapabilitiesSnapshot,
  LiveVoiceMode,
  LiveVoiceServerEvent,
  LiveVoiceSessionStartRequest,
  LiveVoiceSessionStartResponse,
  LiveVoiceSessionState,
  LiveVoiceTransportKind,
} from "@goat2/contracts-rs";
import { subscribeDesktopHostEndpoint } from "../host/desktopHostEndpoint.ts";
import { hostAuthToken, hostHttpBase } from "../host/hostHttpBase.ts";
import { consumeEscape, escapeOwnedAbove } from "../ui-state/escapeStack.ts";
import { startVoiceCapture, voiceCaptureSupported, type VoiceCapture } from "./voiceCapture.ts";
import { StreamingPcmEncoder } from "./streamingPcmEncoder.ts";
import { readVoicePreferences, voiceLocale } from "./voicePreferences.ts";
import {
  readLiveVoicePreferences,
  type LiveVoiceTransportPreference,
} from "./liveVoicePreferences.ts";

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

function cancelBrowserSpeechPlayback(): void {
  if (typeof window === "undefined") return;
  try {
    window.speechSynthesis?.cancel();
  } catch {
    // Ignore environments where SpeechSynthesis is unavailable or restricted.
  }
}

// ---------------------------------------------------------------------------
// Capabilities external store (`GET /api/speech/live/capabilities`)
// ---------------------------------------------------------------------------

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

function notifyCapListeners(): void {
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

// ---------------------------------------------------------------------------
// Active Live Voice Session Store
// ---------------------------------------------------------------------------

export interface LiveVoiceUiSnapshot {
  readonly scopeKey: string | null;
  readonly sessionId: string | null;
  readonly mode: LiveVoiceMode | null;
  readonly transport: LiveVoiceTransportKind | null;
  readonly state: LiveVoiceSessionState;
  readonly turnId: number;
  readonly preview: string;
  readonly lastBargeInTurnId: number | null;
  readonly error: string | null;
}

const IDLE_SNAPSHOT: LiveVoiceUiSnapshot = Object.freeze({
  scopeKey: null,
  sessionId: null,
  mode: null,
  transport: null,
  state: "idle",
  turnId: 0,
  preview: "",
  lastBargeInTurnId: null,
  error: null,
});

export interface StartLiveVoiceInput {
  readonly scopeKey: string;
  readonly mode: LiveVoiceMode;
  readonly threadId?: string | undefined;
  readonly botId?: string | undefined;
  readonly onTranscript: (text: string) => void;
}

let liveSnapshot: LiveVoiceUiSnapshot = IDLE_SNAPSHOT;
const liveListeners = new Set<() => void>();
const turnGuard = new LiveVoiceTurnGuard();
let activeGeneration = 0;
let activeSocket: WebSocket | null = null;
let activePeer: RTCPeerConnection | null = null;
let activeDataChannel: RTCDataChannel | null = null;
let activeCapture: VoiceCapture | null = null;
let activeEncoder: StreamingPcmEncoder | null = null;
let activeAudioElement: HTMLAudioElement | null = null;
let activeMicStream: MediaStream | null = null;
let activeEscapeCleanup: (() => void) | null = null;
let activeOnTranscript: ((text: string) => void) | null = null;

function setLiveSnapshot(next: LiveVoiceUiSnapshot): void {
  liveSnapshot = next;
  for (const listener of liveListeners) listener();
}

function patchLiveSnapshot(patch: Partial<LiveVoiceUiSnapshot>): void {
  setLiveSnapshot({ ...liveSnapshot, ...patch });
}

export function subscribeLiveVoiceSnapshot(listener: () => void): () => void {
  liveListeners.add(listener);
  return () => {
    liveListeners.delete(listener);
  };
}

export function getLiveVoiceSnapshot(): LiveVoiceUiSnapshot {
  return liveSnapshot;
}

export function useLiveVoiceSnapshot(): LiveVoiceUiSnapshot {
  return useSyncExternalStore(
    subscribeLiveVoiceSnapshot,
    getLiveVoiceSnapshot,
    () => IDLE_SNAPSHOT,
  );
}

function authHeaders(): Record<string, string> {
  const token = hostAuthToken();
  const headers: Record<string, string> = {
    Accept: "application/json",
    "Content-Type": "application/json",
  };
  if (token) headers["Authorization"] = `Bearer ${token}`;
  return headers;
}

async function fetchWsAuthQuery(httpBase: string, token: string | null): Promise<string | null> {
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

function stopMicStream(stream: MediaStream | null): void {
  for (const track of stream?.getTracks() ?? []) {
    try {
      track.stop();
    } catch {
      // Stopping anyway.
    }
  }
}

/** Tells the host to end a session this page no longer drives (cancelled or failed start). */
function postLiveVoiceStop(base: string, sessionId: string): void {
  void fetch(`${base}/api/speech/live/sessions/${encodeURIComponent(sessionId)}/stop`, {
    method: "POST",
    headers: authHeaders(),
  }).catch(() => {
    // The host also stops a session whose socket closes or never attaches.
  });
}

function detachMediaAndListeners(): void {
  // Closing a peer connection does not stop its local tracks: stop the microphone itself.
  stopMicStream(activeMicStream);
  activeMicStream = null;
  activeEscapeCleanup?.();
  activeEscapeCleanup = null;
  activeCapture?.cancel();
  activeCapture = null;
  activeEncoder = null;
  if (activeSocket) {
    try {
      if (activeSocket.readyState === WebSocket.OPEN) {
        activeSocket.send(JSON.stringify({ type: "stop" }));
      }
      activeSocket.close();
    } catch {
      // Closing anyway.
    }
    activeSocket = null;
  }
  if (activeDataChannel) {
    try {
      activeDataChannel.close();
    } catch {
      // Closing anyway.
    }
    activeDataChannel = null;
  }
  if (activePeer) {
    try {
      activePeer.close();
    } catch {
      // Closing anyway.
    }
    activePeer = null;
  }
  if (activeAudioElement) {
    try {
      activeAudioElement.pause();
      activeAudioElement.srcObject = null;
    } catch {
      // Closing anyway.
    }
    activeAudioElement = null;
  }
  cancelBrowserSpeechPlayback();
  activeOnTranscript = null;
}

function installEscapeStopListener(): void {
  if (typeof document === "undefined") return;
  activeEscapeCleanup?.();
  const onKeyDown = (event: KeyboardEvent) => {
    if (event.key !== "Escape" || event.isComposing || escapeOwnedAbove(event.target)) return;
    consumeEscape(event);
    void stopLiveVoiceSession();
  };
  document.addEventListener("keydown", onKeyDown, true);
  activeEscapeCleanup = () => document.removeEventListener("keydown", onKeyDown, true);
}

async function createWebRtcOffer(): Promise<{
  readonly peer: RTCPeerConnection;
  readonly dataChannel: RTCDataChannel;
  readonly media: MediaStream | null;
  readonly sdpOffer: string;
} | null> {
  if (typeof RTCPeerConnection === "undefined") return null;
  const peer = new RTCPeerConnection();
  let media: MediaStream | null = null;
  try {
    const dataChannel = peer.createDataChannel("oai-events");
    peer.ontrack = (event) => {
      const stream = event.streams[0];
      if (!stream || typeof Audio === "undefined") return;
      const audio = new Audio();
      audio.autoplay = true;
      audio.srcObject = stream;
      activeAudioElement = audio;
    };
    if (typeof navigator !== "undefined" && navigator.mediaDevices?.getUserMedia) {
      media = await navigator.mediaDevices.getUserMedia({ audio: true });
      for (const track of media.getAudioTracks()) {
        peer.addTrack(track, media);
      }
    }
    const offer = await peer.createOffer();
    await peer.setLocalDescription(offer);
    return { peer, dataChannel, media, sdpOffer: offer.sdp ?? "" };
  } catch (err) {
    stopMicStream(media);
    peer.close();
    throw err;
  }
}

function handleServerEvent(event: LiveVoiceServerEvent, gen: number): void {
  if (gen !== activeGeneration) return;
  switch (event.type) {
    case "ready": {
      turnGuard.sync(event.turnId);
      patchLiveSnapshot({ state: event.state, turnId: turnGuard.activeTurnId });
      break;
    }
    case "barge_in_ack": {
      turnGuard.sync(event.activeTurnId);
      cancelBrowserSpeechPlayback();
      patchLiveSnapshot({
        state: "interrupted",
        turnId: turnGuard.activeTurnId,
        lastBargeInTurnId: event.cancelledTurnId,
      });
      break;
    }
    case "turn_started": {
      turnGuard.sync(event.turnId);
      patchLiveSnapshot({ turnId: turnGuard.activeTurnId });
      break;
    }
    case "state_changed": {
      if (!turnGuard.shouldAccept(event.turnId)) return;
      patchLiveSnapshot({ state: event.state, turnId: event.turnId });
      break;
    }
    case "transcript_delta": {
      if (!turnGuard.shouldAccept(event.turnId)) return;
      patchLiveSnapshot({ preview: event.delta });
      break;
    }
    case "transcript_done": {
      if (!turnGuard.shouldAccept(event.turnId)) return;
      const text = event.text.trim();
      patchLiveSnapshot({ preview: text });
      if (text && event.role === "user") {
        activeOnTranscript?.(text);
      }
      break;
    }
    case "error": {
      // An error ends the session: release the mic and the host session, keep the message.
      const { scopeKey, mode, transport } = liveSnapshot;
      // stopLiveVoiceSession detaches and resets the snapshot synchronously; show the message
      // right after, without waiting for the host's answer to the stop request.
      void stopLiveVoiceSession();
      setLiveSnapshot({ ...IDLE_SNAPSHOT, scopeKey, mode, transport, state: "error", error: event.message });
      break;
    }
    case "closed": {
      // Same path as a person's stop: bumps the generation so a start still waiting on the mic
      // prompt cannot begin capture for a session that is gone.
      void stopLiveVoiceSession();
      break;
    }
    default:
      break;
  }
}

export async function startLiveVoiceSession(input: StartLiveVoiceInput): Promise<void> {
  // One session at a time, including one still connecting (no session id yet, but a mic or
  // peer may already be held): stop it before this start takes over the module state.
  if (liveSnapshot.state !== "idle" || activeMicStream !== null || activePeer !== null) {
    await stopLiveVoiceSession();
  }
  const gen = ++activeGeneration;
  const base = hostHttpBase();
  if (!base) {
    setLiveSnapshot({
      ...IDLE_SNAPSHOT,
      scopeKey: input.scopeKey,
      mode: input.mode,
      state: "error",
      error: "Host offline",
    });
    return;
  }

  const dictationPrefs = readVoicePreferences();
  const prefs = readLiveVoicePreferences();
  if (capSnapshot.phase === "idle") {
    await refreshLiveVoiceCapabilities();
    if (gen !== activeGeneration) return;
  }
  const caps = capSnapshot.phase === "loaded" ? capSnapshot.capabilities : null;
  const transport = resolvePreferredLiveTransport(prefs.liveTransport, caps);
  activeOnTranscript = input.onTranscript;
  turnGuard.reset(1);

  setLiveSnapshot({
    scopeKey: input.scopeKey,
    sessionId: null,
    mode: input.mode,
    transport,
    state: "connecting",
    turnId: 1,
    preview: "",
    lastBargeInTurnId: null,
    error: null,
  });
  installEscapeStopListener();

  // Set once the host created the session: every later bail-out must end it there too.
  let startedSessionId: string | null = null;
  const abandonStarted = () => {
    if (startedSessionId !== null) postLiveVoiceStop(base, startedSessionId);
    startedSessionId = null;
  };
  try {
    let sdpOffer: string | undefined;
    const needsWebRtc = transport === "codex_webrtc_v3_byos" || transport === "byok_realtime";

    if (needsWebRtc) {
      const created = await createWebRtcOffer();
      if (gen !== activeGeneration) {
        stopMicStream(created?.media ?? null);
        created?.peer.close();
        return;
      }
      if (created) {
        activeMicStream = created.media;
        activePeer = created.peer;
        activeDataChannel = created.dataChannel;
        sdpOffer = created.sdpOffer;
      }
    }

    const startBody: LiveVoiceSessionStartRequest = {
      mode: input.mode,
      transport,
      ...(input.mode === "thread_live"
        ? { threadId: input.threadId ?? input.scopeKey }
        : { botId: input.botId ?? input.scopeKey }),
      voice: prefs.liveVoice,
      locale: voiceLocale(dictationPrefs),
      vadEnabled: prefs.liveBargeInEnabled,
      ...(sdpOffer !== undefined ? { sdpOffer } : {}),
      ...(transport === "byok_realtime" ? { byokProvider: "openai" as const } : {}),
    };

    const response = await fetch(`${base}/api/speech/live/sessions`, {
      method: "POST",
      headers: authHeaders(),
      body: JSON.stringify(startBody),
    });
    if (gen !== activeGeneration) {
      // Cancelled while the host was creating the session: end the session it created.
      if (response.ok) {
        const late = (await response.json().catch(() => null)) as { sessionId?: unknown } | null;
        if (typeof late?.sessionId === "string") postLiveVoiceStop(base, late.sessionId);
      }
      return;
    }
    if (!response.ok) {
      const errBody = (await response.json().catch(() => null)) as { message?: unknown } | null;
      const msg =
        typeof errBody?.message === "string" && errBody.message.trim().length > 0
          ? errBody.message
          : `Failed to start live voice (${response.status})`;
      throw new Error(msg);
    }

    const started = (await response.json()) as LiveVoiceSessionStartResponse;
    startedSessionId = started.sessionId;
    if (gen !== activeGeneration) {
      abandonStarted();
      return;
    }
    turnGuard.reset(started.turnId);

    if (activePeer && started.sdpAnswer) {
      await activePeer.setRemoteDescription({ type: "answer", sdp: started.sdpAnswer });
    }

    patchLiveSnapshot({
      sessionId: started.sessionId,
      mode: started.mode,
      transport: started.transport,
      state: started.state,
      turnId: started.turnId,
    });

    // Attach authenticated live event / composable PCM WebSocket. From here on the snapshot
    // holds the session id, so stopLiveVoiceSession ends it on the host.
    startedSessionId = null;
    const authQuery = await fetchWsAuthQuery(base, hostAuthToken());
    if (gen !== activeGeneration) return;
    if (!authQuery) throw new Error("Live voice could not authenticate its event socket.");
    const wsUrl = new URL(base);
    wsUrl.protocol = wsUrl.protocol === "https:" ? "wss:" : "ws:";
    wsUrl.pathname = `/ws/speech/live/${started.sessionId}`;
    const socket = new WebSocket(`${wsUrl.toString().replace(/\?$/, "")}?${authQuery}`);
    socket.binaryType = "arraybuffer";
    activeSocket = socket;
    socket.onmessage = (msg: MessageEvent) => {
      if (gen !== activeGeneration || typeof msg.data !== "string") return;
      try {
        const ev = JSON.parse(msg.data) as LiveVoiceServerEvent;
        handleServerEvent(ev, gen);
      } catch {
        // Ignore malformed event frames.
      }
    };
    socket.onclose = () => {
      // The host stops a session when its socket closes; end it here as well.
      if (gen === activeGeneration && liveSnapshot.sessionId === started.sessionId) {
        void stopLiveVoiceSession();
      }
    };

    if (started.transport === "composable_pipeline" && voiceCaptureSupported()) {
      const captured = await startVoiceCapture({
        // StreamingPcmEncoder stops sending at VOICE_STREAM_MAX_AUDIO_BYTES (9.6 MB of 16 kHz
        // PCM16, 300 s): end the session there instead of going silently deaf.
        maxSeconds: 300,
        isCurrent: () => gen === activeGeneration,
        onLimit: () => {
          if (gen === activeGeneration) void stopLiveVoiceSession();
        },
        onNoInput: () => {},
        onSamples: (samples, sampleRate) => {
          if (gen !== activeGeneration || socket.readyState !== WebSocket.OPEN) return;
          const enc =
            activeEncoder ??
            new StreamingPcmEncoder(sampleRate, (frame) => {
              if (socket.readyState === WebSocket.OPEN) socket.send(frame);
            });
          activeEncoder = enc;
          enc.push(samples);
        },
      });
      if (gen !== activeGeneration) {
        captured.cancel();
        return;
      }
      activeCapture = captured;
    }
  } catch (err: unknown) {
    abandonStarted();
    if (gen !== activeGeneration) return;
    const sessionId = liveSnapshot.sessionId;
    detachMediaAndListeners();
    if (sessionId) postLiveVoiceStop(base, sessionId);
    setLiveSnapshot({
      ...IDLE_SNAPSHOT,
      scopeKey: input.scopeKey,
      mode: input.mode,
      transport,
      state: "error",
      error: err instanceof Error ? err.message : String(err),
    });
  }
}

export async function triggerLiveVoiceBargeIn(reason = "user_interrupt"): Promise<void> {
  const current = liveSnapshot;
  if (!current.sessionId) return;
  const local = turnGuard.bargeIn();
  patchLiveSnapshot({
    state: "interrupted",
    turnId: local.activeTurnId,
    lastBargeInTurnId: local.cancelledTurnId,
  });

  if (activeDataChannel && activeDataChannel.readyState === "open") {
    try {
      activeDataChannel.send(JSON.stringify({ type: "response.cancel" }));
    } catch {
      // Fallback to HTTP/WS barge-in below.
    }
  }
  if (activeSocket && activeSocket.readyState === WebSocket.OPEN) {
    try {
      activeSocket.send(
        JSON.stringify({
          type: "barge_in",
          expectedTurnId: local.cancelledTurnId,
          reason,
        }),
      );
      return;
    } catch {
      // Fallback to HTTP endpoint below.
    }
  }
  const base = hostHttpBase();
  if (!base) return;
  try {
    const resp = await fetch(
      `${base}/api/speech/live/sessions/${encodeURIComponent(current.sessionId)}/barge-in`,
      {
        method: "POST",
        headers: authHeaders(),
        body: JSON.stringify({ expectedTurnId: local.cancelledTurnId, reason }),
      },
    );
    if (resp.ok) {
      const ack = (await resp.json()) as LiveVoiceBargeInResponse;
      turnGuard.sync(ack.activeTurnId);
      patchLiveSnapshot({
        state: ack.state,
        turnId: turnGuard.activeTurnId,
        lastBargeInTurnId: ack.cancelledTurnId,
      });
    }
  } catch {
    // Local playback is already cancelled synchronously.
  }
}

export async function stopLiveVoiceSession(): Promise<void> {
  const sessionId = liveSnapshot.sessionId;
  activeGeneration += 1;
  detachMediaAndListeners();
  turnGuard.reset(1);
  setLiveSnapshot(IDLE_SNAPSHOT);
  if (!sessionId) return;
  const base = hostHttpBase();
  if (!base) return;
  try {
    await fetch(`${base}/api/speech/live/sessions/${encodeURIComponent(sessionId)}/stop`, {
      method: "POST",
      headers: authHeaders(),
    });
  } catch {
    // Session already cleaned up locally.
  }
}

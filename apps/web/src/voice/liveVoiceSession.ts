// External store and runtime controller for Unified Realtime Live Voice (`Thread Live` vs `Bot Live`).
// Uses `useSyncExternalStore` + imperative lifecycle cleanup (zero React `useEffect` hooks).
// Spoken Live Voice transcripts stay strictly inside the Live Voice Orb caption stream and NEVER
// inject into any text composer draft.
import { useSyncExternalStore } from "react";
import type {
  LiveVoiceBargeInResponse,
  LiveVoiceMode,
  LiveVoiceServerEvent,
  LiveVoiceSessionStartRequest,
  LiveVoiceSessionStartResponse,
  LiveVoiceSessionState,
  LiveVoiceTransportKind,
} from "@goat2/contracts-rs";
import { hostAuthToken, hostHttpBase } from "../host/hostHttpBase.ts";
import { consumeEscape, escapeOwnedAbove } from "../ui-state/escapeStack.ts";
import { isImeComposingEvent } from "../ui-state/ime.ts";
import { startVoiceCapture, voiceCaptureSupported, type VoiceCapture } from "./voiceCapture.ts";
import { StreamingPcmEncoder } from "./streamingPcmEncoder.ts";
import { readVoicePreferences, voiceLocale } from "./voicePreferences.ts";
import { readLiveVoicePreferences } from "./liveVoicePreferences.ts";
import {
  cancelBrowserSpeechPlayback,
  getLiveVoiceCapabilitiesSnapshot,
  LiveVoiceTurnGuard,
  refreshLiveVoiceCapabilities,
  registerLiveVoiceEndpointResetHook,
  resolvePreferredLiveTransport,
} from "./liveVoiceCapabilities.ts";
export {
  fetchLiveVoiceCapabilities,
  LiveVoiceTurnGuard,
  refreshLiveVoiceCapabilities,
  resetLiveVoiceCapabilitiesForTest,
  resolvePreferredLiveTransport,
  useLiveVoiceCapabilities,
  type LiveVoiceCapabilitiesStoreState,
} from "./liveVoiceCapabilities.ts";
import {
  attachLocalStreamMeter,
  attachRemoteStreamMeter,
  cutAssistantOutputWithRamp,
  duckAssistantOutput,
  pushPcmSamplesLevel,
  resetAllLiveVoiceMeters,
  restoreAssistantOutput,
  sampleLiveVoiceAudioLevels,
  updateLiveVoiceAudioLevels,
} from "./liveVoiceAudioMeter.ts";
import {
  buildLiveVoiceInitialItems,
  wrapUntrustedWorkspaceContext,
  type LiveVoicePendingToolConfirmation,
  type LiveVoiceWorkspaceContextSource,
} from "./liveVoiceContext.ts";
import {
  sendByokDataChannelJson,
  sendByokToolOutput,
  wireByokDataChannel,
} from "./liveVoiceByokChannel.ts";
import {
  LiveVoiceHeldWorkQueue,
  type LiveVoicePresentation,
} from "./liveVoiceStateMachine.ts";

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
      attachRemoteStreamMeter(stream);
    };
    if (typeof navigator !== "undefined" && navigator.mediaDevices?.getUserMedia) {
      media = await navigator.mediaDevices.getUserMedia({ audio: true });
      attachLocalStreamMeter(media);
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

registerLiveVoiceEndpointResetHook(() => {
  // Endpoint changed: tear down any active/connecting Live Voice call immediately.
  if (liveSnapshot.state !== "idle" || activeMicStream !== null || activePeer !== null) {
    void stopLiveVoiceSession();
  }
});

// ---------------------------------------------------------------------------
// Workspace context & dictation mutual-exclusion hooks
// ---------------------------------------------------------------------------

export interface LiveVoiceWorkspaceBridge {
  readonly getContextSource: (input: {
    readonly mode: LiveVoiceMode;
    readonly threadId: string | null;
    readonly botId: string | null;
    readonly botName: string | null;
  }) => LiveVoiceWorkspaceContextSource | null;
  readonly dispatchConfirmedMessage: (threadId: string, text: string) => Promise<{ readonly ok: boolean; readonly error?: string }>;
}

let workspaceBridge: LiveVoiceWorkspaceBridge | null = null;
const dictationCancellers = new Set<() => void>();

export function registerLiveVoiceWorkspaceBridge(bridge: LiveVoiceWorkspaceBridge | null): () => void {
  workspaceBridge = bridge;
  return () => {
    if (workspaceBridge === bridge) workspaceBridge = null;
  };
}

export function registerDictationCanceller(cancel: () => void): () => void {
  dictationCancellers.add(cancel);
  return () => {
    dictationCancellers.delete(cancel);
  };
}

function cancelActiveDictation(): void {
  for (const cancel of dictationCancellers) {
    try {
      cancel();
    } catch {
      // Best-effort mutual exclusion.
    }
  }
}

// ---------------------------------------------------------------------------
// Active Live Voice Session Store
// ---------------------------------------------------------------------------

export interface LiveVoiceCaption {
  readonly id: string;
  readonly role: "user" | "assistant" | "system";
  readonly text: string;
  readonly turnId: number;
  readonly final: boolean;
  readonly timestampMs: number;
}

export interface LiveVoiceUiSnapshot {
  readonly scopeKey: string | null;
  readonly sessionId: string | null;
  readonly mode: LiveVoiceMode | null;
  readonly transport: LiveVoiceTransportKind | null;
  readonly state: LiveVoiceSessionState;
  readonly presentation: LiveVoicePresentation;
  readonly muted: boolean;
  readonly vadActive: boolean;
  readonly turnId: number;
  readonly startedAtMs: number | null;
  readonly contextLabel: string | null;
  readonly activeThreadId: string | null;
  readonly activeBotId: string | null;
  readonly botName: string | null;
  readonly preview: string;
  readonly previewRole: "user" | "assistant" | null;
  readonly captions: readonly LiveVoiceCaption[];
  readonly pendingToolConfirmation: LiveVoicePendingToolConfirmation | null;
  readonly lastBargeInTurnId: number | null;
  readonly error: string | null;
}

const MAX_CAPTIONS = 40;

const IDLE_SNAPSHOT: LiveVoiceUiSnapshot = Object.freeze({
  scopeKey: null,
  sessionId: null,
  mode: null,
  transport: null,
  state: "idle",
  presentation: "expanded",
  muted: false,
  vadActive: false,
  turnId: 0,
  startedAtMs: null,
  contextLabel: null,
  activeThreadId: null,
  activeBotId: null,
  botName: null,
  preview: "",
  previewRole: null,
  captions: [],
  pendingToolConfirmation: null,
  lastBargeInTurnId: null,
  error: null,
});

export interface StartLiveVoiceInput {
  readonly scopeKey: string;
  readonly mode: LiveVoiceMode;
  readonly threadId?: string | undefined;
  readonly botId?: string | undefined;
  readonly botName?: string | undefined;
  readonly contextLabel?: string | undefined;
  readonly initialPresentation?: LiveVoicePresentation | undefined;
}

let liveSnapshot: LiveVoiceUiSnapshot = IDLE_SNAPSHOT;
const liveListeners = new Set<() => void>();
const turnGuard = new LiveVoiceTurnGuard();
let activeGeneration = 0;
let captionCounter = 0;
let activeSocket: WebSocket | null = null;
let activePeer: RTCPeerConnection | null = null;
let activeDataChannel: RTCDataChannel | null = null;
let activeCapture: VoiceCapture | null = null;
let activeEncoder: StreamingPcmEncoder | null = null;
let activeAudioElement: HTMLAudioElement | null = null;
let activeMicStream: MediaStream | null = null;
let activeEscapeCleanup: (() => void) | null = null;
let activePageHideCleanup: (() => void) | null = null;

function setLiveSnapshot(next: LiveVoiceUiSnapshot): void {
  liveSnapshot = next;
  for (const listener of liveListeners) listener();
}

function patchLiveSnapshot(patch: Partial<LiveVoiceUiSnapshot>): void {
  setLiveSnapshot({ ...liveSnapshot, ...patch });
}

export function isLiveVoiceSessionActive(snap: LiveVoiceUiSnapshot = liveSnapshot): boolean {
  return snap.state !== "idle" && snap.state !== "closed" && snap.state !== "error";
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

export function setLiveVoicePresentation(presentation: LiveVoicePresentation): void {
  if (liveSnapshot.state === "idle" || liveSnapshot.state === "closed") return;
  if (liveSnapshot.presentation === presentation) return;
  patchLiveSnapshot({ presentation });
}

export function dismissLiveVoiceError(): void {
  if (liveSnapshot.state !== "error") return;
  detachMediaAndListeners();
  setLiveSnapshot(IDLE_SNAPSHOT);
}

export function toggleLiveVoiceMute(): void {
  if (!isLiveVoiceSessionActive()) return;
  const nextMuted = !liveSnapshot.muted;
  if (activeMicStream) {
    for (const track of activeMicStream.getAudioTracks()) {
      track.enabled = !nextMuted;
    }
  }
  patchLiveSnapshot({ muted: nextMuted, ...(nextMuted ? { vadActive: false } : {}) });
}

export function updateLiveVoiceContextMeta(meta: {
  readonly contextLabel?: string | null | undefined;
  readonly activeThreadId?: string | null | undefined;
  readonly activeBotId?: string | null | undefined;
  readonly botName?: string | null | undefined;
}): void {
  if (!isLiveVoiceSessionActive()) return;
  patchLiveSnapshot({
    ...(meta.contextLabel !== undefined ? { contextLabel: meta.contextLabel } : {}),
    ...(meta.activeThreadId !== undefined ? { activeThreadId: meta.activeThreadId } : {}),
    ...(meta.activeBotId !== undefined ? { activeBotId: meta.activeBotId } : {}),
    ...(meta.botName !== undefined ? { botName: meta.botName } : {}),
  });
}

function appendOrUpdateCaption(
  role: "user" | "assistant" | "system",
  text: string,
  turnId: number,
  isFinal: boolean,
  isDeltaAppend = false,
): void {
  const trimmed = isDeltaAppend ? text : text.trim();
  if (!trimmed) return;
  const current = liveSnapshot.captions;
  const last = current.at(-1);
  if (last && !last.final && last.role === role && last.turnId === turnId) {
    const mergedText = isDeltaAppend ? `${last.text}${trimmed}` : trimmed;
    const updated: LiveVoiceCaption = {
      ...last,
      text: mergedText,
      final: isFinal,
      timestampMs: Date.now(),
    };
    const nextCaptions = [...current.slice(0, -1), updated];
    patchLiveSnapshot({
      captions: nextCaptions,
      preview: mergedText.trim(),
      previewRole: role === "system" ? liveSnapshot.previewRole : role,
    });
    return;
  }
  const nextEntry: LiveVoiceCaption = {
    id: `cap-${++captionCounter}`,
    role,
    text: trimmed,
    turnId,
    final: isFinal,
    timestampMs: Date.now(),
  };
  const nextCaptions = [...current, nextEntry].slice(-MAX_CAPTIONS);
  patchLiveSnapshot({
    captions: nextCaptions,
    preview: trimmed.trim(),
    previewRole: role === "system" ? liveSnapshot.previewRole : role,
  });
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

function postLiveVoiceStop(base: string, sessionId: string): void {
  void fetch(`${base}/api/speech/live/sessions/${encodeURIComponent(sessionId)}/stop`, {
    method: "POST",
    headers: authHeaders(),
  }).catch(() => {
    // The host also stops a session whose socket closes or never attaches.
  });
}

function detachMediaAndListeners(): void {
  stopMicStream(activeMicStream);
  activeMicStream = null;
  resetAllLiveVoiceMeters();
  activeEscapeCleanup?.();
  activeEscapeCleanup = null;
  activePageHideCleanup?.();
  activePageHideCleanup = null;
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
      activeDataChannel.onmessage = null;
      activeDataChannel.onopen = null;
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
}

/**
 * Bare Escape NEVER hangs up a docked call (so modals, find bars, and stop-turn keep working).
 * While Expanded, bare Escape smoothly collapses the Orb to Docked mode (or dismisses an error).
 */
function installLifecycleListeners(): void {
  if (typeof document !== "undefined") {
    activeEscapeCleanup?.();
    const onKeyDown = (event: KeyboardEvent) => {
      if (event.key !== "Escape" || isImeComposingEvent(event) || escapeOwnedAbove(event.target)) return;
      if (liveSnapshot.state === "error") {
        consumeEscape(event);
        dismissLiveVoiceError();
        return;
      }
      if (isLiveVoiceSessionActive() && liveSnapshot.presentation === "expanded") {
        consumeEscape(event);
        setLiveVoicePresentation("docked");
      }
    };
    document.addEventListener("keydown", onKeyDown, true);
    activeEscapeCleanup = () => document.removeEventListener("keydown", onKeyDown, true);
  }
  if (typeof window !== "undefined") {
    activePageHideCleanup?.();
    const onPageHide = () => {
      if (isLiveVoiceSessionActive() || activeMicStream !== null || activePeer !== null) {
        void stopLiveVoiceSession();
      }
    };
    window.addEventListener("pagehide", onPageHide);
    activePageHideCleanup = () => window.removeEventListener("pagehide", onPageHide);
  }
}

const heldWorkQueue = new LiveVoiceHeldWorkQueue();
let activeAnnouncementStartedAtMs = 0;

function flushHeldWorkNoticesIfQuiet(): void {
  if (!isLiveVoiceSessionActive() || liveSnapshot.state === "speaking" || liveSnapshot.vadActive) {
    return;
  }
  const levels = sampleLiveVoiceAudioLevels(liveSnapshot.muted);
  const next = heldWorkQueue.takeWhenLineIdle(levels.localMicQuietMs, true);
  if (!next) return;
  activeAnnouncementStartedAtMs = Date.now();
  pushLiveVoiceContextUpdate(`Background update: ${next.summary}`);
}

export function enqueueLiveVoiceWorkNotice(id: string, summary: string): void {
  if (!isLiveVoiceSessionActive()) return;
  heldWorkQueue.enqueue({ id, summary, createdAtMs: Date.now() });
  flushHeldWorkNoticesIfQuiet();
}

export async function approvePendingLiveVoiceTool(): Promise<void> {
  const pending = liveSnapshot.pendingToolConfirmation;
  if (!pending) return;
  patchLiveSnapshot({ pendingToolConfirmation: null });
  const result = workspaceBridge
    ? await workspaceBridge.dispatchConfirmedMessage(pending.threadId, pending.text)
    : { ok: false, error: "Workspace bridge unavailable." };
  if (result.ok) {
    appendOrUpdateCaption("system", `Sent to ${pending.threadTitle}: ${pending.text}`, liveSnapshot.turnId, true);
    sendByokToolOutput(activeDataChannel, pending.callId, JSON.stringify({ ok: true, sent: true, threadId: pending.threadId }));
  } else {
    sendByokToolOutput(
      activeDataChannel,
      pending.callId,
      JSON.stringify({ ok: false, error: result.error ?? "Failed to dispatch message." }),
    );
  }
}

export function declinePendingLiveVoiceTool(): void {
  const pending = liveSnapshot.pendingToolConfirmation;
  if (!pending) return;
  patchLiveSnapshot({ pendingToolConfirmation: null });
  sendByokToolOutput(
    activeDataChannel,
    pending.callId,
    JSON.stringify({ ok: false, declined: true, reason: "User declined confirmation." }),
  );
}

/** Pushes a bounded mid-session workspace context update to the active BYOS WS or BYOK DataChannel. */
export function pushLiveVoiceContextUpdate(text: string): boolean {
  const trimmed = text.trim();
  if (!trimmed || !isLiveVoiceSessionActive()) return false;
  if (liveSnapshot.transport === "byok_realtime") {
    return sendByokDataChannelJson(activeDataChannel, {
      type: "conversation.item.create",
      item: {
        type: "message",
        role: "user",
        content: [
          {
            type: "input_text",
            text: wrapUntrustedWorkspaceContext(trimmed, 4_096),
          },
        ],
      },
    });
  }
  if (activeSocket && activeSocket.readyState === WebSocket.OPEN) {
    try {
      activeSocket.send(JSON.stringify({ type: "append_context", text: trimmed }));
      return true;
    } catch {
      return false;
    }
  }
  return false;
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
      cutAssistantOutputWithRamp(activeAudioElement);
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
      if (event.state === "speaking") restoreAssistantOutput(activeAudioElement);
      if (event.state === "listening" && liveSnapshot.transport === "composable_pipeline") {
        updateLiveVoiceAudioLevels(0, 0);
      }
      patchLiveSnapshot({ state: event.state, turnId: event.turnId });
      if (event.state === "listening") flushHeldWorkNoticesIfQuiet();
      break;
    }
    case "vad": {
      if (!turnGuard.shouldAccept(event.turnId)) return;
      const speaking = event.event === "speech_start";
      if (speaking && liveSnapshot.state === "speaking") {
        duckAssistantOutput(activeAudioElement);
      } else if (!speaking) {
        restoreAssistantOutput(activeAudioElement);
      }
      if (liveSnapshot.transport === "composable_pipeline") {
        updateLiveVoiceAudioLevels(speaking ? 0.42 : 0, liveSnapshot.state === "speaking" ? 0.35 : 0);
      }
      patchLiveSnapshot({ vadActive: speaking });
      if (!speaking) flushHeldWorkNoticesIfQuiet();
      break;
    }
    case "transcript_delta": {
      if (!turnGuard.shouldAccept(event.turnId)) return;
      const role = event.role === "assistant" ? "assistant" : "user";
      if (role === "assistant" && liveSnapshot.state !== "speaking") {
        patchLiveSnapshot({ state: "speaking" });
      }
      // Strictly keep spoken text in the Live Voice Orb caption stream, never the text composer.
      appendOrUpdateCaption(role, event.delta, event.turnId, false);
      break;
    }
    case "transcript_done": {
      if (!turnGuard.shouldAccept(event.turnId)) return;
      const text = event.text.trim();
      const role = event.role === "assistant" ? "assistant" : "user";
      if (text) {
        appendOrUpdateCaption(role, text, event.turnId, true);
      }
      if (role === "assistant") {
        patchLiveSnapshot({ state: "listening" });
      }
      break;
    }
    case "error": {
      const { scopeKey, mode, transport, contextLabel, activeThreadId, activeBotId, botName } = liveSnapshot;
      void stopLiveVoiceSession();
      setLiveSnapshot({
        ...IDLE_SNAPSHOT,
        scopeKey,
        mode,
        transport,
        contextLabel,
        activeThreadId,
        activeBotId,
        botName,
        state: "error",
        error: event.message,
      });
      installLifecycleListeners();
      break;
    }
    case "closed": {
      void stopLiveVoiceSession();
      break;
    }
    default:
      break;
  }
}

export async function startLiveVoiceSession(input: StartLiveVoiceInput): Promise<void> {
  // Mutual exclusion with Dictation: cancel any active dictation capture before claiming the mic.
  cancelActiveDictation();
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
      contextLabel: input.contextLabel ?? null,
      activeThreadId: input.threadId ?? null,
      activeBotId: input.botId ?? null,
      botName: input.botName ?? null,
      state: "error",
      error: "Host offline",
    });
    installLifecycleListeners();
    return;
  }

  const dictationPrefs = readVoicePreferences();
  const prefs = readLiveVoicePreferences();
  if (getLiveVoiceCapabilitiesSnapshot().phase === "idle") {
    await refreshLiveVoiceCapabilities();
    if (gen !== activeGeneration) return;
  }
  const latestCaps = getLiveVoiceCapabilitiesSnapshot();
  const caps = latestCaps.phase === "loaded" ? latestCaps.capabilities : null;
  const transport = resolvePreferredLiveTransport(prefs.liveTransport, caps);
  turnGuard.reset(1);

  const contextSource = workspaceBridge?.getContextSource({
    mode: input.mode,
    threadId: input.threadId ?? null,
    botId: input.botId ?? null,
    botName: input.botName ?? null,
  });
  const initialItems = contextSource ? buildLiveVoiceInitialItems(contextSource) : [];

  setLiveSnapshot({
    ...IDLE_SNAPSHOT,
    scopeKey: input.scopeKey,
    mode: input.mode,
    transport,
    state: "connecting",
    presentation: input.initialPresentation ?? "expanded",
    turnId: 1,
    startedAtMs: Date.now(),
    contextLabel: input.contextLabel ?? input.botName ?? null,
    activeThreadId: input.threadId ?? null,
    activeBotId: input.botId ?? null,
    botName: input.botName ?? null,
  });
  installLifecycleListeners();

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
        if (transport === "byok_realtime") {
          // Attach DataChannel listeners BEFORE setRemoteDescription so open/events never race.
          wireByokDataChannel(created.dataChannel, input.mode, initialItems, {
            isCurrent: () => gen === activeGeneration,
            getState: () => liveSnapshot,
            getAudioElement: () => activeAudioElement,
            getContextSource: (ctxInput) => workspaceBridge?.getContextSource(ctxInput) ?? null,
            patchState: (patch) => patchLiveSnapshot(patch),
            appendCaption: (role, text, turnId, done, appendDelta) =>
              appendOrUpdateCaption(role, text, turnId, done, appendDelta),
            onEndCallRequested: () => {
              void stopLiveVoiceSession();
            },
            onResponseDone: () => {
              if (heldWorkQueue.inFlight !== null) {
                heldWorkQueue.settleInFlight(Math.max(1, Date.now() - activeAnnouncementStartedAtMs));
              }
              flushHeldWorkNoticesIfQuiet();
            },
          });
        }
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
      ...(initialItems.length > 0 ? { initialItems } : {}),
    };

    const response = await fetch(`${base}/api/speech/live/sessions`, {
      method: "POST",
      headers: authHeaders(),
      body: JSON.stringify(startBody),
    });
    if (gen !== activeGeneration) {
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
      if (gen !== activeGeneration) {
        abandonStarted();
        return;
      }
    }

    patchLiveSnapshot({
      sessionId: started.sessionId,
      mode: started.mode,
      transport: started.transport,
      state: started.state,
      turnId: started.turnId,
    });

    const authQuery = await fetchWsAuthQuery(base, hostAuthToken());
    if (gen !== activeGeneration) {
      abandonStarted();
      return;
    }
    startedSessionId = null;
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
      if (gen === activeGeneration && liveSnapshot.sessionId === started.sessionId) {
        void stopLiveVoiceSession();
      }
    };

    if (started.transport === "composable_pipeline" && voiceCaptureSupported()) {
      const captured = await startVoiceCapture({
        maxSeconds: 300,
        isCurrent: () => gen === activeGeneration,
        onLimit: () => {
          if (gen === activeGeneration) void stopLiveVoiceSession();
        },
        onNoInput: () => {},
        onSamples: (samples, sampleRate) => {
          if (gen !== activeGeneration || socket.readyState !== WebSocket.OPEN) return;
          pushPcmSamplesLevel(samples, liveSnapshot.muted);
          if (liveSnapshot.muted) return;
          const enc =
            activeEncoder ??
            new StreamingPcmEncoder(
              sampleRate,
              (frame) => {
                if (socket.readyState === WebSocket.OPEN) socket.send(frame);
              },
              100,
            );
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
      contextLabel: input.contextLabel ?? input.botName ?? null,
      activeThreadId: input.threadId ?? null,
      activeBotId: input.botId ?? null,
      botName: input.botName ?? null,
      state: "error",
      error: err instanceof Error ? err.message : String(err),
    });
    installLifecycleListeners();
  }
}

export async function triggerLiveVoiceBargeIn(reason = "user_interrupt"): Promise<void> {
  const current = liveSnapshot;
  if (!current.sessionId) return;
  const local = turnGuard.bargeIn();
  if (heldWorkQueue.inFlight !== null) {
    const playedMs = Math.max(0, Date.now() - activeAnnouncementStartedAtMs);
    heldWorkQueue.settleInFlight(playedMs);
  }
  cutAssistantOutputWithRamp(activeAudioElement);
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
  heldWorkQueue.clear();
  updateLiveVoiceAudioLevels(0, 0);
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

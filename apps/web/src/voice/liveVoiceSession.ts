// External store and runtime controller of a Live call ("Thread Live" and "Bot Live").
// Uses useSyncExternalStore and imperative lifecycle cleanup (zero React useEffect hooks).
// Spoken words live in the Live timeline (liveVoiceTimeline.ts) and never enter a text composer draft.
// One call can span several host sessions: a reconnect or a target change starts a new session and keeps what
// was said on screen. A call never vanishes by itself: it ends in the ended view or in an error with a cause.
import { useSyncExternalStore } from "react";
// The session names liveVoiceOrb keys in the cards and notices it produces, so their strings load with it.
import "../i18n/groups/liveVoiceOrb.ts";
import type {
  LiveV2Transport,
  LiveVoiceMode,
  LiveVoiceServerEvent,
  LiveVoiceSessionStartRequest,
  LiveVoiceSessionStartResponse,
  LiveVoiceTransportKind,
} from "@goat2/contracts-rs";
import { adaptLegacyLiveEvent } from "@goat2/client/live-transcript";
import { hostHttpBase } from "../host/hostHttpBase.ts";
import { consumeEscape, escapeOwnedAbove } from "../ui-state/escapeStack.ts";
import { isImeComposingEvent } from "../ui-state/ime.ts";
import type { VoiceCapture } from "./voiceCapture.ts";
import { readVoicePreferences, voiceLocale } from "./voicePreferences.ts";
import { readLiveVoicePreferences } from "./liveVoicePreferences.ts";
import {
  cancelActiveDictation,
  getLiveVoiceSnapshotOrNull,
  isLiveVoiceSessionActive,
  setLiveVoicePresentation,
  setLiveVoiceSnapshot,
  subscribeLiveVoiceSnapshot,
  type LiveVoiceUiSnapshot,
  type StartLiveVoiceInput,
} from "./liveVoiceStore.ts";
export {
  isLiveVoiceSessionActive,
  registerDictationCanceller,
  setLiveVoicePresentation,
  subscribeLiveVoiceSnapshot,
  type LiveVoiceUiSnapshot,
  type StartLiveVoiceInput,
} from "./liveVoiceStore.ts";
import {
  awaitLiveVoiceCapabilities,
  cancelBrowserSpeechPlayback,
  fetchLiveVoiceWsAuthQuery,
  liveVoiceAuthHeaders,
  liveVoiceSessionsPath,
  liveV2DescriptorOf,
  openLiveVoiceSocket,
  postLiveVoiceBargeIn,
  postLiveVoiceStart,
  postLiveVoiceStop,
  LiveVoiceTurnGuard,
  registerLiveVoiceEndpointResetHook,
  resolvePreferredLiveTransport,
} from "./liveVoiceCapabilities.ts";
import {
  adoptAssistantAudioElement,
  cutAssistantOutputWithRamp,
  duckAssistantOutput,
  resetAllLiveVoiceMeters,
  restoreAssistantOutput,
  resumeAssistantOutput,
  sampleLiveVoiceAudioLevels,
  setAssistantSpeakerMuted,
  updateLiveVoiceAudioLevels,
} from "./liveVoiceAudioMeter.ts";
import { livePlayout } from "./liveVoicePlayback.ts";
import { startLivePcmCapture, type LivePcmPlayer } from "./liveVoicePcm.ts";
import {
  buildLiveVoiceInitialItems,
  dispatchConfirmedLiveVoiceMessage,
  resolveLiveVoiceContextSource,
  wrapUntrustedWorkspaceContext,
} from "./liveVoiceContext.ts";
export { registerLiveVoiceWorkspaceBridge, type LiveVoiceWorkspaceBridge } from "./liveVoiceContext.ts";
import {
  createLiveWebRtcOffer,
  createLiveToolApprovals,
  sendByokDataChannelJson,
  stopMediaStream,
  wireByokDataChannel,
  type ByokChannelHandle,
} from "./liveVoiceByokChannel.ts";
import { createHeldWorkNotifier, isOutsideLiveTextField, LIVE_VOICE_IDLE_SNAPSHOT, liveVoiceCallIdentity, liveVoiceInputOf, resolveLiveVoiceKey } from "./liveVoiceStateMachine.ts";
import {
  causeFromHttpStatus, causeFromV1ClosedReason, causeFromV1ErrorCode, causeFromV2Status, failureFromStartError,
  LIVE_CAPTURE_LIMIT_SECONDS, LIVE_RECONNECT_WINDOW_MS, LiveVoiceStartError, mayAutoReconnect, type LiveVoiceErrorCause,
} from "./liveVoiceRecovery.ts";
import {
  addLiveMarker, dispatchLiveTimeline, endLiveTimeline, getLiveActivity, getLiveTimeline,
  getLiveTimelineItems, liveTimelineNow, resetLiveTimeline, rolloverLiveTimeline, upsertLiveActivity,
} from "./liveVoiceTimeline.ts";
import {
  applyLiveV2Effect,
  connectLiveV2,
  LiveV2ProviderQueue,
  liveV1KindForV2,
  liveV2TargetRef,
  pickLiveV2Transport,
  type LiveV2Channel,
  type LiveV2Effect,
} from "./liveVoiceV2.ts";

registerLiveVoiceEndpointResetHook(() => {
  // Endpoint changed: tear down any active/connecting Live Voice call immediately.
  if (getLiveVoiceSnapshot().state !== "idle" || activeMicStream !== null || activePeer !== null) {
    void stopLiveVoiceSession();
  }
});

const IDLE_SNAPSHOT = LIVE_VOICE_IDLE_SNAPSHOT;

export function getLiveVoiceSnapshot(): LiveVoiceUiSnapshot {
  return getLiveVoiceSnapshotOrNull() ?? IDLE_SNAPSHOT;
}

export function useLiveVoiceSnapshot(): LiveVoiceUiSnapshot {
  return useSyncExternalStore(subscribeLiveVoiceSnapshot, getLiveVoiceSnapshot, () => IDLE_SNAPSHOT);
}

function patchLiveVoiceSnapshot(patch: Partial<LiveVoiceUiSnapshot>): void {
  setLiveVoiceSnapshot({ ...getLiveVoiceSnapshot(), ...patch });
}

const turnGuard = new LiveVoiceTurnGuard();
let activeGeneration = 0;
let callSerial = 0;
let typedSerial = 0;
/** The target of the running call, for a reconnect or "Call again". */
let lastInput: StartLiveVoiceInput | null = null;
let activeSocket: WebSocket | null = null;
let activePeer: RTCPeerConnection | null = null;
let activeDataChannel: RTCDataChannel | null = null;
let activeByok: ByokChannelHandle | null = null;
let activeV2: LiveV2Channel | null = null;
let activePcm: LivePcmPlayer | null = null;
let activeCapture: VoiceCapture | null = null;
let activeAudioElement: HTMLAudioElement | null = null;
let activeMicStream: MediaStream | null = null;
let activeEscapeCleanup: (() => void) | null = null;
let activePageHideCleanup: (() => void) | null = null;
/** The person's mute choice. It belongs to the call, not to one session's tracks, so a reconnect keeps it. */
let micMuted = false;
/** A closed or error event already ended this session: the socket closing after it is not a drop to recover. */
let terminalLatched = false;
let reconnectAttempts = 0;
/** Counts moves of the bound thread inside one session (follow mode). */
let bindingSerial = 0;
let retryTimer: ReturnType<typeof setTimeout> | null = null;
const providerQueue = new LiveV2ProviderQueue();
let reconnectTimer: ReturnType<typeof setTimeout> | null = null;
/** When a host session was last let go; the host may hold its microphone for a moment longer. */
let releasedAtMs = 0;

/** Closes the panel of a failed or ended call. */
export function dismissLiveVoiceError(): void {
  if (["error", "closed"].includes(getLiveVoiceSnapshot().state)) void stopLiveVoiceSession();
}

/** The bound thread was renamed: the header shows its current title. */
export function updateLiveVoiceContextMeta(meta: { readonly contextLabel: string | null }): void {
  if (isLiveVoiceSessionActive()) patchLiveVoiceSnapshot({ contextLabel: meta.contextLabel });
}

/**
 * Follow mode: the person opened another thread, so the call looks at that thread from now on. The binding
 * moves by thread id (two threads may share a title), approvals proposed for the old thread are declined, and
 * the change is written into the transcript.
 */
export function followLiveVoiceThread(threadId: string, label: string | null): boolean {
  const snap = getLiveVoiceSnapshot();
  if (!isLiveVoiceSessionActive(snap) || snap.mode !== "thread_live" || snap.targetMode !== "follow") return false;
  if (snap.activeThreadId === threadId) return false;
  approvals.declineAll();
  bindingSerial += 1;
  const targetRef = liveV2TargetRef("thread_live", threadId, null);
  // The screen must not name a target the host is not bound to: a session that is still connecting (its start
  // names the old thread), a v2 host that cannot be told, and Gemini (the host ends it on a move) all restart.
  const movable = snap.state !== "connecting" && snap.v2Transport !== "gemini_pcm";
  // On v2 the channel holds every control until the host acknowledges the new scope revision.
  const told = movable && (snap.protocol === 1 || (activeV2 !== null && targetRef !== null && activeV2.selectScope(targetRef)));
  if (!told) {
    void switchLiveVoiceTarget({ scopeKey: threadId, mode: "thread_live", threadId, contextLabel: label ?? undefined, targetMode: "follow" });
    return true;
  }
  if (activeV2?.switching) watchScopeSwitch(activeV2);
  patchLiveVoiceSnapshot({ activeThreadId: threadId, contextLabel: label ?? snap.contextLabel });
  addLiveMarker("target_changed", label ?? undefined);
  return true;
}

/** The host answers a move within its own 10 s resolve bound (v2.rs RPC_TIMEOUT); this one waits a little longer. */
const SCOPE_SWITCH_TIMEOUT_MS = 12_000;
let scopeSwitchTimer: ReturnType<typeof setTimeout> | null = null;

function watchScopeSwitch(channel: LiveV2Channel): void {
  if (scopeSwitchTimer !== null) clearTimeout(scopeSwitchTimer);
  scopeSwitchTimer = setTimeout(() => {
    scopeSwitchTimer = null;
    if (activeV2 !== channel || !channel.switching) return;
    channel.abandonScopeSwitch();
    restartOnScreenTarget();
  }, SCOPE_SWITCH_TIMEOUT_MS);
}

/** The host is not bound to the target the screen names: a new session starts on it, and the transcript stays. */
function restartOnScreenTarget(): void {
  const snap = getLiveVoiceSnapshot();
  const input = liveVoiceInputOf(snap);
  if (input && isLiveVoiceSessionActive(snap)) void switchLiveVoiceTarget(input);
}

function applyMicMute(): void {
  for (const track of activeMicStream?.getAudioTracks() ?? []) track.enabled = !micMuted;
}

export function toggleLiveVoiceMute(): void {
  if (!isLiveVoiceSessionActive()) return;
  micMuted = !micMuted;
  applyMicMute();
  patchLiveVoiceSnapshot({ muted: micMuted, ...(micMuted ? { vadActive: false } : {}) });
}

/** The person's speaker switch. It outlives interrupts, reconnects and a replaced output. */
export function toggleLiveVoiceSpeakerMute(): void {
  const next = !getLiveVoiceSnapshot().speakerMuted;
  setAssistantSpeakerMuted(activeAudioElement, next);
  patchLiveVoiceSnapshot({ speakerMuted: next });
}

export function dismissLiveVoiceNotice(): void {
  if (getLiveVoiceSnapshot().noticeCause !== null) patchLiveVoiceSnapshot({ noticeCause: null });
}

export function setLiveVoiceTyping(typing: boolean): void {
  const snap = getLiveVoiceSnapshot();
  if (snap.typing === typing || (typing && !isLiveVoiceSessionActive(snap))) return;
  patchLiveVoiceSnapshot({ typing });
}

function removeLifecycleListeners(): void {
  activeEscapeCleanup?.();
  activeEscapeCleanup = null;
  activePageHideCleanup?.();
  activePageHideCleanup = null;
}

/** Releases everything one session holds. The call's own choices (mute, speaker mute, transcript) are not here. */
function detachSessionMedia(): void {
  if (reconnectTimer !== null) clearTimeout(reconnectTimer);
  if (retryTimer !== null) clearTimeout(retryTimer);
  if (scopeSwitchTimer !== null) clearTimeout(scopeSwitchTimer);
  reconnectTimer = retryTimer = scopeSwitchTimer = null;
  providerQueue.clear();
  stopMediaStream(activeMicStream);
  activeMicStream = null;
  resetAllLiveVoiceMeters();
  livePlayout.reset();
  activeCapture?.cancel();
  activeCapture = null;
  activeByok = null;
  releasedAtMs = Date.now();
  if (activeSocket) {
    try {
      if (activeSocket.readyState === WebSocket.OPEN) {
        if (activeV2) activeV2.control("stop", {});
        else activeSocket.send(JSON.stringify({ type: "stop" }));
      }
      activeSocket.close();
    } catch {
      // Closing anyway.
    }
    activeSocket = null;
  }
  activeV2 = null;
  activePcm?.close();
  activePcm = null;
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
 * Bare Escape NEVER hangs up a call (so modals, find bars, and stop-turn keep working). While the panel is
 * open, Escape collapses it to the pill; on a failed or ended call it closes the panel. In-call shortcuts
 * (Alt+M mute, Alt+. stop speaking, Alt+T type) live here, in the lazy chunk, and yield to text fields outside
 * the panel and to IME composition.
 */
function installLifecycleListeners(): void {
  if (typeof document !== "undefined") {
    activeEscapeCleanup?.();
    const onKeyDown = (event: KeyboardEvent) => {
      if (isImeComposingEvent(event)) return;
      const snap = getLiveVoiceSnapshot();
      const action = resolveLiveVoiceKey(
        event,
        {
          active: isLiveVoiceSessionActive(snap),
          terminalView: snap.state === "error" || (snap.state === "closed" && snap.endedAtMs !== null),
          expanded: snap.presentation === "expanded",
          typing: snap.typing,
          canType: snap.canType,
        },
        { inTextField: isOutsideLiveTextField(event.target), escapeOwned: event.key === "Escape" && escapeOwnedAbove(event.target) },
      );
      if (action === null) return;
      consumeEscape(event);
      if (action === "mute") toggleLiveVoiceMute();
      else if (action === "stop_speaking") void triggerLiveVoiceBargeIn("user_shortcut");
      else if (action === "close") dismissLiveVoiceError();
      else if (action === "exit_typing") setLiveVoiceTyping(false);
      else if (action === "collapse") setLiveVoicePresentation("docked");
      else {
        setLiveVoicePresentation("expanded");
        setLiveVoiceTyping(true);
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

const heldWork = createHeldWorkNotifier({
  lineQuiet: () => {
    const snap = getLiveVoiceSnapshot();
    return isLiveVoiceSessionActive(snap) && snap.state !== "speaking" && !snap.vadActive;
  },
  micQuietMs: () => sampleLiveVoiceAudioLevels(getLiveVoiceSnapshot().muted).localMicQuietMs,
  announce: (summary) => void pushLiveVoiceContextUpdate(`Background update: ${summary}`),
});

export function enqueueLiveVoiceWorkNotice(id: string, summary: string): void {
  if (isLiveVoiceSessionActive()) heldWork.enqueue(id, summary);
}

/** A sibling thread finished: one card in the transcript, and a spoken notice when the line is quiet. */
export function noteLiveVoiceThreadFinished(thread: { readonly id: string; readonly title: string; readonly status: string; readonly seq: number }): void {
  if (!isLiveVoiceSessionActive()) return;
  upsertLiveActivity("notice:" + thread.id + ":" + thread.seq, {
    activity: "notice",
    state: "done",
    title: { key: "liveVoiceOrb.cardNoticeFinished", params: { thread: thread.title } },
    target: { threadId: thread.id, title: thread.title },
  });
  enqueueLiveVoiceWorkNotice(`${thread.id}:${thread.seq}`, `Thread "${thread.title}" finished (${thread.status}).`);
}

const approvals = createLiveToolApprovals({
  generation: () => activeGeneration + ":" + bindingSerial,
  session: () => activeGeneration,
  channel: () => activeDataChannel,
  binding: () => (isLiveVoiceSessionActive() ? getLiveVoiceSnapshot() : null),
  dispatchMessage: dispatchConfirmedLiveVoiceMessage,
});

/** The person pressed the primary button of the approval card at this revision (client tools only; v2 jobs cannot be approved here yet). */
export const approveLiveVoiceActivity = (id: string, revision: number): Promise<void> => approvals.approve(id, revision);

/** The person declined on screen. A client tool is answered directly; a v2 job only while its card is still the current request. */
export function declineLiveVoiceActivity(id: string, expectedRevision?: number): void {
  if (approvals.decline(id)) return;
  const item = getLiveActivity(id);
  if (!activeV2 || !item || item.state !== "needs_approval" || !item.requestId || !item.actions?.includes("decline")) return;
  if (expectedRevision !== undefined && item.revision !== expectedRevision) return;
  activeV2.control("decide", { requestId: item.requestId, approve: false });
}

/** v2: asks the host to cancel a job the card offers to cancel. */
export function cancelLiveVoiceActivity(id: string): void {
  const item = getLiveActivity(id);
  if (activeV2 && item?.actions?.includes("cancel")) activeV2.control("cancel_job", { jobId: id });
}

/** Pushes a bounded mid-session workspace context update to the active BYOS WS or BYOK DataChannel. */
export function pushLiveVoiceContextUpdate(text: string): boolean {
  const trimmed = text.trim();
  if (!trimmed || !isLiveVoiceSessionActive() || activeV2) return false;
  if (getLiveVoiceSnapshot().transport === "byok_realtime") {
    return sendByokDataChannelJson(activeDataChannel, {
      type: "conversation.item.create",
      item: {
        type: "message",
        role: "user",
        content: [{ type: "input_text", text: wrapUntrustedWorkspaceContext(trimmed, 4_096) }],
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

/**
 * Typed text into the live conversation. It is the person's own message (never wrapped as workspace context)
 * and is possible only where the session can take it: a v2 session that accepted canType, or the OpenAI key route.
 */
export function sendLiveVoiceTypedInput(raw: string): boolean {
  const text = raw.trim().slice(0, 4_000);
  const snap = getLiveVoiceSnapshot();
  if (!text || !isLiveVoiceSessionActive(snap) || !snap.canType) return false;
  // v2: the host records every message, so typed text never falls through to the provider's own open channel.
  if (snap.protocol === 2) return activeV2 !== null && activeV2.control("typed_input", { text });
  if (!activeByok?.sendTypedInput(text)) return false;
  typedSerial += 1;
  dispatchLiveTimeline({ kind: "transcript", role: "user", itemId: "typed-" + typedSerial, mode: "final", sourceKind: "text", text, atMs: liveTimelineNow() });
  return true;
}

/** Output that was cut plays again only once the transcript accepted a reply after a real boundary. */
function resumeOutputIfUnblocked(generation?: string): void {
  if (getLiveTimeline().awaitingBoundary) return;
  resumeAssistantOutput(activeAudioElement, generation);
  if (getLiveVoiceSnapshot().replyPaused) patchLiveVoiceSnapshot({ replyPaused: false });
}

function handleServerEvent(event: LiveVoiceServerEvent, gen: number): void {
  if (gen !== activeGeneration) return;
  const snap = getLiveVoiceSnapshot();
  const transport = snap.transport ?? "unknown";
  const feed = () => {
    const adapted = adaptLegacyLiveEvent(transport, event, liveTimelineNow());
    const before = getLiveTimeline();
    return adapted ? dispatchLiveTimeline(adapted) !== before : false;
  };
  switch (event.type) {
    case "ready": {
      turnGuard.sync(event.turnId);
      patchLiveVoiceSnapshot({ state: event.state, turnId: turnGuard.activeTurnId });
      break;
    }
    case "barge_in_ack": {
      turnGuard.sync(event.activeTurnId);
      cutAssistantOutputWithRamp(activeAudioElement);
      cancelBrowserSpeechPlayback();
      feed();
      patchLiveVoiceSnapshot({ state: "interrupted", turnId: turnGuard.activeTurnId, lastBargeInTurnId: event.cancelledTurnId, interruptedAtMs: Date.now() });
      break;
    }
    case "turn_started": {
      turnGuard.sync(event.turnId);
      feed();
      patchLiveVoiceSnapshot({ turnId: turnGuard.activeTurnId });
      break;
    }
    case "state_changed": {
      if (!turnGuard.shouldAccept(event.turnId)) return;
      if (event.state === "speaking") resumeOutputIfUnblocked();
      if (event.state === "listening" && snap.transport === "composable_pipeline") {
        updateLiveVoiceAudioLevels(0, 0);
      }
      patchLiveVoiceSnapshot({ state: event.state, turnId: event.turnId });
      if (event.state === "listening") heldWork.flushIfQuiet();
      break;
    }
    case "vad": {
      if (!turnGuard.shouldAccept(event.turnId)) return;
      const speaking = event.event === "speech_start";
      if (speaking && snap.state === "speaking") {
        duckAssistantOutput(activeAudioElement);
      } else if (!speaking) {
        // Noise or a short word: a dip is released. A confirmed cut is not.
        restoreAssistantOutput(activeAudioElement);
      }
      if (snap.transport === "composable_pipeline") {
        updateLiveVoiceAudioLevels(speaking ? 0.42 : 0, snap.state === "speaking" ? 0.35 : 0);
      }
      feed();
      patchLiveVoiceSnapshot({ vadActive: speaking });
      if (!speaking) heldWork.flushIfQuiet();
      break;
    }
    case "transcript_delta":
    case "assistant_text_delta":
    case "transcript_done": {
      if (!turnGuard.shouldAccept(event.turnId)) return;
      const assistant = event.type === "assistant_text_delta" || event.role === "assistant";
      // Spoken text goes to the Live timeline only, never to a text composer.
      const accepted = feed();
      if (event.type === "transcript_done") {
        if (assistant) patchLiveVoiceSnapshot({ state: "listening" });
        // The person finished a new utterance while the transport still has not shown where the cancelled
        // reply ends: the next reply cannot be told from its tail, so say so instead of staying silent.
        else if (getLiveTimeline().awaitingBoundary) patchLiveVoiceSnapshot({ replyPaused: true });
        break;
      }
      if (assistant && accepted) {
        resumeOutputIfUnblocked();
        if (snap.state !== "speaking") patchLiveVoiceSnapshot({ state: "speaking" });
      }
      break;
    }
    case "error": {
      terminalLatched = true;
      failLiveVoiceCall(causeFromV1ErrorCode(event.code), event.message);
      break;
    }
    case "closed": {
      terminalLatched = true;
      failLiveVoiceCall(causeFromV1ClosedReason(event.reason), event.reason);
      break;
    }
    default:
      break;
  }
}

const pcmGeneration = { current: "g0" };

function handleV2Effect(effect: LiveV2Effect): void {
  applyLiveV2Effect(effect, {
    patch: patchLiveVoiceSnapshot,
    audio: () => activeAudioElement,
    pcm: () => activePcm,
    channel: () => activeV2,
    generation: pcmGeneration,
    onIdle: heldWork.flushIfQuiet,
    onTerminal: (status, closed) => {
      terminalLatched = true;
      if (closed && status.code === "user_end") void endLiveVoiceCall();
      else failLiveVoiceCall(causeFromV2Status(status), null, status.retryAfterMs);
    },
    onScopeRefused: restartOnScreenTarget,
  });
}

/** The call cannot go on. The panel stays, with the cause, the way forward, and what was said so far. */
function failLiveVoiceCall(cause: LiveVoiceErrorCause, detail: string | null, retryAfterMs?: number): void {
  const snap = getLiveVoiceSnapshot();
  const base = hostHttpBase();
  activeGeneration += 1;
  approvals.declineAll();
  detachSessionMedia();
  heldWork.clear();
  updateLiveVoiceAudioLevels(0, 0);
  if (base && snap.sessionId) void postLiveVoiceStop(base, snap.sessionId, snap.protocol);
  endLiveTimeline();
  // The host may ask to wait before the next attempt; the retry actions stay off until then.
  const wait = retryAfterMs !== undefined && retryAfterMs > 0;
  setLiveVoiceSnapshot({ ...IDLE_SNAPSHOT, ...liveVoiceCallIdentity(snap), state: "error", errorCause: cause, error: detail, retryAtMs: wait ? Date.now() + retryAfterMs : null });
  if (wait) retryTimer = setTimeout(() => getLiveVoiceSnapshot().retryAtMs !== null && patchLiveVoiceSnapshot({ retryAtMs: null }), retryAfterMs);
  installLifecycleListeners();
}

async function startPcmCapture(gen: number, send: (frame: Uint8Array) => void, maxSeconds: number, limited: boolean): Promise<void> {
  const captured = await startLivePcmCapture({
    maxSeconds,
    isCurrent: () => gen === activeGeneration,
    isMuted: () => micMuted,
    send,
    onLimit: () => {
      terminalLatched = true;
      failLiveVoiceCall("limit", null);
    },
  });
  if (!captured) return;
  activeCapture = captured;
  if (limited) patchLiveVoiceSnapshot({ limitAtMs: Date.now() + maxSeconds * 1_000 });
}

function wireByok(gen: number, channel: RTCDataChannel, mode: LiveVoiceMode, initialItems: ReturnType<typeof buildLiveVoiceInitialItems>, v2: boolean): void {
  // Attach DataChannel listeners BEFORE setRemoteDescription so open/events never race.
  activeByok = wireByokDataChannel(channel, mode, initialItems, {
    isCurrent: () => gen === activeGeneration,
    getState: () => getLiveVoiceSnapshot(),
    getAudioElement: () => activeAudioElement,
    getContextSource: (ctxInput) => resolveLiveVoiceContextSource(ctxInput),
    patchState: (patch) => patchLiveVoiceSnapshot(patch),
    now: liveTimelineNow,
    timeline: (event) => {
      dispatchLiveTimeline(event);
    },
    toolCard: approvals.show,
    onReplyCancelled: (replyId) => {
      cutAssistantOutputWithRamp(activeAudioElement, replyId);
      if (!v2) dispatchLiveTimeline({ kind: "barge_in", atMs: liveTimelineNow() });
      patchLiveVoiceSnapshot({ state: "interrupted", interruptedAtMs: Date.now() });
    },
    onReplyStarted: (replyId) => {
      resumeAssistantOutput(activeAudioElement, replyId);
    },
    onEndCallRequested: () => {
      void endLiveVoiceCall();
    },
    onResponseDone: heldWork.settle,
    ...(v2
      ? {
          forward: (event, settled) => providerQueue.send(activeV2, event, settled),
          targetRefFor: v2ProposalTarget,
        }
      : {}),
  });
}

/**
 * The target a v2 write proposal for this thread names, or null when the host would refuse it: the host takes a
 * proposal only for the target the session is bound to (Thread Live: the bound thread; Bot Live: the bot's own
 * chat, never another thread) and only when the session may propose work there.
 */
function v2ProposalTarget(threadId: string): string | null {
  const snap = getLiveVoiceSnapshot();
  const input = liveVoiceInputOf(snap);
  if (!input) return null;
  const bound = snap.mode === "bot_live" ? (snap.activeThreadId ?? botSessionThreadOf(snap.activeBotId)) : snap.activeThreadId;
  if (bound !== threadId) return null;
  const targetRef = v2TargetOf(input);
  if (targetRef === null) return null;
  // Until the host's socket is open the session's features are not on this page yet; the host decides then.
  return activeV2 === null || activeV2.canPropose(targetRef) ? targetRef : null;
}

async function openWebRtc(gen: number): Promise<string | undefined> {
  const devices = typeof navigator !== "undefined" ? navigator.mediaDevices : undefined;
  const created = await createLiveWebRtcOffer({
    isMuted: () => micMuted,
    openMicrophone: async () => (devices?.getUserMedia ? devices.getUserMedia({ audio: true }) : null),
    // The new output starts at the gain the call asks for: a muted speaker stays muted across a reconnect.
    onRemoteStream: (stream) => {
      if (typeof Audio !== "undefined") activeAudioElement = adoptAssistantAudioElement(new Audio(), stream);
    },
  });
  if (gen !== activeGeneration) {
    stopMediaStream(created?.media ?? null);
    created?.peer.close();
    return undefined;
  }
  if (!created) return undefined;
  activeMicStream = created.media;
  // The person may have muted while the microphone was opening: the tracks follow the current choice at once.
  applyMicMute();
  activePeer = created.peer;
  activeDataChannel = created.dataChannel;
  return created.sdpOffer;
}

async function connectV1(gen: number, base: string, input: StartLiveVoiceInput, transport: LiveVoiceTransportKind, prefsVoice: string, bargeIn: boolean): Promise<void> {
  const contextSource = resolveLiveVoiceContextSource({ mode: input.mode, threadId: input.threadId ?? null, botId: input.botId ?? null, botName: input.botName ?? null });
  const initialItems = contextSource ? buildLiveVoiceInitialItems(contextSource) : [];
  let startedSessionId: string | null = null;
  const abandonStarted = () => {
    if (startedSessionId !== null) void postLiveVoiceStop(base, startedSessionId, 1);
    startedSessionId = null;
  };
  try {
    let sdpOffer: string | undefined;
    if (transport === "codex_webrtc_v3_byos" || transport === "byok_realtime") {
      sdpOffer = await openWebRtc(gen);
      if (gen !== activeGeneration) return;
      if (transport === "byok_realtime" && activeDataChannel) wireByok(gen, activeDataChannel, input.mode, initialItems, false);
    }
    const startBody: LiveVoiceSessionStartRequest = {
      mode: input.mode,
      transport,
      ...(input.mode === "thread_live"
        ? { threadId: input.threadId ?? input.scopeKey }
        : { botId: input.botId ?? input.scopeKey }),
      voice: prefsVoice,
      locale: voiceLocale(readVoicePreferences()),
      vadEnabled: bargeIn,
      ...(sdpOffer !== undefined ? { sdpOffer } : {}),
      ...(transport === "byok_realtime" ? { byokProvider: "openai" as const } : {}),
      ...(initialItems.length > 0 ? { initialItems } : {}),
    };
    const response = await postLiveVoiceStart(base + liveVoiceSessionsPath(1), liveVoiceAuthHeaders(), JSON.stringify(startBody), { releasedAtMs, isCurrent: () => gen === activeGeneration });
    if (gen !== activeGeneration) {
      if (response.ok) {
        const late = (await response.json().catch(() => null)) as { sessionId?: unknown } | null;
        if (typeof late?.sessionId === "string") void postLiveVoiceStop(base, late.sessionId, 1);
      }
      return;
    }
    if (!response.ok) {
      const errBody = (await response.json().catch(() => null)) as { message?: unknown } | null;
      const detail = typeof errBody?.message === "string" && errBody.message.trim().length > 0 ? errBody.message : "HTTP " + response.status;
      throw new LiveVoiceStartError(causeFromHttpStatus(response.status), detail);
    }
    const started = (await response.json()) as LiveVoiceSessionStartResponse;
    startedSessionId = started.sessionId;
    if (gen !== activeGeneration) return abandonStarted();
    turnGuard.reset(started.turnId);
    if (activePeer && started.sdpAnswer) {
      await activePeer.setRemoteDescription({ type: "answer", sdp: started.sdpAnswer });
      if (gen !== activeGeneration) return abandonStarted();
    }
    patchLiveVoiceSnapshot({ sessionId: started.sessionId, mode: started.mode, transport: started.transport, turnId: started.turnId, canType: started.transport === "byok_realtime" });
    const authQuery = await fetchLiveVoiceWsAuthQuery(base);
    if (gen !== activeGeneration) return abandonStarted();
    startedSessionId = null;
    if (!authQuery) throw new LiveVoiceStartError("not_allowed", "Live voice could not authenticate its event socket.");
    // Connected means the event socket is open: a socket that never opens is a failed attempt.
    const socket = await openLiveVoiceSocket(base, `/ws/speech/live/${started.sessionId}`, authQuery);
    if (gen !== activeGeneration) return socket.close();
    activeSocket = socket;
    patchLiveVoiceSnapshot({ state: started.state });
    socket.onmessage = (msg: MessageEvent) => {
      if (gen !== activeGeneration || typeof msg.data !== "string") return;
      try {
        handleServerEvent(JSON.parse(msg.data) as LiveVoiceServerEvent, gen);
      } catch {
        // Ignore malformed event frames.
      }
    };
    socket.onclose = () => handleSocketClosed(gen);
    if (started.transport === "composable_pipeline") {
      await startPcmCapture(gen, (frame) => {
        if (socket.readyState === WebSocket.OPEN) socket.send(frame);
      }, LIVE_CAPTURE_LIMIT_SECONDS, true);
    }
  } catch (err) {
    abandonStarted();
    throw err;
  }
}

function connectV2(gen: number, base: string, input: StartLiveVoiceInput, transport: LiveV2Transport, voice: string): Promise<void> {
  return connectLiveV2({
    base,
    headers: liveVoiceAuthHeaders(),
    wsAuthQuery: () => fetchLiveVoiceWsAuthQuery(base),
    isCurrent: () => gen === activeGeneration,
    transport,
    targetRef: v2TargetOf(input),
    voice,
    locale: voiceLocale(readVoicePreferences()),
    openWebRtc: () => openWebRtc(gen),
    wireProviderChannel: () => {
      // On v2 the host seeds the bound thread's sanitized history into the provider session itself
      // (realtime/v2/startup.rs, byok.rs sideband): this page adds only its workspace header (the first item),
      // never the turns again, or the model would hear every turn twice.
      const source = resolveLiveVoiceContextSource({ mode: input.mode, threadId: input.threadId ?? null, botId: input.botId ?? null, botName: input.botName ?? null });
      if (activeDataChannel) wireByok(gen, activeDataChannel, input.mode, source ? buildLiveVoiceInitialItems(source).slice(0, 1) : [], true);
    },
    applyAnswer: async (sdp) => {
      await activePeer?.setRemoteDescription({ type: "answer", sdp });
    },
    onStarted: (started) => {
      // A fresh reducer bound to this session and epoch: a frame of any other session is refused from the first one.
      rolloverLiveTimeline({ sessionId: started.sessionId, epoch: started.epoch, scopeRevision: started.scopeRevision });
      patchLiveVoiceSnapshot({ sessionId: started.sessionId, protocol: 2 });
    },
    channel: { dispatch: dispatchLiveTimeline, getTimeline: getLiveTimeline, now: liveTimelineNow, onEffect: handleV2Effect },
    onSocketClosed: () => handleSocketClosed(gen),
    onSwitchedOff: () => {
      if (gen !== activeGeneration) return;
      terminalLatched = true;
      failLiveVoiceCall("transport_unavailable", null);
    },
    releasedAtMs,
    startCapture: (send, maxSeconds, limited) => startPcmCapture(gen, send, maxSeconds, limited),
    adopt: (session, pcm) => {
      activeSocket = session.socket;
      activeV2 = session.channel;
      patchLiveVoiceSnapshot({ state: "listening", canType: session.started.acceptedFeatures.canType }); // typing needs this channel
      providerQueue.flush(session.channel);
      activePcm = pcm;
      if (pcm) livePlayout.addSink((gain, ramp) => pcm.setGain(gain, ramp));
    },
    generation: pcmGeneration,
  });
}

/** The default session thread of a bot on this host, when the workspace has its profile. */
function botSessionThreadOf(botId: string | null | undefined): string | null {
  if (!botId) return null;
  const source = resolveLiveVoiceContextSource({ mode: "bot_live", threadId: null, botId, botName: null });
  return source?.client.getSnapshot().state.bots[botId]?.sessionThreadId ?? null;
}

/** A Bot Live call names its bot and, for a chat tab, that tab; a Thread Live call names its thread. */
const v2TargetOf = (input: StartLiveVoiceInput) =>
  input.mode === "bot_live"
    ? liveV2TargetRef("bot_live", input.threadId ?? null, input.botId ?? null, botSessionThreadOf(input.botId))
    : liveV2TargetRef(input.mode, input.threadId ?? input.scopeKey, null);

/** Connects one session of the call. The snapshot already says what the person sees (connecting, reconnecting, switching). */
async function connect(input: StartLiveVoiceInput, reason: "start" | "reconnect" | "switch"): Promise<void> {
  const gen = ++activeGeneration;
  terminalLatched = false;
  lastInput = input;
  installLifecycleListeners();
  const base = hostHttpBase();
  if (!base) return failLiveVoiceCall("host_offline", null);
  let transport: LiveVoiceTransportKind = "composable_pipeline";
  try {
    const prefs = readLiveVoicePreferences();
    const latest = await awaitLiveVoiceCapabilities();
    if (gen !== activeGeneration) return;
    const caps = latest.phase === "loaded" ? latest.capabilities : null;
    // A target the v2 wire cannot name stays on v1.
    const v2Transport = v2TargetOf(input) === null ? null : pickLiveV2Transport(prefs.liveTransport, latest.phase === "loaded" ? liveV2DescriptorOf(latest) : null);
    // Gemini exists only on the v2 wire: a host that does not offer it gets no silent substitute.
    if (prefs.liveTransport === "gemini_live" && v2Transport !== "gemini_pcm") return failLiveVoiceCall("transport_unavailable", null);
    if (caps && !v2Transport && !caps.transports.some((entry) => entry.available)) {
      return failLiveVoiceCall("setup_needed", null);
    }
    transport = v2Transport ? liveV1KindForV2(v2Transport) : resolvePreferredLiveTransport(prefs.liveTransport, caps);
    turnGuard.reset(1);
    patchLiveVoiceSnapshot({ transport, protocol: v2Transport ? 2 : 1, v2Transport });
    if (v2Transport) await connectV2(gen, base, input, v2Transport, prefs.liveVoice);
    else await connectV1(gen, base, input, transport, prefs.liveVoice, prefs.liveBargeInEnabled);
    if (gen !== activeGeneration) return;
    if (reconnectTimer !== null) {
      clearTimeout(reconnectTimer);
      reconnectTimer = null;
    }
    applyMicMute();
    patchLiveVoiceSnapshot({ reconnecting: false, switching: false, muted: micMuted });
    if (reason === "reconnect") addLiveMarker("reconnected");
    if (reason === "switch") addLiveMarker("target_changed", input.contextLabel ?? input.botName ?? undefined);
  } catch (err: unknown) {
    if (gen !== activeGeneration) return;
    const failure = failureFromStartError(err);
    // A session that will not come back within the reconnect window is a dropped call, whatever broke underneath.
    failLiveVoiceCall(reason === "reconnect" ? "disconnected" : failure.cause, failure.detail);
  }
}

export async function startLiveVoiceSession(input: StartLiveVoiceInput): Promise<void> {
  // Mutual exclusion with Dictation: cancel any active dictation capture before claiming the mic.
  cancelActiveDictation();
  if (getLiveVoiceSnapshot().state !== "idle" || activeMicStream !== null || activePeer !== null) {
    // The previous call is torn down synchronously; its stop request to the host is not awaited, so no other
    // start can slip in between and be overrun when that request returns.
    void stopLiveVoiceSession();
  }
  // A call the person starts is a new call: unmuted, speaker on, empty transcript.
  callSerial += 1;
  micMuted = false;
  reconnectAttempts = 0;
  livePlayout.reset({ clearSpeakerMute: true });
  resetLiveTimeline();
  setLiveVoiceSnapshot({
    ...IDLE_SNAPSHOT,
    scopeKey: input.scopeKey,
    mode: input.mode,
    state: "connecting",
    presentation: input.initialPresentation ?? "expanded",
    turnId: 1,
    startedAtMs: Date.now(),
    contextLabel: input.contextLabel ?? input.botName ?? null,
    activeThreadId: input.threadId ?? null,
    activeBotId: input.botId ?? null,
    botName: input.botName ?? null,
    callId: callSerial,
    targetMode: input.targetMode ?? (input.mode === "thread_live" ? "follow" : "pinned"),
  });
  await connect(input, "start");
}

/** A new session for the same call. What was said stays on screen; nothing said earlier is sent again. */
async function renewSession(input: StartLiveVoiceInput, reason: "reconnect" | "switch", patch: Partial<LiveVoiceUiSnapshot>): Promise<void> {
  const snap = getLiveVoiceSnapshot();
  const base = hostHttpBase();
  activeGeneration += 1;
  approvals.declineAll();
  detachSessionMedia();
  if (base && snap.sessionId) void postLiveVoiceStop(base, snap.sessionId, snap.protocol);
  rolloverLiveTimeline();
  setLiveVoiceSnapshot({
    ...IDLE_SNAPSHOT,
    ...liveVoiceCallIdentity(snap),
    presentation: snap.presentation,
    state: "connecting",
    muted: micMuted,
    turnId: 1,
    startedAtMs: snap.startedAtMs ?? Date.now(),
    ...patch,
  });
  await connect(input, reason);
}

function handleSocketClosed(gen: number): void {
  if (gen !== activeGeneration || terminalLatched) return;
  const snap = getLiveVoiceSnapshot();
  if (!isLiveVoiceSessionActive(snap)) return;
  const input = liveVoiceInputOf(snap) ?? lastInput;
  if (!input || !mayAutoReconnect({ terminal: terminalLatched, callActive: true, attempts: reconnectAttempts })) {
    terminalLatched = true;
    failLiveVoiceCall("disconnected", null);
    return;
  }
  reconnectAttempts += 1;
  void renewSession(input, "reconnect", { reconnecting: true });
  reconnectTimer = setTimeout(() => {
    reconnectTimer = null;
    if (getLiveVoiceSnapshot().reconnecting) failLiveVoiceCall("disconnected", null);
  }, LIVE_RECONNECT_WINDOW_MS);
}

/** The person asked to reconnect (after a drop, or when a reply stayed paused). Keeps the transcript. */
export async function reconnectLiveVoiceSession(): Promise<void> {
  const snap = getLiveVoiceSnapshot();
  const input = liveVoiceInputOf(snap) ?? lastInput;
  if (!input || snap.state === "idle" || snap.retryAtMs !== null) return;
  cancelActiveDictation();
  await renewSession(input, "reconnect", { reconnecting: true });
}

/** "Try again" and "Call again": a new call on the same target. */
export async function restartLiveVoiceCall(): Promise<void> {
  const snap = getLiveVoiceSnapshot();
  const input = liveVoiceInputOf(snap) ?? lastInput;
  if (input && snap.retryAtMs === null) await startLiveVoiceSession({ ...input, initialPresentation: "expanded" });
}

/** The person picked another target in the panel. The voice session restarts on it; the transcript stays. */
export async function switchLiveVoiceTarget(target: Pick<StartLiveVoiceInput, "scopeKey" | "mode" | "threadId" | "botId" | "botName" | "contextLabel" | "targetMode">): Promise<void> {
  const snap = getLiveVoiceSnapshot();
  if (!isLiveVoiceSessionActive(snap)) return;
  await renewSession(target, "switch", {
    switching: true,
    scopeKey: target.scopeKey,
    mode: target.mode,
    activeThreadId: target.threadId ?? null,
    activeBotId: target.botId ?? null,
    botName: target.botName ?? null,
    contextLabel: target.contextLabel ?? target.botName ?? null,
    targetMode: target.targetMode ?? "pinned",
  });
}

/** Stop speaking: cut the reply now and tell the transport. The call goes on. */
export async function triggerLiveVoiceBargeIn(reason = "user_interrupt"): Promise<void> {
  const current = getLiveVoiceSnapshot();
  if (!current.sessionId || !isLiveVoiceSessionActive(current)) return;
  heldWork.interrupt();
  if (activeV2) {
    const generation = getLiveTimeline().phase?.outputGeneration;
    activeByok?.cancelCurrentReply(); // OpenAI route: the reply lives in the provider's channel and is cancelled there too
    cutAssistantOutputWithRamp(activeAudioElement, generation);
    if (generation) {
      activePcm?.cut(generation);
      activeV2.control("interrupt", { outputGeneration: generation });
    }
    patchLiveVoiceSnapshot({ interruptedAtMs: Date.now() });
    return;
  }
  if (activeByok) {
    const replyId = activeByok.cancelCurrentReply();
    cutAssistantOutputWithRamp(activeAudioElement, replyId ?? undefined);
    dispatchLiveTimeline({ kind: "barge_in", atMs: liveTimelineNow() });
    patchLiveVoiceSnapshot({ state: "interrupted", interruptedAtMs: Date.now() });
    return;
  }
  const local = turnGuard.bargeIn();
  cutAssistantOutputWithRamp(activeAudioElement);
  // The cancelled turn is quarantined at once, so a tail the host stamps with the new turn id before its
  // acknowledgement arrives cannot open a new row.
  dispatchLiveTimeline({ kind: "barge_in", atMs: liveTimelineNow(), cancelledTurn: String(local.cancelledTurnId) });
  patchLiveVoiceSnapshot({ state: "interrupted", turnId: local.activeTurnId, lastBargeInTurnId: local.cancelledTurnId, interruptedAtMs: Date.now() });
  if (activeSocket && activeSocket.readyState === WebSocket.OPEN) {
    try {
      activeSocket.send(JSON.stringify({ type: "barge_in", expectedTurnId: local.cancelledTurnId, reason }));
      return;
    } catch {
      // Fallback to HTTP endpoint below.
    }
  }
  const base = hostHttpBase();
  const ack = base ? await postLiveVoiceBargeIn(base, current.sessionId, local.cancelledTurnId, reason) : null;
  if (!ack || getLiveVoiceSnapshot().sessionId !== current.sessionId) return;
  turnGuard.sync(ack.activeTurnId);
  patchLiveVoiceSnapshot({ state: ack.state, turnId: turnGuard.activeTurnId, lastBargeInTurnId: ack.cancelledTurnId });
}

/**
 * End. From the open panel the transcript stays on screen (ended view) until the person closes it; from the
 * pill, or with an empty transcript, the call closes at once. Approvals still waiting are declined.
 */
export async function endLiveVoiceCall(): Promise<void> {
  const snap = getLiveVoiceSnapshot();
  // With nothing said there is nothing to keep on screen: the call just closes.
  if (!isLiveVoiceSessionActive(snap) || snap.presentation === "docked" || getLiveTimelineItems().length === 0) return stopLiveVoiceSession();
  const base = hostHttpBase();
  activeGeneration += 1;
  terminalLatched = true;
  approvals.declineAll();
  detachSessionMedia();
  heldWork.clear();
  updateLiveVoiceAudioLevels(0, 0);
  endLiveTimeline();
  setLiveVoiceSnapshot({ ...IDLE_SNAPSHOT, ...liveVoiceCallIdentity(snap), state: "closed", endedAtMs: Date.now() });
  installLifecycleListeners();
  if (base && snap.sessionId) void postLiveVoiceStop(base, snap.sessionId, snap.protocol);
}

/** Tears everything down and removes the Live UI. */
export async function stopLiveVoiceSession(): Promise<void> {
  const { sessionId, protocol } = getLiveVoiceSnapshot();
  activeGeneration += 1;
  terminalLatched = true;
  approvals.declineAll();
  detachSessionMedia();
  removeLifecycleListeners();
  heldWork.clear();
  updateLiveVoiceAudioLevels(0, 0);
  turnGuard.reset(1);
  micMuted = false;
  resetLiveTimeline();
  setLiveVoiceSnapshot(IDLE_SNAPSHOT);
  if (!sessionId) return;
  const base = hostHttpBase();
  if (!base) return;
  await postLiveVoiceStop(base, sessionId, protocol);
}

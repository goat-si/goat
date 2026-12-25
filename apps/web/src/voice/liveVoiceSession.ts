// External store and runtime controller of a Live call ("Thread Live" and "Bot Live").
// Uses useSyncExternalStore and imperative lifecycle cleanup (zero React useEffect hooks). Spoken words live
// in the Live timeline and never enter a text composer draft. One call can span several host sessions.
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
import { openLiveMicrophone, type VoiceCapture } from "./voiceCapture.ts";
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
  eventSocketAuthError,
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
  speakModularAssistantReply,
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
  type ByokChannelHandle,
} from "./liveVoiceByokChannel.ts";
import { createHeldWorkNotifier, isOutsideLiveTextField, LIVE_VOICE_IDLE_SNAPSHOT, liveVoiceCallIdentity, liveVoiceInputOf, resolveLiveVoiceKey } from "./liveVoiceStateMachine.ts";
import {
  causeFromHttpStatus, causeFromV1ClosedReason, causeFromV1ErrorCode, causeFromV2Status, failureFromStartError,
  LIVE_CAPTURE_LIMIT_SECONDS, LIVE_RECONNECT_WINDOW_MS, LiveVoiceStartError, mayAutoReconnect, type LiveVoiceErrorCause,
} from "./liveVoiceRecovery.ts";
import {
  addLiveMarker, dispatchLiveTimeline, endLiveTimeline, getLiveTimeline,
  getLiveTimelineItems, liveTimelineNow, resetLiveTimeline, rolloverLiveTimeline, upsertLiveActivity,
} from "./liveVoiceTimeline.ts";
import {
  applyLiveV2Effect, connectLiveV2, createLiveV2ScopeSwitchWatch, isLiveV2DirectRouteMissing,
  isLiveV2PinnedPcmTransport, liveV1KindForV2, pickLiveV2Transport, type LiveV2Channel, type LiveV2Effect,
} from "./liveVoiceV2.ts";
import { createLiveHostJobs } from "./liveVoiceHostJobs.ts";
import { LiveV2ProviderQueue } from "./liveVoiceV2ProviderQueue.ts";
import { liveTargetIsRemote, liveV2MoveTarget, liveV2ProposalTarget, liveV2TargetOf } from "./liveVoiceV2Binding.ts";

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
/** Set before the first call on the OpenAI Realtime channel is wired, and kept (openWebRtc). */
let wireByokDataChannel: typeof import("./liveVoiceByokEvents.ts").wireByokDataChannel | null = null;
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
  const targetRef = activeV2 ? liveV2MoveTarget(activeV2, threadId) : null;
  // The screen never names a target the host is not bound to: a connecting session, a move the host would not keep
  // (liveV2MoveTarget) and Gemini (ended on a move) restart. On v2 the channel holds controls until the host acknowledges.
  const movable = snap.state !== "connecting" && !isLiveV2PinnedPcmTransport(snap.v2Transport) && !(snap.transport !== "byok_realtime" && liveTargetIsRemote({ scopeKey: threadId, mode: "thread_live", threadId }));
  const told = movable && (snap.protocol === 1 || (activeV2 !== null && targetRef !== null && activeV2.selectScope(targetRef)));
  if (!told) {
    void switchLiveVoiceTarget({ scopeKey: threadId, mode: "thread_live", threadId, contextLabel: label ?? undefined, targetMode: "follow" });
    return true;
  }
  if (activeV2?.switching) scopeSwitchWatch.watch(activeV2);
  patchLiveVoiceSnapshot({ activeThreadId: threadId, contextLabel: label ?? snap.contextLabel });
  addLiveMarker("target_changed", label ?? undefined);
  return true;
}

/** The host is not bound to the target the screen names: a new session starts on it, and the transcript stays. */
function restartOnScreenTarget(): void {
  const input = liveVoiceInputOf(getLiveVoiceSnapshot());
  if (input && isLiveVoiceSessionActive()) void switchLiveVoiceTarget(input);
}
const scopeSwitchWatch = createLiveV2ScopeSwitchWatch(() => activeV2, restartOnScreenTarget);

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
  scopeSwitchWatch.clear();
  reconnectTimer = retryTimer = null;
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
  activeV2?.abandonScopeSwitch(); // what a move held is settled as lost, once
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

const hostJobs = createLiveHostJobs(() => activeV2);

/** The person pressed the primary button of the approval card at this revision. */
export const approveLiveVoiceActivity = (id: string, revision: number): Promise<void> => (hostJobs.approve(id, revision) ? Promise.resolve() : approvals.approve(id, revision));

/** The person declined on screen. A client tool is answered directly; a v2 job only while its card is still the current request. */
export function declineLiveVoiceActivity(id: string, expectedRevision?: number): void {
  if (!approvals.decline(id)) hostJobs.decline(id, expectedRevision);
}

/** v2: asks the host to cancel a job the card offers to cancel. */
export const cancelLiveVoiceActivity = (id: string): void => hostJobs.cancel(id);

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
export function sendLiveVoiceTypedInput(raw: string, shown?: string): boolean {
  const text = raw.trim().slice(0, 4_000);
  const snap = getLiveVoiceSnapshot();
  if (!text || !isLiveVoiceSessionActive(snap) || !snap.canType) return false;
  // v2: the host records every message as sent (a correction goes as the corrected words alone), never via the provider.
  if (snap.protocol === 2) return activeV2 !== null && activeV2.control("typed_input", { text: shown ?? text });
  if (!activeByok?.sendTypedInput(text)) return false;
  typedSerial += 1;
  dispatchLiveTimeline({ kind: "transcript", role: "user", itemId: "typed-" + typedSerial, mode: "final", sourceKind: "text", text: shown ?? text, atMs: liveTimelineNow() });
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
        if (assistant) { speakModularAssistantReply(snap, event.text); patchLiveVoiceSnapshot({ state: "listening" }); }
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

function teardownActiveSession(terminal: boolean): void {
  activeGeneration += 1;
  if (terminal) terminalLatched = true;
  approvals.declineAll();
  hostJobs.reset();
  detachSessionMedia();
  heldWork.clear();
  updateLiveVoiceAudioLevels(0, 0);
}

/** The call cannot go on. The panel stays, with the cause, the way forward, and what was said so far. */
function failLiveVoiceCall(cause: LiveVoiceErrorCause, detail: string | null, retryAfterMs?: number): void {
  const snap = getLiveVoiceSnapshot();
  const base = hostHttpBase();
  teardownActiveSession(false);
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
  activeByok = wireByokDataChannel!(channel, mode, initialItems, {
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
          targetRefFor: (threadId: string) => liveV2ProposalTarget(getLiveVoiceSnapshot(), activeV2, threadId),
        }
      : {}),
  });
}

async function openWebRtc(gen: number, providerEvents: boolean): Promise<string | undefined> {
  // Loads while the microphone opens. The channel is wired as soon as this returns, before the answer is applied.
  const wiring = providerEvents && !wireByokDataChannel ? import("./liveVoiceByokEvents.ts").then((m) => { wireByokDataChannel = m.wireByokDataChannel; }) : undefined;
  wiring?.catch(() => undefined); // reported below, once the microphone it would leave open is known
  const devices = typeof navigator !== "undefined" ? navigator.mediaDevices : undefined;
  const created = await createLiveWebRtcOffer({
    isMuted: () => micMuted,
    openMicrophone: async () => (devices?.getUserMedia ? openLiveMicrophone(devices) : null),
    // The new output starts at the gain the call asks for: a muted speaker stays muted across a reconnect.
    onRemoteStream: (stream) => {
      if (typeof Audio !== "undefined") activeAudioElement = adoptAssistantAudioElement(new Audio(), stream);
    },
    // The host may be out of reach too. A close that is not final waits for it, and onReattach looks at the peer again.
    onFailed: () => (gen === activeGeneration && activeSocket ? activeSocket.close(4000) : handleSocketClosed(gen)),
  });
  const discard = () => {
    stopMediaStream(created?.media ?? null);
    created?.peer.close();
  };
  try {
    await wiring;
  } catch (err) {
    discard();
    throw err;
  }
  if (gen !== activeGeneration) {
    discard();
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
      sdpOffer = await openWebRtc(gen, transport === "byok_realtime");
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
    if (!authQuery) throw eventSocketAuthError();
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
    targetRef: liveV2TargetOf(input),
    voice,
    locale: voiceLocale(readVoicePreferences()),
    openWebRtc: () => openWebRtc(gen, transport === "openai_webrtc"),
    wireProviderChannel: () => {
      // The host seeds the history and sets the instructions on v2 (v2/startup.rs, byok.rs, #6170): no items from here.
      if (activeDataChannel) wireByok(gen, activeDataChannel, input.mode, [], true);
    },
    applyAnswer: async (sdp) => {
      await activePeer?.setRemoteDescription({ type: "answer", sdp });
    },
    onStarted: (started) => {
      // A fresh reducer bound to this session and epoch: a frame of any other session is refused from the first one.
      rolloverLiveTimeline({ sessionId: started.sessionId, epoch: started.epoch, scopeRevision: started.scopeRevision });
      patchLiveVoiceSnapshot({ sessionId: started.sessionId, protocol: 2 });
    },
    channel: { dispatch: dispatchLiveTimeline, getTimeline: getLiveTimeline, now: liveTimelineNow, onEffect: handleV2Effect, onScopeSettled: () => activeV2 && providerQueue.flush(activeV2) },
    onSocketClosed: () => handleSocketClosed(gen),
    onReattach: (socket) => {
      if (socket) activeSocket = socket;
      // The host kept the session, but its audio path did not survive: only a new session can be heard.
      if (socket && activePeer?.connectionState === "failed") return handleSocketClosed(gen);
      hostJobs.reset();
      patchLiveVoiceSnapshot({ reconnecting: socket === null });
      if (socket && activeV2) providerQueue.flush(activeV2);
    },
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
    // A target the v2 wire cannot name stays on v1; one on another machine only on the key route (liveTargetIsRemote).
    const v2Transport = liveV2TargetOf(input) === null ? null : pickLiveV2Transport(prefs.liveTransport, latest.phase === "loaded" ? liveV2DescriptorOf(latest) : null);
    // Gemini and Grok exist only on the v2 wire: a host that does not offer them gets no silent substitute.
    if (isLiveV2DirectRouteMissing(prefs.liveTransport, v2Transport)) return failLiveVoiceCall(liveTargetIsRemote(input) ? "remote_machine" : "transport_unavailable", null);
    if (caps && !v2Transport && !caps.transports.some((entry) => entry.available)) {
      return failLiveVoiceCall("setup_needed", null);
    }
    transport = v2Transport ? liveV1KindForV2(v2Transport) : resolvePreferredLiveTransport(prefs.liveTransport, caps);
    if (!v2Transport && transport !== "byok_realtime" && liveTargetIsRemote(input)) return failLiveVoiceCall("remote_machine", null);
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
  teardownActiveSession(true);
  endLiveTimeline();
  setLiveVoiceSnapshot({ ...IDLE_SNAPSHOT, ...liveVoiceCallIdentity(snap), state: "closed", endedAtMs: Date.now() });
  installLifecycleListeners();
  if (base && snap.sessionId) void postLiveVoiceStop(base, snap.sessionId, snap.protocol);
}

/** Tears everything down and removes the Live UI. */
export async function stopLiveVoiceSession(): Promise<void> {
  const { sessionId, protocol } = getLiveVoiceSnapshot();
  teardownActiveSession(true);
  removeLifecycleListeners();
  turnGuard.reset(1);
  micMuted = false;
  resetLiveTimeline();
  setLiveVoiceSnapshot(IDLE_SNAPSHOT);
  if (!sessionId) return;
  const base = hostHttpBase();
  if (!base) return;
  await postLiveVoiceStop(base, sessionId, protocol);
}

// Ultra-thin Live Voice external state store for the entry chunk & composers.
// Keeps WebRTC, AudioWorklet, BYOK DataChannel, context extraction, IDLE snapshot shape,
// and Canvas Orb completely out of the entry and first-frame route bundles until Live Voice is activated.
import { useSyncExternalStore } from "react";
import type {
  LiveV2InputPhase,
  LiveV2OutputPhase,
  LiveV2Transport,
  LiveVoiceMode,
  LiveVoiceSessionState,
  LiveVoiceTransportKind,
} from "@goat2/contracts-rs";
import type { HostClient } from "../host/client.ts";
import type { LiveVoiceErrorCause } from "./liveVoiceRecovery.ts";
import type { LiveVoicePresentation } from "./liveVoiceStateMachine.ts";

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
  readonly lastBargeInTurnId: number | null;
  /** The raw message of a failure, shown under Details only. */
  readonly error: string | null;
  /** Why the call failed; null while it runs. */
  readonly errorCause: LiveVoiceErrorCause | null;
  /** Counts the calls the person started; a reconnect or a target change keeps it. */
  readonly callId: number;
  /** The wire the session runs on. */
  readonly protocol: 1 | 2;
  /** Whether typed text can go into the live conversation. */
  readonly canType: boolean;
  /** Set when the call ended and its transcript stays on screen (state is "closed"). */
  readonly endedAtMs: number | null;
  readonly reconnecting: boolean;
  readonly switching: boolean;
  readonly interruptedAtMs: number | null;
  readonly speakerMuted: boolean;
  /** Wall-clock time at which the on-device capture limit ends the call, or null. */
  readonly limitAtMs: number | null;
  /** follow: the call looks at the thread the person opens. pinned: it stays on the chosen target. */
  readonly targetMode: "follow" | "pinned";
  /** A reply was interrupted and the transport has not shown where the next one begins. */
  readonly replyPaused: boolean;
  /** The v2 host's phase, when the session runs on the v2 wire. */
  /** The host said this call may quote chats of linked machines. False until it says so, for every session anew. */
  readonly linkedChatsAllowed: boolean;
  readonly phase: { readonly input: LiveV2InputPhase; readonly output: LiveV2OutputPhase } | null;
  /** A recoverable problem the host reported; the call continues. */
  readonly noticeCause: LiveVoiceErrorCause | null;
  /** The dock shows the typed-input field instead of the controls. */
  readonly typing: boolean;
  /** The negotiated v2 transport, so the connection is named for what it really is; null on the v1 wire. */
  readonly v2Transport: LiveV2Transport | null;
  /** The host asked to wait until this wall-clock time before trying again; null when there is nothing to wait for. */
  readonly retryAtMs: number | null;
}

export interface StartLiveVoiceInput {
  readonly scopeKey: string;
  readonly mode: LiveVoiceMode;
  readonly threadId?: string | undefined;
  readonly botId?: string | undefined;
  readonly botName?: string | undefined;
  readonly contextLabel?: string | undefined;
  readonly initialPresentation?: LiveVoicePresentation | undefined;
  readonly targetMode?: "follow" | "pinned" | undefined;
}

export interface LiveVoiceShellContext {
  readonly client: HostClient;
  readonly activeThreadId: string | null;
  readonly activeBotId: string | null;
  readonly activeBotName: string | null;
  /** The open bot chat under the key this page stores it by (a Hub bot's chat keeps its machine). */
  readonly activeBotChatKey?: string | null | undefined;
}

let liveSnapshot: LiveVoiceUiSnapshot | null = null;
const liveListeners = new Set<() => void>();
const dictationCancellers = new Set<() => void>();
let noTransportAvailable = false;
let shellContextGetter: (() => LiveVoiceShellContext | null) | null = null;

function notifyLive(): void {
  for (const listener of liveListeners) listener();
}

export function setLiveVoiceSnapshot(next: LiveVoiceUiSnapshot): void {
  liveSnapshot = next;
  notifyLive();
}

export function getLiveVoiceSnapshotOrNull(): LiveVoiceUiSnapshot | null {
  return liveSnapshot;
}

export function isLiveVoiceSessionActive(snap: LiveVoiceUiSnapshot | null = liveSnapshot): boolean {
  return snap !== null && snap.state !== "idle" && snap.state !== "closed" && snap.state !== "error";
}

function isLiveVoiceHostMounted(): boolean {
  // An ended call (closed with endedAtMs) keeps its transcript on screen until the person closes it.
  return liveSnapshot !== null && liveSnapshot.state !== "idle" && (liveSnapshot.state !== "closed" || liveSnapshot.endedAtMs !== null);
}

export function subscribeLiveVoiceSnapshot(listener: () => void): () => void {
  liveListeners.add(listener);
  return () => {
    liveListeners.delete(listener);
  };
}

export function useLiveVoiceHostMounted(): boolean {
  return useSyncExternalStore(subscribeLiveVoiceSnapshot, isLiveVoiceHostMounted, () => false);
}

export function useLiveVoiceActive(): boolean {
  return useSyncExternalStore(subscribeLiveVoiceSnapshot, () => isLiveVoiceSessionActive(), () => false);
}

export function setLiveVoiceNoTransportAvailable(unavailable: boolean): void {
  if (noTransportAvailable === unavailable) return;
  noTransportAvailable = unavailable;
  notifyLive();
}

export function useLiveVoiceNoTransportAvailable(): boolean {
  return useSyncExternalStore(
    subscribeLiveVoiceSnapshot,
    () => noTransportAvailable,
    () => false,
  );
}

export function setLiveVoicePresentation(presentation: LiveVoicePresentation): void {
  if (!liveSnapshot || liveSnapshot.state === "idle" || liveSnapshot.state === "closed") return;
  if (liveSnapshot.presentation === presentation) return;
  setLiveVoiceSnapshot({ ...liveSnapshot, presentation });
}

export function registerLiveVoiceShellContext(
  getter: (() => LiveVoiceShellContext | null) | null,
): () => void {
  shellContextGetter = getter;
  return () => {
    if (shellContextGetter === getter) shellContextGetter = null;
  };
}

export function readLiveVoiceShellContext(): LiveVoiceShellContext | null {
  return shellContextGetter?.() ?? null;
}

export function registerDictationCanceller(cancel: () => void): () => void {
  dictationCancellers.add(cancel);
  return () => {
    dictationCancellers.delete(cancel);
  };
}

export function cancelActiveDictation(): void {
  for (const cancel of dictationCancellers) {
    try {
      cancel();
    } catch {
      // ignore
    }
  }
}

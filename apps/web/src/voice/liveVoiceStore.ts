// Ultra-thin Live Voice external state store for the entry chunk & composers.
// Keeps WebRTC, AudioWorklet, BYOK DataChannel, context extraction, IDLE snapshot shape,
// and Canvas Orb completely out of the entry and first-frame route bundles until Live Voice is activated.
import { useSyncExternalStore } from "react";
import type {
  LiveVoiceMode,
  LiveVoiceSessionState,
  LiveVoiceTransportKind,
} from "@goat2/contracts-rs";
import type { HostClient } from "../host/client.ts";
import type { LiveVoicePendingToolConfirmation } from "./liveVoiceContext.ts";
import type { LiveVoicePresentation } from "./liveVoiceStateMachine.ts";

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

export interface StartLiveVoiceInput {
  readonly scopeKey: string;
  readonly mode: LiveVoiceMode;
  readonly threadId?: string | undefined;
  readonly botId?: string | undefined;
  readonly botName?: string | undefined;
  readonly contextLabel?: string | undefined;
  readonly initialPresentation?: LiveVoicePresentation | undefined;
}

export interface LiveVoiceShellContext {
  readonly client: HostClient;
  readonly activeThreadId: string | null;
  readonly activeBotId: string | null;
  readonly activeBotName: string | null;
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
  return liveSnapshot !== null && liveSnapshot.state !== "idle" && liveSnapshot.state !== "closed";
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

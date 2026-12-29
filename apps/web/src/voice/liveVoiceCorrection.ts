// Correcting a line the call misheard, without leaving the call (v1 calls that take typed input: the OpenAI key
// route). A reply still answering the misheard words stops first; then the corrected words go to the model as the
// person's typed message, framed so the model repairs its answer instead of answering twice. The transcript shows the
// corrected words only. Loaded with the Live panel (lazy).
import { getLiveVoiceSnapshot, isLiveVoiceSessionActive, sendLiveVoiceTypedInput, triggerLiveVoiceBargeIn } from "./liveVoiceSession.ts";
import { liveRowGeneration, liveScopeGeneration } from "./liveVoiceTimeline.ts";

export const LIVE_CORRECTION_PREFIX = "Correction: you misheard what I just said. I meant: ";

/** What the call is bound to right now. A correction opened under one binding is never sent under another. */
export function liveCorrectionBinding(): string {
  const snap = getLiveVoiceSnapshot();
  return [snap.callId, snap.sessionId, snap.mode, snap.activeThreadId, snap.activeBotId].join("|");
}

/** A row belongs to the scope where it first appeared, regardless of its timestamp or position. */
export function rowIsInCurrentScope(rowId: string): boolean {
  return liveRowGeneration(rowId) === liveScopeGeneration();
}

/** Reject stale bindings and rows from earlier scopes.
 * Disable corrections on v2 because host replay obscures the original target. */
export function sendLiveVoiceCorrection(raw: string, expectedBinding?: string, rowId?: string): boolean {
  const text = raw.trim().slice(0, 4_000 - LIVE_CORRECTION_PREFIX.length);
  const snap = getLiveVoiceSnapshot();
  if (!text || !isLiveVoiceSessionActive(snap) || !snap.canType || snap.protocol === 2) return false;
  if (expectedBinding !== undefined && expectedBinding !== liveCorrectionBinding()) return false;
  if (rowId !== undefined && !rowIsInCurrentScope(rowId)) return false;
  if (snap.state === "speaking" || snap.state === "thinking") void triggerLiveVoiceBargeIn();
  return sendLiveVoiceTypedInput(LIVE_CORRECTION_PREFIX + text, text);
}

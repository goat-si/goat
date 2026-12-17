// Correcting a line the call misheard, without leaving the call (v1 calls that take typed input: the OpenAI key
// route). A reply still answering the misheard words stops first; then the corrected words go to the model as the
// person's typed message, framed so the model repairs its answer instead of answering twice. The transcript shows the
// corrected words only. Loaded with the Live panel (lazy).
import { getLiveVoiceSnapshot, isLiveVoiceSessionActive, sendLiveVoiceTypedInput, triggerLiveVoiceBargeIn } from "./liveVoiceSession.ts";
import { liveRowGeneration, liveScopeGeneration } from "./liveVoiceTimeline.ts";

/** What the model reads before the corrected words. Plain words, so every provider and language model understands it. */
export const LIVE_CORRECTION_PREFIX = "Correction: you misheard what I just said. I meant: ";

/** What the call is bound to right now. A correction opened under one binding is never sent under another. */
export function liveCorrectionBinding(): string {
  const snap = getLiveVoiceSnapshot();
  return [snap.callId, snap.sessionId, snap.mode, snap.activeThreadId, snap.activeBotId].join("|");
}

/**
 * Whether a transcript row was said to the call's current target: it first appeared in the current scope generation
 * (liveVoiceTimeline.ts). A row from before a target or session change, however it is placed or timed, never is.
 */
export function rowIsInCurrentScope(rowId: string): boolean {
  return liveRowGeneration(rowId) === liveScopeGeneration();
}

/**
 * Sends the corrected words. False when this call cannot take typed input, runs on v2 (the host owns that transcript
 * and replays it on a scope change, so the line's target cannot be known here), moved to another target or session
 * since the editor opened (expectedBinding), the line was said to an earlier target (rowId), or nothing would be sent.
 */
export function sendLiveVoiceCorrection(raw: string, expectedBinding?: string, rowId?: string): boolean {
  const text = raw.trim().slice(0, 4_000 - LIVE_CORRECTION_PREFIX.length);
  const snap = getLiveVoiceSnapshot();
  if (!text || !isLiveVoiceSessionActive(snap) || !snap.canType || snap.protocol === 2) return false;
  if (expectedBinding !== undefined && expectedBinding !== liveCorrectionBinding()) return false;
  if (rowId !== undefined && !rowIsInCurrentScope(rowId)) return false;
  if (snap.state === "speaking" || snap.state === "thinking") void triggerLiveVoiceBargeIn();
  return sendLiveVoiceTypedInput(LIVE_CORRECTION_PREFIX + text, text);
}

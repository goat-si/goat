// Correcting a line the call misheard, without leaving the call (v1 calls that take typed input: the OpenAI key
// route). A reply still answering the misheard words stops first; then the corrected words go to the model as the
// person's typed message, framed so the model repairs its answer instead of answering twice. The transcript shows the
// corrected words only. Loaded with the Live panel (lazy).
import { getLiveVoiceSnapshot, isLiveVoiceSessionActive, sendLiveVoiceTypedInput, triggerLiveVoiceBargeIn } from "./liveVoiceSession.ts";

/** What the model reads before the corrected words. Plain words, so every provider and language model understands it. */
export const LIVE_CORRECTION_PREFIX = "Correction: you misheard what I just said. I meant: ";

/** What the call is bound to right now. A correction opened under one binding is never sent under another. */
export function liveCorrectionBinding(): string {
  const snap = getLiveVoiceSnapshot();
  return [snap.callId, snap.sessionId, snap.mode, snap.activeThreadId, snap.activeBotId].join("|");
}

/**
 * Sends the corrected words. False when this call cannot take typed input, runs on v2 (the host owns that transcript
 * and replays it on a scope change, so the line's target cannot be known here), moved to another target or session
 * since the editor opened (expectedBinding), or nothing would be sent.
 */
export function sendLiveVoiceCorrection(raw: string, expectedBinding?: string): boolean {
  const text = raw.trim().slice(0, 4_000 - LIVE_CORRECTION_PREFIX.length);
  const snap = getLiveVoiceSnapshot();
  if (!text || !isLiveVoiceSessionActive(snap) || !snap.canType || snap.protocol === 2) return false;
  if (expectedBinding !== undefined && expectedBinding !== liveCorrectionBinding()) return false;
  if (snap.state === "speaking" || snap.state === "thinking") void triggerLiveVoiceBargeIn();
  return sendLiveVoiceTypedInput(LIVE_CORRECTION_PREFIX + text, text);
}

/**
 * Where corrections may start: the first row after the last scope change (a marker row) or earlier session (archived
 * ids, "h<n>:"), and the marker whose time a line must have started after. A line that started before the change and
 * settled after it (an earlier reservation filled late) is still the old target's line.
 */
export function correctableFrom(rows: readonly { readonly id: string }[]): { readonly index: number; readonly markerId: string | null } {
  let index = 0;
  let markerId: string | null = null;
  rows.forEach((row, i) => {
    if (!/^(?:h\d+:|marker-|scope-)/u.test(row.id)) return;
    index = i + 1;
    markerId = /^h\d+:/u.test(row.id) ? null : row.id;
  });
  return { index, markerId };
}

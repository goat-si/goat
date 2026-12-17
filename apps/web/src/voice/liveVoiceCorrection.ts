// Correcting a line the call misheard, without leaving the call. A reply still answering the misheard words stops
// first; then the corrected words go to the model as the person's typed message, framed on v1 so the model repairs its
// answer instead of answering twice. The transcript shows the corrected words only; on v2 the host captions what it
// receives, so the corrected words go alone. Loaded with the Live panel (lazy).
import { getLiveVoiceSnapshot, isLiveVoiceSessionActive, sendLiveVoiceTypedInput, triggerLiveVoiceBargeIn } from "./liveVoiceSession.ts";

/** What the model reads before the corrected words. Plain words, so every provider and language model understands it. */
export const LIVE_CORRECTION_PREFIX = "Correction: you misheard what I just said. I meant: ";

/** Sends the corrected words. False when this call cannot take typed input or nothing would be sent. */
export function sendLiveVoiceCorrection(raw: string): boolean {
  const text = raw.trim().slice(0, 4_000 - LIVE_CORRECTION_PREFIX.length);
  const snap = getLiveVoiceSnapshot();
  if (!text || !isLiveVoiceSessionActive(snap) || !snap.canType) return false;
  if (snap.state === "speaking" || snap.state === "thinking") void triggerLiveVoiceBargeIn();
  return sendLiveVoiceTypedInput(LIVE_CORRECTION_PREFIX + text, text);
}

/**
 * The first transcript row a correction may come from. Rows before the last scope change (a marker row) or from an
 * earlier session (archived ids, "h<n>:") were said to another target, and a correction always goes to the call's
 * current target, so only the rows after them offer it.
 */
export function correctableFrom(rows: readonly { readonly id: string }[]): number {
  let from = 0;
  rows.forEach((row, index) => {
    if (/^(?:h\d+:|marker-|scope-)/u.test(row.id)) from = index + 1;
  });
  return from;
}

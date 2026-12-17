// Correcting a line the call misheard, without leaving the call. A reply still answering the misheard words stops
// first; then the corrected words go to the model as the person's typed message, framed so the model repairs its
// answer instead of answering twice. The transcript shows the corrected words only. Loaded with the session (lazy).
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

// "No current reading" says why: the age of the reading the card still shows (QUOTA_MAX_AGE_MS in quotaVerdict.ts
// makes a reading older than 5 minutes no current reading).
import { localizeDurationText } from "../durationText";
import { formatRelativeElapsed } from "../timestampFormat";

/**
 * The compact age of a reading ("49m", "3 Std.", "2일"), or null when it has no time or is under a minute old. Only the
 * duration: usage.remaining.noCurrentReadingAge says "ago" in the word order of each language.
 */
export function staleReadingAge(checkedAt: string | null, now: number): string | null {
  if (checkedAt === null) return null;
  const at = Date.parse(checkedAt);
  if (!Number.isFinite(at)) return null;
  const elapsedMs = now - at;
  if (elapsedMs < 60_000) return null;
  return localizeDurationText(formatRelativeElapsed(elapsedMs, "en").value);
}

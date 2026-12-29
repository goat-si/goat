// "No current reading" says why: the age of the reading the card still shows (QUOTA_MAX_AGE_MS in quotaVerdict.ts
// makes a reading older than 5 minutes no current reading).
import { localizeDurationText } from "../durationText";
import { formatRelativeElapsed } from "../timestampFormat";

/** Return just the duration so each locale can place the word for ago correctly. */
export function staleReadingAge(checkedAt: string | null, now: number): string | null {
  if (checkedAt === null) return null;
  const at = Date.parse(checkedAt);
  if (!Number.isFinite(at)) return null;
  const elapsedMs = now - at;
  if (elapsedMs < 60_000) return null;
  return localizeDurationText(formatRelativeElapsed(elapsedMs, "en").value);
}
